//! Loopback only. The mock HTTP proxy never contacts the requested destination.

use super::*;
use std::time::{Duration, Instant};
use tokio::time::timeout;

async fn tunnel() -> io::Result<(Bridge, TcpStream, TcpStream)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let bridge = start(HttpProxy {
        host: "127.0.0.1".into(),
        port: listener.local_addr()?.port(),
        tls: false,
        username: None,
        password: None,
    })
    .map_err(io::Error::other)?;
    let mut client = TcpStream::connect(("127.0.0.1", bridge.port)).await?;
    client.write_all(&[5, 1, 0]).await?;
    assert_eq!(client.read_u16().await?, 0x0500);
    client.write_all(&[5, 1, 0, 1, 192, 0, 2, 1, 1, 187]).await?;

    let (mut proxy, _) = listener.accept().await?;
    let expected = b"CONNECT 192.0.2.1:443 HTTP/1.1\r\nHost: 192.0.2.1:443\r\n\r\n";
    let mut request = vec![0; expected.len()];
    proxy.read_exact(&mut request).await?;
    assert_eq!(request, expected);

    // Split the header terminator and include the first tunnel bytes in the last write.
    proxy.write_all(b"HTTP/1.1 200 OK\r\n\r").await?;
    proxy.write_all(b"\nhello").await?;
    let mut reply = [0; 15];
    client.read_exact(&mut reply).await?;
    assert_eq!(&reply[..10], &[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&reply[10..], b"hello");
    Ok((bridge, client, proxy))
}

#[tokio::test]
async fn relay_preserves_payload_and_half_close() {
    timeout(Duration::from_secs(5), async {
        let (bridge, mut client, mut proxy) = tunnel().await?;
        let upload: Vec<_> = (0..256 * 1024 + 17).map(|i| (i % 251) as u8).collect();
        let mut received = Vec::new();
        tokio::try_join!(
            async {
                client.write_all(&upload).await?;
                client.shutdown().await
            },
            proxy.read_to_end(&mut received)
        )?;
        assert_eq!(received, upload);
        proxy.write_all(b"done").await?;
        proxy.shutdown().await?;
        let mut reply = Vec::new();
        client.read_to_end(&mut reply).await?;
        assert_eq!(reply, b"done");
        drop(bridge);
        io::Result::Ok(())
    })
    .await
    .expect("bridge stalled")
    .unwrap();
}

#[tokio::test]
#[ignore = "manual loopback throughput measurement"]
async fn loopback_throughput() {
    timeout(Duration::from_secs(60), async {
        let (bridge, mut client, mut proxy) = tunnel().await?;
        let chunk = vec![0x5a; 1024 * 1024];
        let mut received = vec![0; chunk.len()];
        for run in 0..10 {
            for direction in ["download", "upload"] {
                let (sender, receiver) = if direction == "download" {
                    (&mut proxy, &mut client)
                } else {
                    (&mut client, &mut proxy)
                };
                let start = Instant::now();
                tokio::try_join!(
                    async {
                        for _ in 0..128 {
                            sender.write_all(&chunk).await?;
                        }
                        io::Result::Ok(())
                    },
                    async {
                        for _ in 0..128 {
                            receiver.read_exact(&mut received).await?;
                        }
                        io::Result::Ok(())
                    }
                )?;
                let speed = 128.0 / start.elapsed().as_secs_f64();
                assert_eq!(chunk, received);
                if run != 0 {
                    eprintln!("{direction} MiB/s {speed:.1}");
                }
            }
        }
        drop(bridge);
        io::Result::Ok(())
    })
    .await
    .expect("benchmark stalled")
    .unwrap();
}
