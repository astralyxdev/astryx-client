<p align="center">
  <a name="top"></a>
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/banners/astryx.webp">
    <img src="docs/banners/astryx.svg" width="100%" alt="Astryx — a native proxy client for macOS and Windows">
  </picture>
</p>

<p align="center">
  <strong>Choose a server for each site or app.</strong><br>
  Bring a subscription, import a single connection, or run Xray on your own VPS.
</p>

<p align="center">
  <a href="#build-from-source"><img src="docs/nav/build.svg" alt="Build Astryx"></a>
  <a href="#first-connection"><img src="docs/nav/connect.svg" alt="Connect"></a>
  <a href="#traffic-rules"><img src="docs/nav/routing.svg" alt="Traffic rules"></a>
  <a href="docs/server-management.md#create-a-server"><img src="docs/nav/servers.svg" alt="Self-host"></a>
</p>

![Astryx on macOS, connected to Amsterdam in TUN mode. The sidebar shows subscription usage and the home screen lists recent servers.](docs/screenshots/astryx.png)

<p align="center">
  <a href="#guides">All guides</a> &nbsp;·&nbsp;
  <a href="docs/connect.md#pick-an-import-method">Import a profile</a> &nbsp;·&nbsp;
  <a href="docs/server-management.md#ssh-access">SSH setup</a>
</p>

## Traffic rules

Send work traffic through Amsterdam, stream through Tokyo, and let your bank see your usual IP.
Even if you switch the active connection to Frankfurt, those three routes stay the same.

