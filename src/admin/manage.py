"""Fixed operations sent over SSH stdin. Importing this module does nothing."""
import base64
import fcntl
import hashlib
import io
import json
import os
import platform
import re
import secrets
import shutil
import socket
import ssl
import subprocess
import time
import urllib.request
import uuid
import zipfile
from pathlib import Path

ROOT = Path("/opt/astryx-xray")
SERVICE = "astryx-xray.service"
UNIT = Path("/etc/systemd/system") / SERVICE
UNIT_TEXT = """# Managed by Astryx v1
[Unit]
Description=Astryx Xray server
After=network-online.target
Wants=network-online.target

[Service]
Type=exec
DynamicUser=yes
LoadCredential=config.json:/opt/astryx-xray/config.json
ExecStart=/opt/astryx-xray/xray run -c %d/config.json
Restart=on-failure
RestartSec=5
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectHome=yes
ProtectSystem=strict

[Install]
WantedBy=multi-user.target
"""


class Failure(Exception):
    """Only stable error codes are returned. Never forward a command's output."""


def run(*args, check=True):
    return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True,
                          check=check, timeout=25, text=True).stdout


def systemctl(*args, **kwargs):
    return run("/usr/bin/systemctl", *args, **kwargs)


def status():
    # Reject masked units, drop-ins, symlinks, stale files and other services
    # using the same name. Repeat under the lock before every change.
    info = systemctl("show", "-p", "LoadState,ActiveState,FragmentPath,DropInPaths",
                     SERVICE, check=False)
    fields = dict(line.split("=", 1) for line in info.splitlines() if "=" in line)
    if not fields.get("LoadState"):
        raise Failure("service")
    if fields.get("DropInPaths"):
        return "conflict"
    if fields["LoadState"] == "not-found":
        if os.path.lexists(ROOT) or os.path.lexists(UNIT):
            return "conflict"
        return "absent"
    if (fields["LoadState"] != "loaded" or fields.get("FragmentPath") != str(UNIT)
            or not ROOT.is_dir() or not UNIT.is_file()):
        return "conflict"
    for path in (ROOT, UNIT, ROOT / "xray", ROOT / "config.json", ROOT / "client.json"):
        if not path.exists() or path.is_symlink():
            return "conflict"
        meta = path.stat()
        private = path.name in ("config.json", "client.json")
        if meta.st_uid != 0 or meta.st_mode & (0o077 if private else 0o022):
            return "conflict"
    if UNIT.read_text() != UNIT_TEXT:
        return "conflict"
    return {"active": "running", "inactive": "stopped"}.get(fields.get("ActiveState"), "failed")


def download(version):
    asset = {"x86_64": "64", "aarch64": "arm64-v8a"}[platform.machine()]
    url = f"https://github.com/XTLS/Xray-core/releases/download/{version}/Xray-linux-{asset}.zip"

    def fetch(address, limit):
        with urllib.request.urlopen(address, timeout=40) as response:
            data = response.read(limit + 1)
            if not response.geturl().startswith("https://") or len(data) > limit:
                raise Failure("download")
            return data

    try:
        digest = fetch(url + ".dgst", 65536)
        expected = re.search(rb"(?m)^SHA(?:2-)?256(?:\([^\n]*\))?=\s*([0-9a-fA-F]{64})\s*$", digest)
        if not expected:
            raise Failure("download")
        archive = fetch(url, 64 << 20)
        if hashlib.sha256(archive).hexdigest() != expected[1].decode().lower():
            raise Failure("download")
        with zipfile.ZipFile(io.BytesIO(archive)) as release:
            if not 0 < release.getinfo("xray").file_size <= 128 << 20:
                raise Failure("download")
            return release.read("xray")
    except Exception as exc:
        raise Failure("download") from exc


def configure(port, sni, listen):
    binary = str(ROOT / "xray")
    keys = run(binary, "x25519")
    private = re.search(r"(?im)^private\s*key:\s*([\w-]{43})\s*$", keys)
    public = re.search(r"(?im)^(?:public\s*key|password(?:\s*\(public\s*key\))?):\s*([\w-]{43})\s*$", keys)
    if not private or not public:
        raise Failure("config")
    client_id = str(uuid.uuid4())
    short_id = secrets.token_hex(8)
    config = {
        "log": {"loglevel": "warning"},
        "inbounds": [{
            "listen": listen, "port": port, "protocol": "vless",
            "settings": {"decryption": "none", "clients": [
                {"id": client_id, "flow": "xtls-rprx-vision"}
            ]},
            "streamSettings": {
                "network": "tcp", "security": "reality",
                "realitySettings": {
                    "target": sni + ":443", "serverNames": [sni],
                    "privateKey": private[1], "shortIds": [short_id]
                }
            }
        }],
        "outbounds": [{"protocol": "freedom"}]
    }
    config_path = ROOT / "config.json"
    config_path.write_text(json.dumps(config))
    # Only this separate client document is ever returned to the SSH caller.
    (ROOT / "client.json").write_text(json.dumps({
        "uuid": client_id, "public_key": public[1], "short_id": short_id,
        "port": port, "sni": sni
    }))
    run(binary, "run", "-test", "-c", str(config_path))


