#!/bin/bash
# Says whether the hub or the app needs a release: "true" if anything in it has
# changed since its last one. Used by .github/workflows/release.yml, so a
# change to the docs or the app doesn't restart the hub. The hub's releases are
# tagged v*, the app's (uploads to Google Play) app-v*.
#
# It compares with the last release, not the last push: a change whose run
# failed or was skipped is still released by the next one.
#   deploy/changed-since-release.sh hub|app [commit]
set -euo pipefail
cd "$(dirname "$0")/.."
what="${1:-}"
commit="${2:-HEAD}"

case "$what" in
hub)
  TAGS='v[0-9]*'
  # What goes into the release (see "Package" in release.yml).
  PATHS=(
    hub/Cargo.toml hub/src
    Cargo.toml Cargo.lock rust-toolchain.toml .cargo
    config/go2rtc.yaml config/go2rtc.pi.yaml config/hub.toml.age
    deploy/pi/update.sh deploy/pi/GO2RTC_VERSION
    deploy/pi/*.service deploy/pi/*.timer deploy/pi/status/server.py
  )
  ;;
app)
  TAGS='app-v[0-9]*'
  PATHS=(app/lib app/android app/pubspec.yaml app/pubspec.lock app/mise.toml)
  ;;
*)
  echo "usage: $0 hub|app [commit]" >&2
  exit 2
  ;;
esac

if ! last=$(git describe --tags --abbrev=0 --match "$TAGS" --exclude 'v*-*' "$commit" 2>/dev/null); then
  echo "No $what release yet" >&2
  echo true
elif git diff --quiet "$last" "$commit" -- "${PATHS[@]}"; then
  echo "Nothing in the $what has changed since $last" >&2
  echo false
else
  echo "Changed since $last:" >&2
  git diff --stat "$last" "$commit" -- "${PATHS[@]}" >&2
  echo true
fi
