![Routing](banners/routing.webp)

<p align="center">
  <a href="../README.md">Astryx</a> · <a href="connect.md">Connect</a> · <strong>Routing</strong> · <a href="server-management.md">Servers</a> · <a href="build.md">Build</a>
</p>

# Route traffic by app or site

Your connection mode determines which requests reach Astryx. A rule set decides
what happens to each of those requests.

## Choose a mode

Open **Settings → Traffic capture**. If the connection still uses the previous
settings, choose **Reconnect now**.

| Mode | What reaches Astryx |
| --- | --- |
| **System proxy** | Apps that follow the operating system’s proxy settings. Other apps can connect independently. |
| **TUN** | Traffic from a virtual network interface, including UDP and apps that ignore the system proxy. Install the **Network helper** in Settings first. |

Until the helper is ready, Astryx uses the system proxy. Check the mode in the
connection bar. If your Windows build lacks Wintun, see [Windows builds](build.md#windows).

## Route one site

Suppose you want to use your server for `example.com` and its subdomains, block
`stats.example.com` and leave other sites on your regular connection.

![Rule diagram. First block stats.example.com, then proxy example.com and its subdomains. Everything else goes direct.](routing.svg)

1. Under **Traffic rules**, choose **New rule set**. Select **Traffic** and set
   **Everything else** to **Direct**.
2. Click **+** beside **Traffic** and choose **Domain + subdomains**. Enter
   `example.com` and click **+** beside the value. Use the condition’s **+** to add **Proxy**.
3. Start another branch from **Traffic**. Choose **Exact domain**, add
   `stats.example.com` and connect it to **Block**. Drag this condition above the broader one.
4. Choose **Use rules**. To return to the default routing and keep the drawing, select **Stop using**.

> [!TIP]
> The first matching path wins. If the broader rule sits above the exception,
> `stats.example.com` will go through the proxy. The numbers on the wires show the order.

## Choose a server for each site

Suppose you have saved servers in Amsterdam and Tokyo. You want each to handle
one site, while a third site always sees your regular IP address.

![Work goes through Amsterdam, video through Tokyo and banking goes direct.](routes.svg)

Start a new rule set. For each row below, click **+** beside **Traffic**, select
**Exact domain** and add the hostname. Click **+** on the condition to set its
destination. Replace the sample hostnames and servers with your own.

| Exact domain | Result |
| --- | --- |
| `work.example` | **Choose server…** → Amsterdam |
| `video.example` | **Choose server…** → Tokyo |
| `bank.example` | **Direct** |

Search by server name, subscription, protocol or address. Manual servers appear
in the same picker. You can pick servers from different subscriptions.
Choose **Domain + subdomains** to include hosts like `www.work.example`.

Select **Traffic** and set **Everything else** to **Proxy**. Click **Use rules**
and connect to Frankfurt. Requests that reach this fallback go through Frankfurt.
The three routes above stay the same even when you switch connections.
To pin the fallback too, select **Choose server…** under **Everything else**.
In TUN mode, update the network helper in **Settings** if Astryx asks.

Click a result and choose **Change server…** to replace its destination.
All wires entering that result share the change. To change one branch independently,
give it a separate result.

Rules that use the same server share its connection setup. Each distinct server
that needs Xray or mihomo can start another local process while the rules are active.

> [!IMPORTANT]
> If a pinned server disappears from your library, Astryx blocks matching traffic.
> A server with the same display name cannot take its place. Choose another server
> or change the result to **Proxy**, **Direct** or **Block**.

## Match the right traffic

| Condition | Example |
| --- | --- |
| **Exact domain** | `docs.example.com` matches only that hostname. |
| **Domain + subdomains** | `example.com` includes the site and all its subdomains. |
| **Mask** | `*.example.com` matches subdomains only. Use `*` for any number of characters and `?` for one. |
| **App** | Pick a browser to match connections from that app. |
| **IP / range** | Enter a destination IP address or a CIDR range such as `192.0.2.0/24`. |

**Multiple values in one condition** match any listed value. **Conditions in sequence**
must all match. For example, put **App** before **Exact domain** on the same path
to apply a rule only when that app visits that host.

Astryx handles local and private network destinations before your custom rules.
A branch with an empty condition or no result has no effect. Editing an active
rule set can restart the connection.

---

[← Connect](connect.md) · [Set up a server →](server-management.md)
