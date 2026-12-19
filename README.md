<p align="center">
  <img src="assets/logo/logo-512.png" width="92" height="92" alt="">
</p>
<h1 align="center">Astryx</h1>
<p align="center">
  A native proxy client for macOS and Windows.<br>
  Manage subscriptions, route traffic by app or domain, and run Xray on your own server.
</p>
<p align="center">
  <a href="#first-connection">First connection</a> ·
  <a href="#traffic-rules">Traffic rules</a> ·
  <a href="docs/server-management.md">Server setup</a> ·
  <a href="#build-from-source">Build from source</a>
</p>

![Astryx on macOS with an active TUN connection, recent servers and subscription usage](docs/astryx.png)

## First connection

Choose a starting point on the welcome screen.

| What you have | What to do |
| --- | --- |
| Subscription URL, share link or access key | Choose **Add existing server**, paste it, check the preview and click **Add**. Subscriptions sync automatically after import. |
| WireGuard or AmneziaWG `.conf`, Xray client `.json` | Choose **Import file** and select the configuration. |
| A Linux VPS you administer | Choose **Create server** and follow the [server guide](docs/server-management.md#create-a-server) to set up Xray with VLESS and REALITY over SSH. |

Open **All servers** and click **Connect** beside a server. Closing the window keeps
the connection running. Use the menu bar or system tray to switch servers or disconnect.

Astryx accepts VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC, SOCKS5,
HTTP, HTTPS and WireGuard links, as well as Amnezia and Outline access keys.

> [!IMPORTANT]
> Astryx stores subscription URLs and connection credentials in plain text in
> `profiles.json`. Keep this file private. It lives in `~/Library/Application Support/Astryx/`
> on macOS and `%APPDATA%\Astryx` on Windows.

## Traffic rules

In **Settings**, choose **System proxy** for apps that follow the operating system’s
proxy settings. To capture traffic from other apps, including UDP, install the
**Network helper** and select **TUN**. Astryx uses the system proxy until the helper is ready.

To send just one domain and its subdomains through your server, open **New rule set**.
Connect **Traffic** → **Domain + subdomains** (`example.com`) → **Proxy**,
set **Everything else** to **Direct**, then click **Use rules**.
The editor checks branches from top to bottom and uses the first match. You can also
match an app, a wildcard or an IP range, and choose **Block** to reject traffic.

## Build from source

Use stable Rust with Cargo, Git and CMake. On macOS, install the Xcode Command Line Tools.
On Windows, use the MSVC toolchain with the C++ build tools and Windows SDK.
Run Cargo from the repository root so it picks up [the project configuration](.cargo/config.toml).

```sh
git clone https://github.com/astralyxdev/astryx-client.git
cd astryx-client
cargo run --locked
```

The first build fetches dependencies from GitHub and crates.io. The repository includes
the [patched GPUI sources and Astryx widgets](vendor/README.md). At runtime, Astryx
downloads Xray or mihomo from GitHub when a connection first needs it.

### Package on macOS

| Target | Command | Output in `dist/` |
| --- | --- | --- |
| macOS 13+ · Apple silicon | [`./scripts/package-macos.sh`](scripts/package-macos.sh) | Ad hoc signed `Astryx.app` and an arm64 DMG |
| Windows · x64 | [`./scripts/package-windows.sh`](scripts/package-windows.sh) | Standalone EXE with Wintun |

For the Windows cross-build, install MinGW-w64 and the Rust target first.

```sh
brew install rustup mingw-w64
rustup toolchain install stable --target x86_64-pc-windows-gnu
```

The packaging script downloads and verifies Wintun. For a native Windows build,
set `ASTRYX_WINTUN_DLL` to the path of the matching `wintun.dll` before running
Cargo to enable TUN. Without it, you can still use the system proxy.

### Run the tests

```sh
cargo test --locked -p astryx
python3 -B -m unittest discover -s src/admin -p 'test_*.py'
```

The Python tests run on Unix and use mocks for VPS operations.
