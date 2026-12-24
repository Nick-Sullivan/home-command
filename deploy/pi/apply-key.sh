#!/bin/bash
# Installs the key for config/hub.toml.age. push-key.ps1 copies this, the key
# and hub.toml.age into ~/homecommand-key on the Pi and runs it there.
set -euo pipefail
cd ~/homecommand-key
trap 'rm -rf -- ~/homecommand-key' EXIT
LIVE=/etc/homecommand/hub.toml

if ! command -v age >/dev/null; then
  echo "Installing age..."
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq age >/dev/null
fi

age --decrypt -i age.key hub.toml.age >hub.toml
if sudo cmp -s hub.toml "$LIVE"; then
  echo "The key works. The hub.toml in git is the one this Pi is using."
else
  echo "The key works. The hub.toml in git differs from the one this Pi is using,"
  echo "and the next release switches to it. Settings that differ (names only):"
  { sudo diff "$LIVE" hub.toml || true; } |
    sed -nE 's/^[<>] *#? *([A-Za-z0-9_]+) *=.*/  \1/p' | sort -u
fi
sudo install -m 600 -o root -g root age.key /etc/homecommand/age.key
echo "This Pi now takes hub.toml from its releases."
