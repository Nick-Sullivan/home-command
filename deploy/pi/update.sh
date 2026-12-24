#!/bin/bash
# Installs the newest Home Command release on the Pi, if there is one.
# Runs as root from homecommand-update.timer every minute; firstboot.sh
# installs it as /usr/local/sbin/homecommand-update.
#
# The newest release is the one GitHub's releases/latest points at (tags with
# a "-", like v0.3.0-rc1, are prereleases and never picked). It is downloaded,
# checked against its .sha256, unpacked to $ROOT/releases/<tag> and switched to
# through the $ROOT/current symlink. If the hub then doesn't answer
# /api/health, the previous release is switched back and the tag is listed in
# $STATE/bad-tags, so it isn't tried again.
#
# A release may carry hub.toml, encrypted (config/hub.toml.age). If this Pi has
# the key ($KEY), it's decrypted, checked with the new hub, and used; if the
# hub then doesn't start, the old one comes back with the old release.
# Without the key, the Pi keeps the hub.toml it has.
#
# The GitHub repo is hub.toml's [deploy] repo ("owner/name").
#
# Overrides, for testing: HOMECOMMAND_CONFIG (hub.toml), HOMECOMMAND_REPO,
# HOMECOMMAND_KEY, HOMECOMMAND_ROOT, HOMECOMMAND_STATE,
# HOMECOMMAND_TAG (skip the lookup),
# HOMECOMMAND_BASE_URL (where <tag>/homecommand-aarch64.tar.gz is), SYSTEMCTL,
# HOMECOMMAND_PREFIX (put before /etc/systemd and /usr/local), HOMECOMMAND_HEALTH,
# HOMECOMMAND_TRIES and HOMECOMMAND_TRY_EVERY (seconds). See test_update.sh.
set -euo pipefail

CONFIG="${HOMECOMMAND_CONFIG:-/etc/homecommand/hub.toml}"
KEY="${HOMECOMMAND_KEY:-/etc/homecommand/age.key}"
ROOT="${HOMECOMMAND_ROOT:-/opt/homecommand}"
STATE="${HOMECOMMAND_STATE:-/var/lib/homecommand}"
SYSTEMCTL="${SYSTEMCTL:-systemctl}"
ASSET=homecommand-aarch64.tar.gz
PREFIX="${HOMECOMMAND_PREFIX:-}"
HEALTH="${HOMECOMMAND_HEALTH:-http://localhost:8080/api/health}"
TRIES="${HOMECOMMAND_TRIES:-12}"   # how often to ask a new release if it's up
TRY_EVERY="${HOMECOMMAND_TRY_EVERY:-5}"
KEEP=3   # releases kept on disk, the live one included

mkdir -p "$ROOT/releases" "$ROOT/go2rtc" "$STATE"
touch "$STATE/bad-tags"

exec 9>"$STATE/update.lock"
if ! flock -n 9; then
  echo "Another update is running"
  exit 0
fi

function log {
  echo "$*"
}

# Setup steps for the status page (deploy/pi/status/server.py): one JSON line
# per step change. A failing command marks the current step failed.
STEP=release
function progress {
  local detail="${3:-}"
  detail="${detail//\\/\\\\}"
  # "boot" and "up" (seconds since boot) give the age when the clock jumps:
  # the Pi has no clock battery, so "at" can be hours off until NTP sets it.
  printf '{"step":"%s","state":"%s","detail":"%s","at":%s,"boot":"%s","up":%s}\n' \
    "$1" "$2" "${detail//\"/\\\"}" "$(date +%s)" "$(cat /proc/sys/kernel/random/boot_id)" \
    "$(cut -d" " -f1 /proc/uptime)" >>"$STATE/progress"
  # Keep it short; only the latest line per step matters.
  tail -n 100 "$STATE/progress" >"$STATE/progress.tmp" && mv "$STATE/progress.tmp" "$STATE/progress"
}
set -E
trap 'progress "$STEP" failed "failed (see journalctl -u homecommand-update)"' ERR

function repo_in {
  # A hub.toml's [deploy] repo. Fails if it has none.
  local repo
  repo=$(python3 -c 'import sys, tomllib
print(tomllib.load(open(sys.argv[1], "rb")).get("deploy", {}).get("repo", ""))' "$1" 2>/dev/null) || return 1
  case "$repo" in
    ?*/?*) echo "$repo" ;;
    *) return 1 ;;
  esac
}

REPO="${HOMECOMMAND_REPO:-}"
if [ -z "$REPO" ]; then
  REPO=$(repo_in "$CONFIG") || REPO=""
fi
case "$REPO" in
  ?*/?*) ;;
  *)
    log "No [deploy] repo in $CONFIG"
    progress release failed "hub.toml has no [deploy] repo = \"owner/name\""
    exit 0 ;;
esac
BASE_URL="${HOMECOMMAND_BASE_URL:-https://github.com/$REPO/releases/download}"

