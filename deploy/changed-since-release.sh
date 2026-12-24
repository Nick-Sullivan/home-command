#!/bin/bash
# Says whether the hub needs a release: "true" if anything the Pi runs has
# changed since the last one. Used by .github/workflows/release.yml, so a
# change to the docs or the app doesn't restart the hub.
#
# It compares with the last release, not the last push: a change whose run
# failed or was skipped is still released by the next one.
#   deploy/changed-since-release.sh [commit]
set -euo pipefail
cd "$(dirname "$0")/.."
commit="${1:-HEAD}"

# What goes into the release (see "Package" in release.yml).
PATHS=(
  hub/Cargo.toml hub/src
  Cargo.toml Cargo.lock rust-toolchain.toml .cargo
  config/go2rtc.yaml config/go2rtc.pi.yaml config/hub.toml.age
  deploy/pi/update.sh deploy/pi/GO2RTC_VERSION
  deploy/pi/*.service deploy/pi/*.timer deploy/pi/status/server.py
)

if ! last=$(git describe --tags --abbrev=0 --match 'v[0-9]*' --exclude '*-*' "$commit" 2>/dev/null); then
  echo "No release yet" >&2
  echo true
elif git diff --quiet "$last" "$commit" -- "${PATHS[@]}"; then
  echo "Nothing the Pi runs has changed since $last" >&2
  echo false
else
  echo "Changed since $last:" >&2
  git diff --stat "$last" "$commit" -- "${PATHS[@]}" >&2
  echo true
fi
