![Astryx](docs/banners/astryx.webp)

<p align="center">
  <strong>A native proxy client for macOS and Windows</strong><br>
  Bring your own servers or subscriptions. Choose which apps and sites use them.
</p>

<p align="center">
  <a href="#build-from-source">Build</a> ·
  <a href="#first-connection">Connect</a> ·
  <a href="#guides">Guides</a> ·
  <a href="docs/server-management.md#create-a-server">Host a server</a>
</p>

![Astryx on macOS, connected to Amsterdam in TUN mode with recent servers and subscription usage visible](docs/screenshots/astryx.png)

## First connection

1. Choose **Add existing server**, paste a subscription URL, share link or access key, then confirm the preview.
   For a WireGuard, AmneziaWG or Xray client file, choose **Import file**.
2. Open **All servers** and click **Connect**. The bottom bar shows the active server and connection mode.
3. Close the window to keep the connection running. Use the menu bar or system tray to switch servers or disconnect.

Astryx opens at login by default after you first run the installed app.
Turn it off in **Settings → Startup → Open at login**. You still choose when to connect.

**System proxy** works with apps that follow your computer’s proxy settings.
For other apps and UDP traffic, install the **Network helper** in **Settings** and select **TUN**.

<details>
<summary><strong>Which protocols and files can I import?</strong></summary>

- **Links** include VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC, SOCKS5,
  HTTP, HTTPS and WireGuard.
- **Keys** include Amnezia and Outline access keys.
- **Files** include WireGuard and AmneziaWG `.conf` files, Xray client `.json` files
  and plain text lists. The [connection guide](docs/connect.md#pick-an-import-method)
  also covers manual entry.

</details>

> [!IMPORTANT]
> Astryx saves subscription URLs and credentials in plain text in
> [`profiles.json`](docs/connect.md#local-data). Keep that file private.

## Guides

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/connect.md"><img src="docs/banners/connect.webp" alt="Connect" width="100%"></a>
      <a href="docs/connect.md"><strong>Add a profile&nbsp;→</strong></a><br>
      Sync subscriptions and check your connection.
    </td>
    <td width="50%" valign="top">
      <a href="docs/routing.md"><img src="docs/banners/routing.webp" alt="Routing" width="100%"></a>
      <a href="docs/routing.md"><strong>Draw a rule&nbsp;→</strong></a><br>
      Send one site through the proxy and block a subdomain.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/server-management.md"><img src="docs/banners/servers.webp" alt="Servers" width="100%"></a>
      <a href="docs/server-management.md"><strong>Set up a VPS&nbsp;→</strong></a><br>
      Install Xray over SSH or recover a connection.
    </td>
    <td width="50%" valign="top">
      <a href="docs/build.md"><img src="docs/banners/build.webp" alt="Build" width="100%"></a>
      <a href="docs/build.md"><strong>Build the app&nbsp;→</strong></a><br>
      Test the app and build a macOS DMG or Windows EXE.
    </td>
  </tr>
</table>

## Traffic rules

Want to route just one site through your server? Choose **New rule set** and connect
**Traffic** → **Domain + subdomains** (`example.com`) → **Proxy**.
Set **Everything else** to **Direct** and click **Use rules**.

To route different sites through different servers, click **+** on each condition
and select **Choose server…**. Pick a subscription or manual server for each site.
The [routing guide](docs/routing.md#choose-a-server-for-each-site) walks through a three-site example.

## Build from source

Astryx uses Rust and GPUI. To run it locally, install stable Rust, Git, CMake
and your platform’s [build tools](docs/build.md#prerequisites).

```sh
git clone https://github.com/astralyxdev/astryx-client.git
cd astryx-client
cargo run --locked
```

For TUN on Windows, [include Wintun at build time](docs/build.md#windows).
The first connection to some servers downloads Xray or mihomo from GitHub.

<p align="center">
  <a href="docs/build.md#run-the-tests">Tests</a> ·
  <a href="docs/build.md#package-on-macos">Packaging</a> ·
  <a href="vendor/README.md">UI sources</a> ·
  <a href="vendor/gpui/ASTRYX-PATCH.md">Windows patches</a>
</p>
