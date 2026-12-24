#!/bin/bash
# Runs on the Pi, from push-config.ps1: installs the hub.toml it copied to
# ~/hub.toml.new, if the hub can read it, and restarts go2rtc and the hub.
# If the hub then doesn't answer /api/health, the old hub.toml goes back.
set -euo pipefail

NEW="$HOME/hub.toml.new"
CONFIG=/etc/homecommand/hub.toml
HUB=/opt/homecommand/current/hub
HEALTH=http://localhost:8080/api/health

work=$(mktemp -d)
trap 'rm -rf -- "$work" "$NEW"' EXIT

if sudo test -f /etc/homecommand/age.key; then
  echo "This Pi gets hub.toml from its releases, so the next one would undo this." >&2
  echo "Run 'mise run config-encrypt', then commit and push." >&2
  exit 1
fi

if sudo cmp -s "$NEW" "$CONFIG"; then
  echo "hub.toml is already up to date on the Pi"
  exit 0
fi

if [ -x "$HUB" ]; then
  # The hub reads the whole file to write go2rtc's camera list, so this
  # catches mistakes before anything is replaced.
  if ! sudo env HUB_CONFIG="$NEW" "$HUB" go2rtc-config --output "$work/streams.json" 2>"$work/error"; then
    echo "The hub can't use this hub.toml, so the Pi keeps the old one:" >&2
    cat "$work/error" >&2
    exit 1
  fi
fi

# What changed, by setting name only: the values include passwords.
echo "Changed settings:"
sudo diff "$CONFIG" "$NEW" | grep '^[<>]' | sed -E 's/^</  removed:/; s/^>/  added:  /; s/=.*/= .../' || true

sudo install -m 640 -o root -g homecommand "$CONFIG" "$CONFIG.previous"
sudo install -m 640 -o root -g homecommand "$NEW" "$CONFIG"

if [ ! -x "$HUB" ]; then
  echo "Saved. The hub isn't installed yet; it will use this when it is."
  exit 0
fi

echo "Restarting go2rtc and the hub..."
sudo systemctl restart go2rtc.service hub.service
for _ in $(seq 1 12); do
  if curl -fsS -m 3 "$HEALTH" >/dev/null 2>&1; then
    echo "The hub is running with the new hub.toml."
    exit 0
  fi
  sleep 5
done

echo "The hub didn't start with the new hub.toml; putting the old one back." >&2
sudo install -m 640 -o root -g homecommand "$CONFIG.previous" "$CONFIG"
sudo systemctl restart go2rtc.service hub.service
echo "See why with: ssh admin@hub.local sudo journalctl -u hub -e" >&2
exit 1
