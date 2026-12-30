#!/usr/bin/env python3
"""Identity migration uses one executable and preserves literal CLI arguments and user data."""
import contextlib
import io
import json
import importlib.machinery
import importlib.util
import os
import socket
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parent.parent

loader = importlib.machinery.SourceFileLoader("clarion_shell_msg", str(ROOT / "resources/clarion-shell-msg"))
shell_msg_spec = importlib.util.spec_from_loader(loader.name, loader)
shell_msg = importlib.util.module_from_spec(shell_msg_spec)
loader.exec_module(shell_msg)


class IdentityCompatibilityTests(unittest.TestCase):
    def test_legacy_commands_forward_literal_arguments_to_the_sibling_binary(self):
        with tempfile.TemporaryDirectory(prefix="clarion wrappers ") as temporary:
            root = Path(temporary)
            for suffix, canonical_name in (
                ("", "clarion"),
                ("-session", "clarion-session"),
                ("-settings", "clarion-settings"),
                ("-shell", "clarion-shell"),
                ("-shell-msg", "clarion-shell-msg"),
            ):
                legacy = root / ("realand" + suffix)
                canonical = root / canonical_name
                shutil.copy2(ROOT / "resources/compat" / legacy.name, legacy)
                canonical.write_text(
                    "#!/usr/bin/env python3\nimport json, sys\n"
                    "print(json.dumps(sys.argv))\n"
                )
                canonical.chmod(0o755)
                arguments = ["spaces stay together", "$(touch should-not-exist)", "\"'`", "line\nbreak"]
                result = subprocess.run(
                    [str(legacy), *arguments], check=True, text=True,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                    cwd=root, timeout=5,
                )
                self.assertEqual(json.loads(result.stdout), [str(canonical), *arguments])
                self.assertFalse((root / "should-not-exist").exists())

    def test_settings_install_removes_the_retired_launcher(self):
        with tempfile.TemporaryDirectory(prefix="clarion settings install ") as temporary:
            root = Path(temporary)
            binary = root / "built-settings"
            binary.write_text("#!/bin/sh\nexit 0\n")
            binary.chmod(0o755)
            prefix = root / "local"
            old = prefix / "bin/clarion-system-settings"
            old.parent.mkdir(parents=True)
            old.write_text("interim launcher\n")
            old_desktop = prefix / "share/applications/clarion-system-settings.desktop"
            old_desktop.parent.mkdir(parents=True)
            old_desktop.write_text("[Desktop Entry]\n")
            retired_root = prefix / "lib/clarion-system-settings/releases/old"
            retired_root.mkdir(parents=True)
            (retired_root / "clarion-system-settings").write_text("interim binary\n")
            result = subprocess.run(
                [sys.executable, str(ROOT / "scripts/install-settings.py"),
                 "--binary", str(binary), "--prefix", str(prefix)],
                check=True, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10,
            )
            receipt = json.loads(result.stdout)
            launcher = prefix / "bin/clarion-settings"
            self.assertTrue(launcher.is_symlink())
            self.assertEqual(launcher.read_bytes(), binary.read_bytes())
            self.assertFalse(old.exists())
            self.assertFalse(old_desktop.exists())
            self.assertIn(str(old), receipt["removed_legacy"])
            self.assertIn(str(old_desktop), receipt["removed_legacy"])
            self.assertEqual(receipt["removed_legacy_root"], str(prefix / "lib/clarion-system-settings"))
            self.assertFalse((prefix / "lib/clarion-system-settings").exists())
            desktop = prefix / "share/applications/clarion-settings.desktop"
            self.assertIn("clarion-settings", desktop.read_text())

    def test_shell_install_preserves_alias_and_does_not_start_a_service(self):
        with tempfile.TemporaryDirectory(prefix="clarion shell install ") as temporary:
            root = Path(temporary)
            binary = root / "clarion-shell"
            binary.write_bytes(b"native shell fixture")
            binary.chmod(0o755)
            assets = root / "icons"
            assets.mkdir()
            (assets / "LICENSE").write_text("test open license\n")
            (assets / "app.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg"/>')
            prefix = root / "local"
            result = subprocess.run(
                [sys.executable, str(ROOT / "scripts/install-shell.py"),
                 "--binary", str(binary), "--assets", str(assets), "--prefix", str(prefix),
                 "--config-root", str(root / "config")],
                check=True, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=10,
            )
            receipt = json.loads(result.stdout)
            self.assertFalse(receipt["service_enabled_or_started"])
            self.assertFalse(receipt["existing_shell_changed"])
            self.assertEqual((prefix / "bin/realand-shell").resolve(),
                             (prefix / "bin/clarion-shell").resolve())
            self.assertEqual((prefix / "bin/realand-shell-msg").resolve(),
                             (prefix / "bin/clarion-shell-msg").resolve())
            self.assertFalse((root / "config/systemd/user/graphical-session.target.wants").exists())

    def test_panel_socket_selection_never_retries_an_authoritative_canonical_socket(self):
        environment = {"XDG_RUNTIME_DIR": "/run/user/fixture"}
        canonical = Path("/run/user/fixture/clarion-shell.sock")
        legacy = Path("/run/user/fixture/realand-shell.sock")
        self.assertEqual(shell_msg.socket_path(environment, present=lambda _: True), canonical)
        self.assertEqual(shell_msg.socket_path(environment, present=lambda p: p == legacy), legacy)
        self.assertEqual(shell_msg.socket_path(environment, present=lambda _: False), canonical)
        self.assertEqual(shell_msg.socket_path({"CLARION_SHELL_SOCKET": "/new", "REALAND_SHELL_SOCKET": "/old"}), Path("/new"))
        self.assertEqual(shell_msg.socket_path({"REALAND_SHELL_SOCKET": "/old"}), Path("/old"))
        with self.assertRaises(ValueError):
            shell_msg.socket_path({"XDG_RUNTIME_DIR": "relative"})

    def test_panel_client_sends_one_literal_command_without_starting_a_shell(self):
        with tempfile.TemporaryDirectory(prefix="clarion-msg-") as temporary:
            path = Path(temporary) / "panel.sock"
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
                server.bind(str(path))
                server.listen(1)
                server.settimeout(1)
                shell_msg.send_command(path, "spotlight")
                client, _ = server.accept()
                with client:
                    client.settimeout(1)
                    self.assertEqual(client.recv(1024), b"spotlight\n")
                    self.assertEqual(client.recv(1), b"")

    def run_shell_msg(self, arguments, reply):
        with tempfile.TemporaryDirectory(prefix="clarion-msg-cli-") as temporary:
            root = Path(temporary)
            path = root / "clarion-shell.sock"
            received = []
            errors = []
            ready = threading.Event()

            def serve():
                try:
                    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as server:
                        server.bind(str(path))
                        server.listen(1)
                        server.settimeout(2)
                        ready.set()
                        client, _ = server.accept()
                        with client:
                            client.settimeout(2)
                            data = bytearray()
                            while not data.endswith(b"\n"):
                                chunk = client.recv(4096)
                                if not chunk:
                                    break
                                data.extend(chunk)
                            received.append(data.decode("utf-8"))
                            client.sendall(reply.encode("utf-8"))
                except OSError as error:
                    errors.append(error)

            server = threading.Thread(target=serve)
            server.start()
            self.assertTrue(ready.wait(timeout=2), "mock shell server did not bind")
            stdout = io.StringIO()
            stderr = io.StringIO()
            environment = {
                "XDG_RUNTIME_DIR": str(root),
                "CLARION_SHELL_SOCKET": "",
                "REALAND_SHELL_SOCKET": "",
            }
            with mock.patch.dict(os.environ, environment, clear=False), \
                    contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                status = shell_msg.main(arguments)
            server.join(timeout=3)
            self.assertFalse(server.is_alive(), "mock shell server did not finish")
            self.assertEqual(errors, [])
            return status, stdout.getvalue(), stderr.getvalue(), received

    def test_cli_sends_subcommand_arguments_and_formats_json_replies(self):
        volume = {"ok": True, "volume": {"available": True, "percent": 42.0, "muted": False}}
        status, stdout, stderr, received = self.run_shell_msg(
            ["volume", "set", "42"], json.dumps(volume) + "\n")
        self.assertEqual(status, 0)
        self.assertEqual(stderr, "")
        self.assertEqual(json.loads(stdout), volume)
        self.assertIn("\n  ", stdout)
        self.assertEqual(received, ["volume set 42\n"])

        catalog = {"protocol": 1, "commands": [{"name": "volume set"}]}
        status, stdout, stderr, received = self.run_shell_msg(
            ["--json", "commands"], json.dumps(catalog) + "\n")
        self.assertEqual(status, 0)
        self.assertEqual(stderr, "")
        self.assertEqual(json.loads(stdout), catalog)
        self.assertNotIn("\n", stdout.strip())
        self.assertEqual(received, ["commands\n"])

    def test_cli_keeps_panel_commands_silent_when_the_socket_acknowledges(self):
        status, stdout, stderr, received = self.run_shell_msg(["close"], "ok\n")
        self.assertEqual(status, 0)
        self.assertEqual(stdout, "")
        self.assertEqual(stderr, "")
        self.assertEqual(received, ["close\n"])

    def test_cli_prints_json_errors_and_rejects_legacy_invalid_replies(self):
        error = {
            "ok": False,
            "error": {"code": "unavailable", "message": "音频服务不可用"},
        }
        status, stdout, stderr, received = self.run_shell_msg(
            ["volume", "set", "50"], json.dumps(error) + "\n")
        self.assertEqual(status, 1)
        self.assertEqual(stdout, "")
        self.assertIn("unavailable", stderr)
        self.assertIn("音频服务不可用", stderr)
        self.assertEqual(received, ["volume set 50\n"])

        status, stdout, stderr, received = self.run_shell_msg(
            ["--json", "volume", "set", "50"], json.dumps(error) + "\n")
        self.assertEqual(status, 1)
        self.assertEqual(json.loads(stdout), error)
        self.assertEqual(received, ["volume set 50\n"])

        status, stdout, stderr, received = self.run_shell_msg(
            ["unknown"], "invalid-command\n")
        self.assertEqual(status, 1)
        self.assertEqual(stdout, "")
        self.assertIn("invalid-command", stderr)
        self.assertEqual(received, ["unknown\n"])


if __name__ == "__main__":
    unittest.main()
