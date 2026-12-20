//! HTTP(S) proxies as a local SOCKS5 port, because the core has no HTTP
//! outbound: each SOCKS5 CONNECT becomes an HTTP CONNECT to the proxy (over
//! TLS for `https://`). TCP only; HTTP proxies don't carry UDP.

use std::io;
use std::sync::Arc;
use std::thread::JoinHandle;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use super::outbound::HttpProxy;
use crate::log;

/// Longest proxy response header accepted.
const MAX_RESPONSE: usize = 16 * 1024;
/// One buffer per direction. Larger reads amortize socket calls on bulk transfers.
const RELAY_BUFFER: usize = 32 * 1024;

pub struct Bridge {
    pub port: u16,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

pub fn start(proxy: HttpProxy) -> Result<Bridge, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.set_nonblocking(true).map(|_| l))
        .map_err(|e| format!("can't open the HTTP bridge: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    clash_lib::setup_default_crypto_provider();
    let tls = proxy.tls.then(|| {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        TlsConnector::from(Arc::new(
            ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        ))
    });
    let (stop, stopped) = oneshot::channel::<()>();
    let thread = std::thread::Builder::new()
        .name("astryx-http-bridge".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(e) => return log::error("bridge", format!("can't start: {e}")),
            };
            runtime.block_on(async move {
                let listener = match TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(e) => return log::error("bridge", format!("can't listen: {e}")),
                };
                let proxy = Arc::new(proxy);
                tokio::select! {
                    _ = stopped => {}
                    _ = accept(listener, proxy, tls) => {}
                }
            });
        })
        .map_err(|e| e.to_string())?;
    log::debug("bridge", format!("HTTP bridge on 127.0.0.1:{port}"));
    Ok(Bridge {
        port,
        stop: Some(stop),
        thread: Some(thread),
    })
}

async fn accept(listener: TcpListener, proxy: Arc<HttpProxy>, tls: Option<TlsConnector>) {
    loop {
        let Ok((client, _)) = listener.accept().await else {
            continue;
        };
        let proxy = proxy.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            if let Err(e) = serve(client, &proxy, tls).await {
                log::debug("bridge", format!("connection ended: {e}"));
            }
        });
    }
}

async fn serve(mut client: TcpStream, proxy: &HttpProxy, tls: Option<TlsConnector>) -> io::Result<()> {
    let target = socks5_handshake(&mut client).await?;
    let upstream = TcpStream::connect((proxy.host.as_str(), proxy.port)).await;
    let upstream = match upstream {
        Ok(upstream) => upstream,
        Err(e) => {
            reply(&mut client, 5).await?;
            return Err(e);
        }
    };
    upstream.set_nodelay(true).ok();
    match tls {
        Some(tls) => {
            let name = ServerName::try_from(proxy.host.clone())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let upstream = tls.connect(name, upstream).await?;
            relay(client, upstream, &target, proxy).await
        }
        None => relay(client, upstream, &target, proxy).await,
    }
}

/// Reads a SOCKS5 greeting and CONNECT request; returns `host:port`.
async fn socks5_handshake(client: &mut TcpStream) -> io::Result<String> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(invalid("not SOCKS5"));
    }
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await?;
    client.write_all(&[5, 0]).await?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    if request[1] != 1 {
        reply(client, 7).await?;
        return Err(invalid("only CONNECT is supported"));
    }
    let host = match request[3] {
        1 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| invalid("bad domain"))?
        }
        4 => {
            let mut ip = [0u8; 16];
            client.read_exact(&mut ip).await?;
            format!("[{}]", std::net::Ipv6Addr::from(ip))
        }
        _ => return Err(invalid("bad address type")),
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await?;
    Ok(format!("{host}:{}", u16::from_be_bytes(port)))
}

async fn reply(client: &mut TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await
}

async fn relay<S>(mut client: TcpStream, mut upstream: S, target: &str, proxy: &HttpProxy) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(user) = &proxy.username {
        let credentials = format!("{user}:{}", proxy.password.as_deref().unwrap_or_default());
        request.push_str(&format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode(credentials)));
    }
    request.push_str("\r\n");
    upstream.write_all(request.as_bytes()).await?;

    let mut response = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    let end = loop {
        let read = upstream.read(&mut chunk).await?;
        if read == 0 {
            reply(&mut client, 1).await?;
            return Err(invalid("the proxy closed the connection"));
        }
        // Only a delimiter crossing the read boundary needs another look.
        let start = response.len().saturating_sub(3);
        response.extend_from_slice(&chunk[..read]);
        if let Some(offset) = response[start..].windows(4).position(|w| w == b"\r\n\r\n")
            && start + offset + 4 <= MAX_RESPONSE
        {
            break start + offset + 4;
        }
        if response.len() >= MAX_RESPONSE {
            reply(&mut client, 1).await?;
            return Err(invalid("the proxy's response is too long"));
        }
    };
    let status_line = String::from_utf8_lossy(&response[..end]);
    let status_line = status_line.lines().next().unwrap_or_default();
    let ok = status_line
        .split_whitespace()
        .nth(1)
        .is_some_and(|code| code.starts_with('2'));
    if !ok {
        reply(&mut client, 5).await?;
        return Err(invalid(&format!("the proxy refused {target}: {status_line}")));
    }
    reply(&mut client, 0).await?;
    // Anything the proxy sent after its headers belongs to the tunnel.
    if end < response.len() {
        client.write_all(&response[end..]).await?;
    }
    tokio::io::copy_bidirectional_with_sizes(&mut client, &mut upstream, RELAY_BUFFER, RELAY_BUFFER).await?;
    Ok(())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(test)]
mod tests;