def preflight(port, sni):
    # With IPv6 disabled, explicitly listen on IPv4 instead.
    dual = socket.has_dualstack_ipv6()
    listen = "::" if dual else "0.0.0.0"
    try:
        with socket.socket(socket.AF_INET6 if dual else socket.AF_INET, socket.SOCK_STREAM) as probe:
            if dual:
                probe.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
            probe.bind((listen, port))
    except OSError as exc:
        raise Failure("port") from exc
    try:
        context = ssl.create_default_context()
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        with socket.create_connection((sni, 443), timeout=8) as conn:
            with context.wrap_socket(conn, server_hostname=sni):
                pass
    except OSError as exc:
        raise Failure("tls") from exc
    return listen


def install(port, sni, version):
    if not (1 <= port <= 65535 and re.fullmatch(r"[A-Za-z0-9.-]{1,253}", sni)
            and re.fullmatch(r"v\d+\.\d+\.\d+", version)):
        raise Failure("config")
    listen = preflight(port, sni)
    binary = download(version)
    ROOT.mkdir()  # exclusive: never replace an existing deployment
    created_unit = False
    enabling = False
    stage = "config"
    try:
        (ROOT / "xray").write_bytes(binary)
        (ROOT / "xray").chmod(0o755)
        configure(port, sni, listen)
        ROOT.chmod(0o755)
        stage = "service"
        with UNIT.open("x") as f:
            created_unit = True
            f.write(UNIT_TEXT)
        UNIT.chmod(0o644)
        systemctl("daemon-reload")
        if status() != "stopped":
            raise Failure("conflict")
        enabling = True
        systemctl("enable", "--now", SERVICE)
        time.sleep(1)
        if status() != "running":
            raise Failure("service")
        with socket.create_connection(("127.0.0.1", port), timeout=3):
            pass
    except Exception as exc:
        # Remove only paths created here, never an unrelated installation.
        try:
            if enabling:
                systemctl("disable", "--now", SERVICE)
            if created_unit:
                UNIT.unlink()
                systemctl("daemon-reload")
            shutil.rmtree(ROOT)
        except Exception as cleanup:
            raise Failure("rollback") from cleanup
        raise Failure(stage) from exc


def check_platform():
    os_info = dict(line.split("=", 1) for line in Path("/etc/os-release").read_text().splitlines()
                   if "=" in line)
    distro = os_info.get("ID", "").strip('"')
    major = os_info.get("VERSION_ID", "").strip('"').split(".")[0]
    if (not major.isdigit() or int(major) < {"debian": 12, "ubuntu": 22}.get(distro, 9999)
            or platform.machine() not in ("x86_64", "aarch64")
            or not Path("/run/systemd/system").is_dir()):
        raise Failure("platform")


def manage(request):
    check_platform()
    op = request["op"]
    action = op["action"]
    if action == "check":
        return {"status": status()}
    if os.geteuid() != 0:
        raise Failure("permission")
    with open("/run/astryx-xray.lock", "a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise Failure("busy") from exc

        current = status()
        if action == "install" and current == "absent":
            install(op["port"], op["sni"], request["version"])
        elif current in ("running", "stopped", "failed"):
            if action in ("start", "restart", "stop"):
                try:
                    systemctl(action, SERVICE)
                except subprocess.SubprocessError as exc:
                    raise Failure("service") from exc
            elif action != "import":
                raise Failure("conflict")
        else:
            raise Failure("conflict")

        state = status()
        if state not in ("running", "stopped", "failed"):
            raise Failure("conflict")
        result = {"status": state}
        if action in ("install", "import"):
            result["client"] = json.loads((ROOT / "client.json").read_text())
        return result


def main(request):
    # This process handles one request. Keep new credentials private from
    # their first write and never return subprocess output or exception text.
    os.umask(0o077)
    try:
        result = manage(request)
    except Failure as exc:
        result = {"error": str(exc)}
    except Exception:
        result = {"error": "internal"}
    print("ASTRYX:" + json.dumps(result))