function wait_for {
  # Run a command until it succeeds, up to $1 tries $TRY_EVERY seconds apart.
  local tries="$1"
  shift
  for _ in $(seq 1 "$tries"); do
    if "$@" >/dev/null 2>&1; then
      return 0
    fi
    sleep "$TRY_EVERY"
  done
  return 1
}

function latest_tag {
  # releases/latest redirects to releases/tag/<tag>. No API, so no rate limit.
  # Returns 1 if there's no release yet, 2 if GitHub can't be reached.
  local url
  if ! url=$(curl -fsSL -o /dev/null -w '%{url_effective}' \
    "https://github.com/$REPO/releases/latest"); then
    return 2
  fi
  case "$url" in
    */releases/tag/*) echo "${url##*/}" ;;
    *) return 1 ;;
  esac
}

function install_packages {
  # go2rtc runs ffmpeg for the garage camera.
  if ! command -v ffmpeg >/dev/null; then
    log "Installing ffmpeg"
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y ffmpeg
  fi
  # For the hub.toml in releases.
  if [ -f "$KEY" ] && ! command -v age >/dev/null; then
    log "Installing age"
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y age
  fi
}

function install_go2rtc {
  local version="$1"
  if [ "$(cat "$ROOT/go2rtc/VERSION" 2>/dev/null)" = "$version" ]; then
    return 0
  fi
  log "Downloading go2rtc $version"
  curl -fsSL -o "$ROOT/go2rtc/go2rtc.download" \
    "https://github.com/AlexxIT/go2rtc/releases/download/v$version/go2rtc_linux_arm64"
  chmod 755 "$ROOT/go2rtc/go2rtc.download"
  mv "$ROOT/go2rtc/go2rtc.download" "$ROOT/go2rtc/go2rtc"
  echo "$version" >"$ROOT/go2rtc/VERSION"
}

function install_units {
  # Copies the release's systemd units and the updater itself into place.
  # Returns 0 if any of them changed.
  local dir="$1" changed=1 unit
  for unit in hub.service go2rtc.service homecommand-update.service homecommand-update.timer; do
    if ! cmp -s "$dir/deploy/pi/$unit" "$PREFIX/etc/systemd/system/$unit"; then
      install -m 644 "$dir/deploy/pi/$unit" "$PREFIX/etc/systemd/system/$unit"
      changed=0
    fi
  done
  if ! cmp -s "$dir/deploy/pi/update.sh" "$PREFIX/usr/local/sbin/homecommand-update"; then
    install -m 755 "$dir/deploy/pi/update.sh" "$PREFIX/usr/local/sbin/homecommand-update"
  fi
  return "$changed"
}

function install_status {
  # The status page from the release. Returns 0 if it changed.
  local dir="$1" changed=1
  if ! cmp -s "$dir/deploy/pi/homecommand-status.service" "$PREFIX/etc/systemd/system/homecommand-status.service"; then
    install -m 644 "$dir/deploy/pi/homecommand-status.service" "$PREFIX/etc/systemd/system/"
    "$SYSTEMCTL" daemon-reload
    changed=0
  fi
  if ! cmp -s "$dir/deploy/pi/status/server.py" "$PREFIX/usr/local/lib/homecommand/status.py"; then
    install -d "$PREFIX/usr/local/lib/homecommand"
    install -m 644 "$dir/deploy/pi/status/server.py" "$PREFIX/usr/local/lib/homecommand/status.py"
    changed=0
  fi
  return "$changed"
}

function replace_config {
  # Swaps in a hub.toml atomically, keeping its owner and permissions.
  cp -p "$CONFIG" "$CONFIG.new"
  cat "$1" >"$CONFIG.new"
  mv "$CONFIG.new" "$CONFIG"
}

function check_release_config {
  # Decrypts the release's hub.toml to $TMP/hub.toml, if it has one and this
  # Pi has the key. Returns 1, with the reason in $PROBLEM, if it can't be used.
  local dir="$1"
  if [ ! -f "$dir/config/hub.toml.age" ] || [ ! -f "$KEY" ]; then
    return 0
  fi
  if ! age --decrypt -i "$KEY" "$dir/config/hub.toml.age" >"$TMP/decrypted" 2>/dev/null; then
    PROBLEM="can't open its hub.toml with this Pi's key"
  elif ! repo_in "$TMP/decrypted" >/dev/null; then
    PROBLEM="its hub.toml has no [deploy] repo"
  elif ! HUB_CONFIG="$TMP/decrypted" "$dir/hub" go2rtc-config --output "$TMP/streams.json" >/dev/null 2>&1; then
    PROBLEM="its hub can't use its hub.toml"
  else
    mv "$TMP/decrypted" "$TMP/hub.toml"
    return 0
  fi
  return 1
}

function switch_to {
  # Points current at a release, atomically.
  ln -sfn "releases/$1" "$ROOT/current.new"
  mv -T "$ROOT/current.new" "$ROOT/current"
}

function restart_services {
  "$SYSTEMCTL" restart go2rtc.service hub.service
}

