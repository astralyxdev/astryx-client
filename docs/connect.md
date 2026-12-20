![Connect](banners/connect.webp)

<p align="center">
  <a href="../README.md">Astryx</a> · <strong>Connect</strong> · <a href="routing.md">Routing</a> · <a href="server-management.md">Servers</a> · <a href="build.md">Build</a>
</p>

# Your first connection

Choose **Add existing server** on the welcome screen or **+ Add** in the sidebar.
If you have a Linux VPS and still need to install a service, start with
[Create a server](server-management.md#create-a-server).

## Pick an import method

| What you have | Where to start |
| --- | --- |
| Provider subscription | Paste the HTTPS URL into **Link or file**. Check the preview and click **Add**. Astryx syncs the server list after import. |
| Share link or access key | Paste one link or a list. Check the names and any skipped entries before adding them. |
| Client configuration | Drop a WireGuard or AmneziaWG `.conf`, an Xray client `.json` or a text list into the dialog. You can also use **Import file** on Welcome. |
| Hostname and port | Choose **Manual entry**. Enter the host and port in separate fields and add the credentials your provider supplied. |
| Existing Astryx installation | [Import the client over SSH](server-management.md#managing-and-recovering) to reuse its credentials. |

![The Add existing server dialog with the Link or file and Manual entry tabs](screenshots/import.png)

<details>
<summary><strong>Supported links and manual entries</strong></summary>

- **Share links** include VLESS, VMess, Trojan, Shadowsocks, Hysteria 2, TUIC,
  SOCKS5, HTTP, HTTPS and WireGuard.
- **Access keys** include Amnezia (`vpn://`) and Outline (`ss://`).
- **Manual entry** supports SOCKS5, HTTP, HTTPS and TCP with TLS for VLESS
  and Trojan. Use a share link or Xray client file for REALITY.

</details>

## Connect and check the result

1. Open **All servers**. Search by name, address or protocol. Switch between list and grid beside the search box.
2. Choose **Connect** beside a server. Check the bottom bar for the server name, elapsed time and active mode.
3. Open **Tools → Check my IP**. Astryx asks `ipinfo.io` which address it sees.
   In system proxy mode you can compare the direct and proxied results. TUN captures
   both requests, so Astryx skips the direct check.

The first time a profile needs Xray or mihomo, Astryx downloads it from GitHub.
For a connection that works in the browser but misses another app, check
[which traffic Astryx captures](routing.md#choose-a-mode).

## Come back to a server

- **Recent connections** shows the last three distinct servers you used successfully.
  Click the Astryx logo to find them. **Clear** removes only this history.
- **Favourites** keeps starred servers within reach. Use the three dots beside a server
  for more actions. **Update all** refreshes subscriptions.
- **Open Astryx** in the menu bar or system tray restores a hidden window.
  **Disconnect** ends the session. **Quit Astryx** also exits the app.
- In **Settings → Appearance**, pick the accent and icon separately. The running app
  uses the selected icon in the macOS Dock or Windows window. The packaged icon stays green.

## Open at login

The first time you run the installed app, Astryx enables **Settings → Startup → Open at login**
for your user account. Turn it off there to start Astryx manually. Opening the app leaves
the proxy disconnected until you choose **Connect**.

- **macOS** · Move Astryx to Applications before opening it. If macOS asks for approval,
  choose **Login Items** in Astryx settings and allow Astryx in System Settings.
- **Windows** · Keep the executable in a permanent folder. If Windows has disabled
  Astryx under **Settings → Apps → Startup**, enable it there too.

## Local data

> [!IMPORTANT]
> Astryx stores subscription URLs, client credentials and connection details in plain text.
> Keep `profiles.json` out of screenshots, issue reports and shared folders.

- **macOS**<br>
  `~/Library/Application Support/Astryx/profiles.json`
- **Windows**<br>
  `%APPDATA%\Astryx\profiles.json`

---

[← Astryx](../README.md) · [Route traffic by app or site →](routing.md)
