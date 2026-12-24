"""Keeps config/hub.toml in git, encrypted, as config/hub.toml.age.

  mise run config-encrypt   after editing hub.toml, before committing
  mise run config-decrypt   on a new computer (put the key in place first)
  mise run config-check     fails if hub.toml was edited but not encrypted

The key is one age key, in ~/.config/homecommand/age.key here and
/etc/homecommand/age.key on the Pi (push-key.ps1 or prepare-sd.ps1 puts it
there). It's never in the repo. The repo is public and keeps every old version,
so anyone who gets the key can read every password that was ever in the file.
"""

import os
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PLAIN = Path(os.environ.get("HOMECOMMAND_PLAIN", REPO / "config" / "hub.toml"))
ENCRYPTED = Path(f"{PLAIN}.age")
KEY = Path(
    os.environ.get(
        "HOMECOMMAND_KEY", Path.home() / ".config" / "homecommand" / "age.key"
    )
)


def run(*command, **options):
    done = subprocess.run([str(c) for c in command], capture_output=True, **options)
    if done.returncode != 0:
        message = done.stderr.decode(errors="replace").strip()
        sys.exit(f"{command[0]} failed: {message}")
    return done.stdout


def decrypted():
    return run("age", "--decrypt", "-i", KEY, ENCRYPTED)


def need_key():
    if not KEY.exists():
        sys.exit(f"There's no key at {KEY}. Copy it there from your password manager.")


def check_config():
    """The hub must accept it, and the Pi must still know where updates are."""
    if not tomllib.loads(PLAIN.read_text("utf-8")).get("deploy", {}).get("repo"):
        sys.exit(f'{PLAIN.name} needs [deploy] repo = "owner/name", or the Pi stops updating')
    with tempfile.TemporaryDirectory() as folder:
        run(
            "cargo", "run", "-q", "-p", "hub", "--", "--config", PLAIN,
            "go2rtc-config", "--output", Path(folder) / "streams.json",
            cwd=REPO,
        )  # fmt: skip


def encrypt():
    if not PLAIN.exists():
        sys.exit(f"{PLAIN} is missing (copy hub.example.toml, or run config-decrypt)")
    check_config()
    if not KEY.exists():
        # A new key would lock out the Pi, which has the old one.
        if ENCRYPTED.exists():
            need_key()
        KEY.parent.mkdir(parents=True, exist_ok=True)
        run("age-keygen", "-o", KEY)
        KEY.chmod(0o600)
        print(f"Made a key: {KEY}")
        print("Save a copy of that file in your password manager now.")
    if ENCRYPTED.exists() and decrypted() == PLAIN.read_bytes():
        print(f"{ENCRYPTED.name} is already up to date")
        return
    recipient = run("age-keygen", "-y", KEY).decode().strip()
    run("age", "--encrypt", "-r", recipient, "-o", ENCRYPTED, PLAIN)
    print(f"Wrote {ENCRYPTED.name}. Commit and push it to send it to the Pi.")


def decrypt():
    need_key()
    text = decrypted()
    if PLAIN.exists() and PLAIN.read_bytes() != text:
        answer = input(f"{PLAIN.name} is different. Replace it? [y/N] ")
        if answer.strip().lower() != "y":
            sys.exit("Left it alone")
    PLAIN.write_bytes(text)
    print(f"Wrote {PLAIN}")


def check():
    if not KEY.exists() or not PLAIN.exists():
        print("No key or no hub.toml here: nothing to check")
    elif not ENCRYPTED.exists() or decrypted() != PLAIN.read_bytes():
        sys.exit(
            f"{PLAIN.name} and {ENCRYPTED.name} differ. If you edited {PLAIN.name}:"
            " mise run config-encrypt. If git has the newer one (after a pull or"
            " a revert): mise run config-decrypt."
        )
    else:
        print(f"{ENCRYPTED.name} is up to date")


if __name__ == "__main__":
    {"encrypt": encrypt, "decrypt": decrypt, "check": check}[sys.argv[1]]()
