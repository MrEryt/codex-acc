import json
import os
import pty
import select
import termios
from pathlib import Path
import subprocess
import tempfile
import unittest

APP = Path(__file__).resolve().with_name("codex-acc")


def auth(owner, token="initial"):
    return json.dumps({"tokens": {"access_token": token, "account_id": "shared",
                                  "login_owner_id": owner}})


class Menu(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.home = root / ".codex"
        self.store = self.home / ".codex-account"
        self.accounts = self.store / "accounts"
        self.accounts.mkdir(parents=True)
        self.live = self.home / "auth.json"
        self.log = root / "log"
        self.env = dict(HOME=str(root), CODEX_HOME=str(self.home),
                        PATH=f"{root}:/usr/bin:/bin", LOGIN=auth("second"))
        fake = root / "codex"
        fake.write_text('''#!/bin/sh
set -eu
if [ "$1" = login ]; then
    test "$CODEX_HOME" != "$HOME/.codex"
    echo login >> "$HOME/log"
    echo -n "$LOGIN" > "$CODEX_HOME/auth.json"
    exit "${FAIL_LOGIN:-0}"
fi
test "$*" = "app-server daemon restart"
echo restart >> "$HOME/log"
exit "${FAIL_RESTART:-0}"
''')
        fake.chmod(0o700)

    def invoke(self, keys, *args, fail=False, **env):
        result = subprocess.run([APP, *args], input=keys, text=True, capture_output=True,
                                env={**self.env, **env}, timeout=5)
        self.assertEqual(result.returncode, int(fail), result.stderr + result.stdout)
        return result.stdout + result.stderr

    def saved(self, name):
        return self.accounts / (name + ".auth.json")

    def first(self):
        self.live.write_text(auth("first"))
        self.invoke("", "save", "work")
        self.assertFalse(self.log.exists())

    def test_import_existing_session(self):
        self.live.write_text(auth("first"))
        out = self.invoke("\n")
        self.assertIn("default (current)", out)
        self.assertIn("Add account", out)
        self.assertNotIn("Save current session", out)
        self.assertEqual(self.saved("default").read_text(), auth("first"))
        self.assertEqual(self.invoke("", "current").strip(), "default")
        self.invoke("1\npersonal\n")
        self.assertEqual(self.log.read_text(), "login\nrestart\n")
        self.invoke("1\n")
        self.assertEqual(self.live.read_text(), auth("first"))

    def test_existing_profile_keeps_name(self):
        self.first()
        self.assertIn("work (current)", self.invoke("\n"))
        self.assertFalse(self.saved("default").exists())
        self.assertFalse(self.log.exists())

    def test_grouped_menu(self):
        self.first()
        self.saved("personal").write_text(auth("second"))
        out = self.invoke("\n")
        self.assertIn("Codex accounts\n\n  1. personal\n     work (current)\n\n"
                      "  2. Add account\n\n  3. Quit\n", out)
        self.assertFalse(self.log.exists())

    def test_new(self):
        self.invoke("1\nwork\n")
        self.assertEqual(self.live.read_text(), auth("second"))
        self.assertEqual(self.saved("work").stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.log.read_text(), "login\nrestart\n")

    def test_roundtrip(self):
        self.first()
        self.live.write_text(auth("first", "updated"))
        out = self.invoke("1\n../bad\nx-backup\nwork\npersonal\n")
        self.assertIn("already taken", out)
        self.assertEqual(self.saved("work").read_text(), auth("first", "updated"))
        self.assertEqual(self.saved("work-backup").read_text(), auth("first", "updated"))
        self.assertEqual(self.live.read_text(), auth("second"))
        self.assertNotIn("backup", self.invoke("\n"))
        self.invoke("1\n")
        self.assertEqual(self.live.read_text(), auth("first", "updated"))
        self.assertEqual(self.invoke("", "current").strip(), "work")
        self.assertEqual(self.log.read_text(), "login\nrestart\nrestart\n")

    def test_escape_from_name_prompt(self):
        master, slave = pty.openpty()
        self.addCleanup(os.close, master)
        self.addCleanup(os.close, slave)
        settings = termios.tcgetattr(slave)

        def wait_for(label):
            output = b""
            while label not in output:
                self.assertTrue(select.select([master], [], [], 2)[0], output)
                output += os.read(master, 4096)

        with subprocess.Popen([APP], stdin=slave, stdout=slave, stderr=slave,
                              env={**self.env, "TERM": "xterm"}) as process:
            try:
                wait_for(b"Codex accounts")
                os.write(master, b"\n")
                wait_for(b"Esc Cancel")
                os.write(master, b"partial\x1b")
                wait_for(b"Codex accounts")
                os.write(master, b"q")
                self.assertEqual(process.wait(timeout=2), 0)
            finally:
                if process.poll() is None:
                    process.kill()
        self.assertEqual(termios.tcgetattr(slave), settings)
        self.assertFalse(self.log.exists())
        self.assertFalse(self.live.exists())

    def test_cancel_and_duplicate(self):
        self.first()
        self.invoke("1\nother\n", FAIL_LOGIN="1", fail=True)
        self.invoke("1\nother\n", LOGIN=auth("first", "new"), fail=True)
        self.invoke("1\n\n")
        self.assertFalse(self.saved("other").exists())
        self.assertEqual(self.live.read_text(), auth("first"))
        self.assertEqual(self.log.read_text(), "login\nlogin\n")

    def test_unknown(self):
        self.first()
        self.live.write_text(auth("third"))
        self.assertIn("Save current session", self.invoke("\n"))
        self.assertEqual(self.saved("work").read_text(), auth("first"))
        self.assertEqual(self.live.read_text(), auth("third"))

    def test_restore_without_live_and_failed_restart(self):
        self.first()
        self.live.unlink()
        self.assertIn("Restart failed", self.invoke("1\n", FAIL_RESTART="1", fail=True))
        self.assertEqual(self.live.read_text(), auth("first"))
