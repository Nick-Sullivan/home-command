#!/bin/bash
# Run on the Pi after deploy/push.sh. Installs what the hub needs, builds it,
# and (re)starts the hub and go2rtc as systemd services. Safe to rerun.
set -euo pipefail

if [ "$EUID" -eq 0 ]; then
  echo "This script must not be run as root" >&2
  exit 1
fi

GO2RTC_VERSION=1.9.15   # same as the laptop's tools/go2rtc.exe
REPO="$HOME/home_command"
cd "$REPO"
chmod 600 deploy/hub.env config/hub.toml   # they hold passwords
# A hub.env saved on Windows has CRLFs; systemd would keep the \r in values.
sed -i 's/\r$//' deploy/hub.env

function wait_for {
  # Run a command until it succeeds, up to $1 tries 5 seconds apart.
  local tries="$1"
  shift
  for _ in $(seq 1 "$tries"); do
    if "$@" >/dev/null 2>&1; then
      return 0
    fi
    sleep 5
  done
  return 1
}

function install_service {
  sed -e "s|@USER@|$USER|g" -e "s|@HOME@|$HOME|g" "deploy/$1" \
    | sudo tee "/etc/systemd/system/$1" >/dev/null
  sudo systemctl daemon-reload
  sudo systemctl enable "$1"
}

echo "Installing dependencies"
sudo apt update
sudo apt install -y build-essential pkg-config curl ffmpeg

if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
  echo "Installing Rust (the version comes from rust-toolchain.toml)"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --profile minimal --default-toolchain none
fi
export PATH="$HOME/.cargo/bin:$PATH"

mkdir -p tools
if ! tools/go2rtc -version 2>/dev/null | grep -q "$GO2RTC_VERSION"; then
  echo "Downloading go2rtc $GO2RTC_VERSION"
  curl -fL -o tools/go2rtc.download \
    "https://github.com/AlexxIT/go2rtc/releases/download/v$GO2RTC_VERSION/go2rtc_linux_arm64"
  chmod +x tools/go2rtc.download
  mv tools/go2rtc.download tools/go2rtc
fi

echo "Building the hub (the first build takes a while)"
cargo build --release -p hub

echo "Starting go2rtc and the hub"
install_service go2rtc.service
install_service hub.service
sudo systemctl restart go2rtc.service
sudo systemctl restart hub.service

echo "Waiting for the hub API"
if ! wait_for 12 curl -fs http://localhost:8080/api/health; then
  echo "The hub did not answer; see: sudo journalctl -u hub -e" >&2
  exit 1
fi

echo "Setup complete"
echo "  Hub API:   http://$(hostname).local:8080/api/health"
echo "  Logs:      sudo journalctl -u hub -u go2rtc -e"
