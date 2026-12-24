#!/bin/bash
# Runs as root early on the Pi's first boot (cloud-init bootcmd, written by
# prepare-sd.ps1), before the network is up, and needs no network. It:
#   1. moves hub.toml, and the key to newer ones, off the boot partition;
#   2. starts the status page (http://hub.local/), so setup can be watched;
#   3. installs and starts the updater, whose timer keeps trying every
#      minute until the first release is installed.
# bootcmd runs on every boot; this only runs while the card's files exist.
set -euo pipefail

SRC=/boot/firmware/homecommand
STATE=/var/lib/homecommand
exec >>/var/log/homecommand-firstboot.log 2>&1
echo "firstboot $(date -Is)"

function progress {
  # One line per setup step, read by the status page. The Pi has no clock
  # battery, so "at" can be hours off until NTP sets the time: "boot" and "up"
  # (seconds since boot) let the page work out the age anyway.
  printf '{"step":"%s","state":"%s","detail":"%s","at":%s,"boot":"%s","up":%s}\n' \
    "$1" "$2" "${3:-}" "$(date +%s)" "$(cat /proc/sys/kernel/random/boot_id)" \
    "$(cut -d" " -f1 /proc/uptime)" >>"$STATE/progress"
}

mkdir -p "$STATE"
if ! id homecommand >/dev/null 2>&1; then
  useradd --system --no-create-home --shell /usr/sbin/nologin homecommand
fi
# vcgencmd (the status page's power check) needs the video group.
usermod -aG video homecommand

# The boot partition is FAT, readable by any computer the card goes into, so
# hub.toml (it holds the device passwords) moves off it.
install -d -m 750 -o root -g homecommand /etc/homecommand
install -m 640 -o root -g homecommand "$SRC/hub.toml" /etc/homecommand/hub.toml
if [ -f "$SRC/age.key" ]; then
  install -m 600 -o root -g root "$SRC/age.key" /etc/homecommand/age.key
fi

# The status page first: it's what shows the rest of setup.
install -d /usr/local/lib/homecommand
install -m 644 "$SRC/status.py" /usr/local/lib/homecommand/status.py
install -m 644 "$SRC/homecommand-status.service" /etc/systemd/system/
systemctl daemon-reload
systemctl enable homecommand-status.service
# --no-block: cloud-init's bootcmd runs before the units this one follows.
systemctl start --no-block homecommand-status.service
progress card ok

install -m 755 "$SRC/update.sh" /usr/local/sbin/homecommand-update
install -m 644 "$SRC/homecommand-update.service" "$SRC/homecommand-update.timer" \
  /etc/systemd/system/
systemctl daemon-reload
systemctl enable homecommand-update.timer

rm -rf -- "$SRC"
sync
echo "Starting the first update"
systemctl start --no-block homecommand-update.timer homecommand-update.service
echo "firstboot done"
