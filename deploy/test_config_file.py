"""config_file.py with real age and the real hub, on a throwaway file and key."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("config_file.py")
TOML = '[deploy]\nrepo = "owner/name"\n'


class ConfigFile(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.plain = Path(folder.name) / "hub.toml"
        self.encrypted = Path(folder.name) / "hub.toml.age"
        self.key = Path(folder.name) / "keys" / "age.key"
        self.plain.write_text(TOML)

    def run_it(self, what, answer=""):
        done = subprocess.run(
            [sys.executable, SCRIPT, what],
            input=answer,
            capture_output=True,
            text=True,
            env=os.environ
            | {"HOMECOMMAND_PLAIN": str(self.plain), "HOMECOMMAND_KEY": str(self.key)},
        )
        return done.returncode, done.stdout + done.stderr

    def test_encrypts_and_back(self):
        code, said = self.run_it("encrypt")
        self.assertEqual(code, 0, said)
        self.assertIn("password manager", said)
        self.assertNotIn("AGE-SECRET-KEY", said)
        self.assertNotIn(b"owner/name", self.encrypted.read_bytes())
        self.assertEqual(self.run_it("check")[0], 0)

        # Nothing changed: the same file, so nothing to commit.
        before = self.encrypted.read_bytes()
        self.assertIn("already up to date", self.run_it("encrypt")[1])
        self.assertEqual(self.encrypted.read_bytes(), before)

        self.plain.write_text(TOML + "# edited\n")
        code, said = self.run_it("check")
        self.assertEqual(code, 1)
        self.assertIn("config-encrypt", said)

        self.assertEqual(self.run_it("decrypt", "n\n")[0], 1)
        self.assertIn("edited", self.plain.read_text())
        self.assertEqual(self.run_it("decrypt", "y\n")[0], 0)
        self.assertEqual(self.plain.read_text(), TOML)

    def test_a_config_the_hub_refuses_is_not_encrypted(self):
        for text in (TOML + "[nonsense]\n", "[hub]\n"):
            self.plain.write_text(text)
            self.assertEqual(self.run_it("encrypt")[0], 1)
            self.assertFalse(self.encrypted.exists())

    def test_a_missing_key_is_never_replaced(self):
        self.run_it("encrypt")
        self.key.unlink()
        self.plain.write_text(TOML + "# edited\n")
        code, said = self.run_it("encrypt")
        self.assertEqual(code, 1)
        self.assertIn("password manager", said)
        self.assertFalse(self.key.exists())
        # As in CI.
        self.assertEqual(self.run_it("check")[0], 0)


if __name__ == "__main__":
    unittest.main()