function prune {
  # Keeps the newest $KEEP releases, always including the live one.
  local live old
  live=$(readlink "$ROOT/current" 2>/dev/null || true)
  live="${live##*/}"
  # By version, not mtime: tar sets each release's mtime from the archive.
  # shellcheck disable=SC2012  # tag names are plain
  ls -1 "$ROOT/releases" | sort -rV | tail -n +"$((KEEP + 1))" | while read -r old; do
    if [ "$old" != "$live" ]; then
      log "Removing old release $old"
      rm -rf -- "${ROOT:?}/releases/$old"
    fi
  done
}

TAG="${HOMECOMMAND_TAG:-}"
if [ -z "$TAG" ]; then
  rc=0
  TAG=$(latest_tag) || rc=$?
  if [ "$rc" -eq 1 ]; then
    log "No release found at github.com/$REPO"
    progress release failed "no release on GitHub yet: push to main"
    exit 0
  elif [ "$rc" -ne 0 ]; then
    log "Can't reach github.com"
    progress release failed "can't reach GitHub (no internet yet?)"
    exit 0
  fi
fi
case "$TAG" in
  v*) ;;
  *) log "Unexpected tag '$TAG'"; exit 1 ;;
esac

CURRENT=$(readlink "$ROOT/current" 2>/dev/null || true)
CURRENT="${CURRENT##*/}"
if [ "$TAG" = "$CURRENT" ]; then
  exit 0
fi
if grep -qxF "$TAG" "$STATE/bad-tags"; then
  exit 0
fi

log "Updating ${CURRENT:-(nothing)} -> $TAG"
progress release ok "$TAG"
STEP=packages
progress packages working "ffmpeg"
install_packages
progress packages ok

STEP=download
progress download working "$TAG"
DIR="$ROOT/releases/$TAG"
TMP=$(mktemp -d)
trap 'rm -rf -- "$TMP"' EXIT
curl -fsSL -o "$TMP/$ASSET" "$BASE_URL/$TAG/$ASSET"
curl -fsSL -o "$TMP/$ASSET.sha256" "$BASE_URL/$TAG/$ASSET.sha256"
if ! (cd "$TMP" && sha256sum -c --quiet "$ASSET.sha256" 2>/dev/null); then
  log "$ASSET doesn't match its .sha256"
  progress download failed "the download is corrupt (checksum mismatch); will retry"
  exit 1
fi
rm -rf -- "${DIR:?}"
mkdir -p "$DIR"
tar -xzf "$TMP/$ASSET" -C "$DIR"
if [ "$(cat "$DIR/VERSION")" != "$TAG" ]; then
  log "$ASSET says it is $(cat "$DIR/VERSION"), not $TAG"
  progress download failed "the download says it is $(cat "$DIR/VERSION"), not $TAG"
  exit 1
fi

# Before anything live is touched.
PROBLEM=
if ! check_release_config "$DIR"; then
  log "$TAG: $PROBLEM; not trying it again"
  echo "$TAG" >>"$STATE/bad-tags"
  progress download failed "$TAG: $PROBLEM"
  exit 1
fi

install_go2rtc "$(cat "$DIR/deploy/pi/GO2RTC_VERSION")"
if install_units "$DIR"; then
  "$SYSTEMCTL" daemon-reload
  "$SYSTEMCTL" enable go2rtc.service hub.service homecommand-update.timer
fi
progress download ok "$TAG"

STEP=start
progress start working "$TAG"
NEW_CONFIG=
if [ -f "$TMP/hub.toml" ] && ! cmp -s "$TMP/hub.toml" "$CONFIG"; then
  log "Using the hub.toml in $TAG"
  cp -p "$CONFIG" "$CONFIG.previous"
  replace_config "$TMP/hub.toml"
  NEW_CONFIG=1
fi
switch_to "$TAG"
restart_services

if wait_for "$TRIES" curl -fs "$HEALTH"; then
  log "Now running $TAG"
  progress start ok "$TAG"
  if install_status "$DIR"; then
    "$SYSTEMCTL" restart homecommand-status.service
  fi
  prune
  exit 0
fi

log "$TAG did not answer $HEALTH; not trying it again"
echo "$TAG" >>"$STATE/bad-tags"
if [ -n "$NEW_CONFIG" ]; then
  replace_config "$CONFIG.previous"
fi
if [ -n "$CURRENT" ] && [ -d "$ROOT/releases/$CURRENT" ]; then
  log "Going back to $CURRENT"
  progress start failed "$TAG didn't start; went back to $CURRENT"
  switch_to "$CURRENT"
  if install_units "$ROOT/releases/$CURRENT"; then
    "$SYSTEMCTL" daemon-reload
  fi
  install_go2rtc "$(cat "$ROOT/releases/$CURRENT/deploy/pi/GO2RTC_VERSION")"
  restart_services
else
  progress start failed "$TAG didn't start (see journalctl -u hub)"
fi
exit 1
