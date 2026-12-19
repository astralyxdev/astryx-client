# Managing servers in Astryx

Click the **Astryx logo** to open Welcome. **Recent connections** shows
the last three distinct servers you connected to successfully. Click a
recent server to reconnect. **Clear** removes only that history.

**All my servers** includes manual entries and subscriptions. Search by
name, address or protocol. Choose list or grid beside search. Use the
star to keep a favourite or the three dots for more actions.

In **Settings → Appearance**, choose an accent and a separate app icon.
The selected icon appears in the Dock on macOS or the app window on
Windows while Astryx runs. The packaged icon stays green.

## Add an existing server

- Select **Add existing** to paste a provider subscription, share link or
  key, or open a WireGuard, AmneziaWG or Xray client file.
- Choose **Manual entry** for SOCKS5, HTTP, HTTPS, or TCP with TLS for
  VLESS and Trojan. Use a share link or Xray client file for REALITY.
- For an existing Astryx installation, choose **Manage servers** in the
  sidebar, fill in SSH details, then **Check SSH**. Select **Import client**
  to recover the connection. Other installations can be used through
  their client settings. Astryx leaves their services alone.

## Create a server

Choose **Create server** on Welcome, above **All servers** or in
**Manage servers**.

Astryx sets up one Xray VLESS / REALITY service on an existing Linux VPS you
administer. You arrange the VPS and firewall access with your provider. The
SSH address must be the public client endpoint. Subscriptions, server cards
and background refreshes never initiate SSH.

### 1. SSH access

Use Ubuntu 22.04+ or Debian 12+ on x86-64 or arm64, with systemd, Python 3 and
trusted CA certificates. You need the system OpenSSH client on your computer.

1. Enter the hostname or IP address, SSH username and port. Installation
   and service changes need root or an account with non-interactive sudo.
2. Use **Choose file** to select a local SSH private key or leave the field
   empty for default keys or an unlocked agent. SSH aliases, jump hosts and
   password prompts are unsupported. Never paste passwords or private keys.
3. **Save host** optionally remembers the address, username, SSH port and
   local key path on this device. Click a saved address to fill in its details.
4. Choose **Check SSH**. It checks the operating system and reads systemd
   status without requesting sudo or installing anything.

Astryx uses strict OpenSSH host key checks. For an unknown ED25519 host it
can show a SHA256 fingerprint in the app. Compare it with the fingerprint
in your provider’s trusted console. Choose **Fingerprints match** only if
they are identical. Astryx then saves that public key under
`~/.ssh/astryx/` for this host and port and retries the check. It leaves
your regular OpenSSH known hosts files unchanged.

If Astryx cannot identify a first connection, verify the host in system
OpenSSH before retrying. For example, use
`ssh -F none -p 22 username@host.example` and compare the fingerprint with
the provider’s console before accepting. A changed host key blocks setup.
Investigate the change with your provider before updating trust.

### 2. Configure Xray

On a new host, choose a free TCP port and a TLS 1.3 target domain (SNI)
reachable from the VPS on port 443. Use a domain different from the public
endpoint, without a scheme, port or path. Select **Review setup**.

If Astryx finds its own service, the management controls open instead.
Conflicting installations block changes.

### 3. Review and connect

Verify the SSH destination, Xray version, public port and target. Choose
**Install Xray** to begin. The VPS checks the port and TLS certificate,
downloads the pinned release from GitHub, compares the published SHA-256,
generates keys on the VPS, tests the config and enables
`astryx-xray.service` at boot. It uses a systemd dynamic user. Private
server keys stay on the VPS. On startup failure the installer attempts to
remove only its newly created files and unit.

Allow the selected inbound TCP port in the VPS firewall and any cloud
firewall. Astryx leaves firewall rules, SSH settings and DNS records alone.
A running service confirms local startup only.

Select **Connect** on the result screen or beside the server in **Manual**.
Astryx saves the client UUID and connection details in
[`profiles.json`](../README.md#first-connection) in plain text. Keep that file private.

## Managing and recovering

- **Check SSH** refreshes status. **Stop** disconnects clients and leaves
  startup at boot enabled. **Restart** briefly interrupts traffic.
- After an SSH timeout, check again before retrying. **Import client**
  recovers an existing managed connection without rotating its credentials.
- **Change host** returns to the SSH fields. **Forget** removes the saved
  SSH destination from this device. The host key, service and Manual
  connection remain in place.
- If cleanup is incomplete, inspect `/opt/astryx-xray`,
  `/etc/systemd/system/astryx-xray.service` and the systemd journal on the
  VPS. Do not share config files, keys or credentials.

## Offline checks

- `cargo test --frozen -p astryx admin::`
- `python3 -B -m unittest discover -s src/admin -p 'test_*.py'` (Unix)

These checks use fixtures and mocks without contacting a VPS.
