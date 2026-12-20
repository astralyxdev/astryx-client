![Servers](banners/servers.webp)

<p align="center">
  <a href="../README.md">Astryx</a> · <a href="connect.md">Connect</a> · <a href="routing.md">Routing</a> · <strong>Servers</strong> · <a href="build.md">Build</a>
</p>

# Run Xray on your own VPS

Astryx can install and manage one Xray service with VLESS and REALITY on a Linux VPS
you administer. You supply the VPS and control its firewall. Astryx opens SSH only
when you request a server operation. Subscriptions and background refreshes never initiate SSH.

[Requirements](#create-a-server) · [Verify the host](#verify-the-host) · [Install Xray](#install-xray) · [Recover a client](#managing-and-recovering)

## Add an existing server

- **Already have a link, key or file?** [Import the client settings](connect.md#pick-an-import-method).
  This works with other installations and leaves their services alone.
- **Already installed Xray with Astryx?** Open **Manage servers** and choose
  [Import client](#managing-and-recovering) after checking SSH.

## Create a server

Choose **Create server** on Welcome, above **All servers** or in **Manage servers**.
Check these requirements first.

| Component | Requirements |
| --- | --- |
| VPS | Ubuntu 22.04+ or Debian 12+ on x86-64 or arm64, systemd, Python 3 and trusted CA certificates |
| Address | A public hostname or IP address that clients can reach. Astryx uses the SSH host as the client endpoint. |
| Account | Root or an account with non-interactive sudo for installation and service changes |
| Computer | System OpenSSH client and a private key or an unlocked SSH agent |

### SSH access

![Create server in Astryx, showing the SSH host, user, port and optional private key fields](screenshots/ssh.png)

1. Enter the hostname or IP address, SSH username and port.
2. Select a local private key with **Choose file**, or leave the field empty to use
   default keys or an unlocked agent. SSH aliases, jump hosts and password prompts
   are unsupported. Never paste passwords or private keys.
3. Optionally select **Save host** to remember the address, username, SSH port and
   local key path on this device. Choose a saved host to fill in those fields later.
4. Choose **Check SSH**. Astryx reads the operating system and systemd status
   without requesting sudo or installing anything.

### Verify the host

> [!WARNING]
> Compare the ED25519 SHA256 fingerprint in Astryx with the fingerprint in your
> provider’s trusted console. Choose **Fingerprints match** only if they agree.
> A changed host key blocks setup. Investigate it with your provider before updating trust.

On a first connection, Astryx can save the verified public key for that host and
port in `~/.ssh/astryx/` and retry. Your regular OpenSSH known hosts files stay unchanged.

<details>
<summary><strong>If Astryx cannot identify the host on first contact</strong></summary>

Use the system OpenSSH client. Replace the sample port, user and host with yours.

```sh
ssh -F none -p 22 username@host.example
```

Compare the fingerprint with the provider’s console before accepting it. Then retry **Check SSH**.

</details>

### Install Xray

If Astryx detects its own service, the management controls open. A conflicting
installation blocks changes. On a new host, complete **Configure Xray**.

1. Choose a free **Public TCP port** different from the SSH port.
2. For **Target domain (SNI)**, enter a domain that supports TLS 1.3 and is reachable
   from the VPS on port 443. Use a different domain from the public endpoint.
   Omit the scheme, port and path.
3. Choose **Review setup**. Verify the SSH destination, Xray version, public port
   and TLS target, then choose **Install Xray**.
4. Allow the chosen inbound TCP port in both the VPS firewall and any cloud firewall.
   Astryx leaves firewall rules, SSH settings and DNS records unchanged.
5. Choose **Connect** on the result screen or beside the server in **Manual**.
   A running service confirms local startup. Connecting tests access from your computer.

<details>
<summary><strong>What changes on the VPS?</strong></summary>

The installer checks the port and TLS certificate, downloads the pinned Xray release
from GitHub, compares its published SHA-256, generates keys on the VPS and tests
the configuration. It enables `astryx-xray.service` at boot using a systemd dynamic
user. If startup fails, the installer tries to remove only the files and unit it created.

Private server keys stay on the VPS. Astryx saves the client UUID and connection
details in [`profiles.json`](connect.md#local-data) in plain text. Keep this file private.

</details>

## Managing and recovering

Open **Manage servers**, enter the SSH details or select a saved host, then choose **Check SSH**.

| Action | Effect |
| --- | --- |
| **Check SSH** | Refreshes service status. After a timeout, check again before retrying a change. |
| **Import client** | Recovers the managed connection under **Manual** without rotating credentials. |
| **Stop** | Disconnects clients. The service remains enabled at boot. |
| **Start** or **Restart** | Starts the service. Restarting briefly interrupts connected clients. |
| **Change host** | Returns to the SSH fields. |
| **Forget** | Removes the saved SSH destination from this device. The host key, service and Manual connection remain. |

If automatic cleanup is incomplete, inspect `/opt/astryx-xray`,
`/etc/systemd/system/astryx-xray.service` and the systemd journal on the VPS.
Keep config files, keys and credentials private.

## Offline checks

With the Rust dependencies cached, run the [server tests](build.md#run-the-tests)
using fixtures and mocks. These commands do not contact a VPS.

```sh
cargo test --frozen -p astryx admin::
# Unix
python3 -B -m unittest discover -s src/admin -p 'test_*.py'
```

---

[← Routing](routing.md) · [Build Astryx →](build.md)
