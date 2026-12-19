"""Offline tests. Never run SSH, contact a host, or change systemd."""
from contextlib import redirect_stdout
import hashlib
import io
import json
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import MagicMock, call, patch

import manage


class DeploymentTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.addCleanup(os.umask, os.umask(0o077))
        self.base = Path(directory.name)
        self.replace("ROOT", self.base / "instance")
        self.replace("UNIT", self.base / "unit")
        self.command = self.replace("run", MagicMock())
        self.systemctl = self.replace("systemctl", MagicMock())
        self.replace("preflight", MagicMock(return_value="::"))
        self.replace("time", MagicMock())
        self.replace("socket", MagicMock())

    def replace(self, name, value):
        change = patch.object(manage, name, value)
        self.addCleanup(change.stop)
        return change.start()

    def test_missing_and_foreign_units(self):
        self.systemctl.return_value = "LoadState=not-found\nActiveState=inactive"
        self.assertEqual(manage.status(), "absent")
        manage.ROOT.mkdir()
        self.assertEqual(manage.status(), "conflict")
        self.systemctl.return_value = "LoadState=loaded\nFragmentPath=/etc/other.service"
        self.assertEqual(manage.status(), "conflict")
        self.systemctl.return_value = "LoadState=not-found\nDropInPaths=/etc/other.conf"
        self.assertEqual(manage.status(), "conflict")
        self.command.assert_not_called()

    def test_management_rechecks_ownership_and_limits_commands(self):
        system = self.replace("Path", MagicMock())
        system.return_value.read_text.return_value = 'ID=debian\nVERSION_ID="12"'
        system.return_value.is_dir.return_value = True
        state = self.replace("status", MagicMock())
        self.replace("platform", MagicMock())
        manage.platform.machine.return_value = "x86_64"

        # Use a scratch file for the exclusive lock. Never touch /run.
        lock = self.base / "lock"
        with patch.object(manage, "open", lambda *_: lock.open("a"), create=True), \
                patch.object(manage.os, "geteuid", return_value=0):
            state.return_value = "conflict"
            for action in ("start", "stop", "restart", "import", "install"):
                with self.assertRaisesRegex(manage.Failure, "conflict"):
                    manage.manage({"op": {"action": action}})
            state.return_value = "running"
            with self.assertRaisesRegex(manage.Failure, "conflict"):
                manage.manage({"op": {"action": "unknown"}})
            self.systemctl.assert_not_called()
            state.side_effect = ["running", "stopped"]
            result = manage.manage({"op": {"action": "stop"}})
            self.assertEqual(result, {"status": "stopped"})
            self.systemctl.assert_called_once_with("stop", "astryx-xray.service")

    def test_check_does_not_require_root_or_expose_client(self):
        system = self.replace("Path", MagicMock())
        system.return_value.read_text.return_value = 'ID=ubuntu\nVERSION_ID="22.04"'
        self.replace("platform", MagicMock())
        manage.platform.machine.return_value = "aarch64"
        self.replace("status", MagicMock(return_value="running"))
        with patch.object(manage.os, "geteuid", return_value=1000):
            self.assertEqual(manage.manage({"op": {"action": "check"}}), {"status": "running"})
            with self.assertRaisesRegex(manage.Failure, "permission"):
                manage.manage({"op": {"action": "import"}})
        self.systemctl.assert_not_called()

    def test_entry_point_formats_reports_and_strips_unexpected_errors(self):
        def invoke():
            output = io.StringIO()
            with redirect_stdout(output):
                manage.main({"op": {"action": "check"}})
            line = output.getvalue().strip()
            self.assertTrue(line.startswith("ASTRYX:"))
            return json.loads(line[len("ASTRYX:"):])

        self.replace("check_platform", MagicMock())
        state = self.replace("status", MagicMock(return_value="absent"))
        self.assertEqual(invoke(), {"status": "absent"})
        state.side_effect = manage.Failure("platform")
        self.assertEqual(invoke(), {"error": "platform"})
        state.side_effect = RuntimeError("sensitive diagnostic")
        self.assertEqual(invoke(), {"error": "internal"})

    def test_install_and_recovery_only_return_the_client(self):
        self.replace("check_platform", MagicMock())
        state = self.replace("status", MagicMock(side_effect=["absent", "running"]))
        install = self.replace("install", MagicMock())
        manage.ROOT.mkdir()
        (manage.ROOT / "client.json").write_text('{"port": 8443}')
        (manage.ROOT / "config.json").write_text('{"privateKey": "secret"}')
        request = {"op": {"action": "install", "port": 8443, "sni": "tls.example.org"}, "version": "v1.2.3"}
        result = {"status": "running", "client": {"port": 8443}}
        with patch.object(manage, "open", lambda *_: (self.base / "lock").open("a"), create=True), \
                patch.object(manage.os, "geteuid", return_value=0):
            self.assertEqual(manage.manage(request), result)
            state.side_effect = ["running", "running"]
            self.assertEqual(manage.manage({"op": {"action": "import"}}), result)
            state.side_effect = ["running"]
            with self.assertRaisesRegex(manage.Failure, "conflict"):
                manage.manage(request)
        install.assert_called_once_with(8443, "tls.example.org", "v1.2.3")

    def test_download_checks_digest_before_unpacking(self):
        payload = io.BytesIO()
        with zipfile.ZipFile(payload, "w") as archive:
            archive.writestr("xray", b"test binary")
        blob = payload.getvalue()
        digest = hashlib.sha256(blob).hexdigest().encode()

        def fetch(address, **kwargs):
            stream = io.BytesIO(b"SHA2-256= " + digest if address.endswith(".dgst") else blob)
            stream.geturl = lambda: address
            return stream

        with patch.object(manage.platform, "machine", return_value="x86_64"), \
                patch.object(manage.urllib.request, "urlopen", side_effect=fetch):
            self.assertEqual(manage.download("v1.2.3"), b"test binary")
            digest = b"0" * 64
            with self.assertRaisesRegex(manage.Failure, "download"):
                manage.download("v1.2.3")

    def install(self, states):
        self.replace("status", MagicMock(side_effect=states))
        self.replace("download", MagicMock(return_value=b"not executable"))
        self.command.return_value = "PrivateKey: " + "P" * 43 + "\nPassword (PublicKey): " + "A" * 43
        manage.install(8443, "tls.example.org", "v1.2.3")

    def test_install_keeps_private_key_off_client(self):
        self.install(["stopped", "running"])
        self.systemctl.assert_any_call("enable", "--now", manage.SERVICE)
        self.assertEqual(manage.UNIT.read_text(), manage.UNIT_TEXT)
        for filename in ("config.json", "client.json"):
            self.assertEqual((manage.ROOT / filename).stat().st_mode & 0o777, 0o600)
        client = json.loads((manage.ROOT / "client.json").read_text())
        self.assertNotIn("P" * 43, json.dumps(client))
        self.assertEqual(client["public_key"], "A" * 43)
        inbound = json.loads((manage.ROOT / "config.json").read_text())["inbounds"][0]
        self.assertEqual(inbound["settings"]["clients"][0]["id"], client["uuid"])
        self.assertEqual(inbound["port"], client["port"])
        reality = inbound["streamSettings"]["realitySettings"]
        self.assertEqual(reality["shortIds"], [client["short_id"]])
        self.assertEqual(reality["privateKey"], "P" * 43)
        self.assertEqual(reality["target"], client["sni"] + ":443")

    def test_failed_start_rolls_back_files_and_unit(self):
        with self.assertRaisesRegex(manage.Failure, "service"):
            self.install(["stopped", "failed"])
        self.assertIn(call("disable", "--now", manage.SERVICE), self.systemctl.call_args_list)
        self.assertFalse(manage.UNIT.exists())
        self.assertFalse(manage.ROOT.exists())

    def test_racing_install_preserves_existing_unit(self):
        manage.UNIT.write_text("someone else's unit")
        with self.assertRaisesRegex(manage.Failure, "service"):
            self.install([])
        self.assertEqual(manage.UNIT.read_text(), "someone else's unit")
        self.assertFalse(manage.ROOT.exists())
        self.systemctl.assert_not_called()

    def test_failed_cleanup_is_not_reported_as_success(self):
        self.systemctl.side_effect = ["", "", RuntimeError("failed to stop")]
        with self.assertRaisesRegex(manage.Failure, "rollback"):
            self.install(["stopped", "failed"])
        self.assertTrue(manage.UNIT.is_file())
        self.assertTrue(manage.ROOT.is_dir())


if __name__ == "__main__":
    unittest.main()