[![work.example goes through Amsterdam, video.example through Tokyo, and bank.example connects directly.](docs/routes.svg)](docs/routing.md#choose-a-server-for-each-site)

1. Under **Traffic rules**, choose **New rule set**. Click **+** beside **Traffic** and select **Exact domain**.
2. Add a hostname. Click **+** on the condition and select **Choose server…**. Search across subscriptions and manual servers.
3. Add a branch for each remaining site. Choose **Direct** for a site that should skip the proxy.
4. Select **Traffic** and set **Everything else** to **Proxy** to follow the active connection. Click **Use rules** and connect.

> [!TIP]
> The first matching branch wins. Put an exception like `stats.example.com` → **Block** above
> a broader rule for `example.com` and its subdomains. [See how the branches fit together →](docs/routing.md#route-one-site)

<details>
<summary><strong>What if a pinned server disappears?</strong></summary>

Astryx blocks traffic matching that route. A different server with the same name cannot take its place.
Select the result and choose **Change server…** to pick a replacement.
[More about pinned routes →](docs/routing.md#choose-a-server-for-each-site)

</details>

## First connection

1. **Import.** Choose **Add existing server** and paste a subscription URL, share link or access key.
   For a client configuration, choose **Import file**. Check the names in the preview and click **Add**.
2. **Connect.** Open **All servers** and click **Connect** beside a server.[^engines]
   The bottom bar shows the server, connection mode and elapsed time.
3. **Verify.** Open **Tools → Check my IP**. In system proxy mode you can compare your direct and proxied addresses.

Close the window to stay connected. Use the menu bar or system tray to switch servers or disconnect.
The installed app [opens at login](docs/connect.md#open-at-login) by default. You choose when to connect.

> [!IMPORTANT]
> Astryx stores subscription URLs and credentials in plain text. Keep [`profiles.json`](docs/connect.md#local-data)
> out of screenshots, issue reports and shared folders.

<details>
<summary><strong>Supported protocols and files</strong></summary>

![Add existing server with the Link or file and Manual entry tabs](docs/screenshots/import.png)

| Input | Supported formats |
| --- | --- |
| Share links | VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC, SOCKS5, HTTP, HTTPS and WireGuard |
| Access keys | Amnezia (`vpn://`) and Outline (`ss://`) |
| Files | WireGuard or AmneziaWG `.conf`, Xray client `.json` and plain text lists |

[Choose an import method or enter a server manually →](docs/connect.md#pick-an-import-method)

</details>

<details>
<summary><strong>System proxy or TUN?</strong></summary>

Use **System proxy** for apps that follow your computer’s proxy settings.
For UDP or apps that ignore those settings, install the **Network helper**
in **Settings** and select **TUN** under **Traffic capture**.

```mermaid
flowchart TD
    app("Does the app use the system proxy?") -->|Yes| udp("Do you need UDP?")
    app -->|No| helper["Install the network helper"]
    udp -->|Yes| helper
    udp -->|No| proxy(["System proxy"])
    helper --> tun(["TUN"])
    classDef step fill:#101519,stroke:#657785,color:#f4f7fa
    classDef mode fill:#93ff39,stroke:#459617,color:#101519
    class app,udp,helper step
    class proxy,tun mode
```

[Check the active mode and reconnect →](docs/routing.md#choose-a-mode)

</details>

<details>
<summary><strong>Keyboard shortcuts</strong></summary>

| Action | macOS | Windows |
| --- | --- | --- |
| Add a profile | <kbd>⌘</kbd> <kbd>N</kbd> | <kbd>Ctrl</kbd> <kbd>N</kbd> |
| Create a server | <kbd>⌘</kbd> <kbd>⇧</kbd> <kbd>N</kbd> | <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>N</kbd> |
| Find a server | <kbd>⌘</kbd> <kbd>F</kbd> | <kbd>Ctrl</kbd> <kbd>F</kbd> |
| Update all | <kbd>⌘</kbd> <kbd>R</kbd> | <kbd>Ctrl</kbd> <kbd>R</kbd> |
| Hide the window | <kbd>⌘</kbd> <kbd>W</kbd> | <kbd>Ctrl</kbd> <kbd>W</kbd> |
| Quit Astryx | <kbd>⌘</kbd> <kbd>Q</kbd> | <kbd>Ctrl</kbd> <kbd>Q</kbd> |

</details>

## Build from source

Astryx is a native proxy client for macOS and Windows built with **Rust** and **[GPUI](vendor/README.md)**.
Install stable Rust, Git, CMake and the build tools for [macOS](docs/build.md#macos) or [Windows](docs/build.md#windows).
For TUN on Windows, set `ASTRYX_WINTUN_DLL` before building.

```sh
git clone https://github.com/astralyxdev/astryx-client.git
cd astryx-client
cargo run --locked
```

<details>
<summary><strong>Build a DMG or EXE</strong></summary>

Run either script on a Mac from the repository root. Both write to `dist/`.

**[macOS · Apple silicon](docs/build.md#apple-silicon)** — Creates an ad hoc signed app and DMG for macOS 13 or later.

```sh
./scripts/package-macos.sh
```

**[Windows · x64](docs/build.md#windows-x64)** — Install MinGW-w64 and the Rust target first. The script bundles Wintun.

```sh
./scripts/package-windows.sh
```

</details>

[Run the tests](docs/build.md#run-the-tests) · [Explore the source](docs/build.md#source-map) · [Windows renderer notes](vendor/gpui/ASTRYX-PATCH.md)

## Guides

<table>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/connect.md"><img src="docs/banners/connect.webp" width="100%" alt="Connection guide"></a><br>
      <a href="docs/connect.md#come-back-to-a-server"><strong>Recent servers</strong></a><br>
      <a href="docs/connect.md#open-at-login">Open at login</a>
    </td>
    <td width="50%" valign="top">
      <a href="docs/routing.md"><img src="docs/banners/routing.webp" width="100%" alt="Traffic rules guide"></a><br>
      <a href="docs/routing.md#match-the-right-traffic"><strong>Apps and IPs</strong></a><br>
      <a href="docs/routing.md#choose-a-server-for-each-site">Pin a server</a>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <a href="docs/server-management.md"><img src="docs/banners/servers.webp" width="100%" alt="Server management guide"></a><br>
      <a href="docs/server-management.md#install-xray"><strong>Install Xray</strong></a><br>
      <a href="docs/server-management.md#managing-and-recovering">Recover a client</a>
    </td>
    <td width="50%" valign="top">
      <a href="docs/build.md"><img src="docs/banners/build.webp" width="100%" alt="Build guide"></a><br>
      <a href="docs/build.md#package-on-macos"><strong>Packaging</strong></a><br>
      <a href="docs/build.md#run-the-tests">Benchmarks</a>
    </td>
  </tr>
</table>

<p align="center">
  <a href="https://github.com/astralyxdev/astryx-client/issues">Report an issue</a> &nbsp;·&nbsp;
  <a href="#top">Back to top ↑</a>
</p>

[^engines]: When a connection first needs Xray or mihomo, Astryx downloads it from GitHub.
