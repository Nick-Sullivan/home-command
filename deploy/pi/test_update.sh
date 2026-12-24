#!/bin/bash
# Tests update.sh on Linux, as an ordinary user: releases come from a folder,
# everything is installed under a temporary one, and a fake systemctl starts a
# fake hub that answers /api/health (or doesn't). Run it with
# `mise run test-updater` (on Windows, in WSL).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d)

function stop_hub {
  if [ -f "$T/hub.pid" ]; then
    kill "$(cat "$T/hub.pid")" 2>/dev/null || true
    rm -f -- "$T/hub.pid"
  fi
}
trap 'stop_hub; rm -rf -- "${T:?}"' EXIT

PORT=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
export HOMECOMMAND_ROOT="$T/opt" HOMECOMMAND_STATE="$T/state" HOMECOMMAND_PREFIX="$T/system"
export HOMECOMMAND_CONFIG="$T/etc/hub.toml" HOMECOMMAND_BASE_URL="file://$T/releases"
export HOMECOMMAND_HEALTH="http://127.0.0.1:$PORT/api/health"
export HOMECOMMAND_TRIES=8 HOMECOMMAND_TRY_EVERY=0.5
export SYSTEMCTL="$T/bin/systemctl" PATH="$T/bin:$PATH" PORT T
mkdir -p "$T/bin" "$T/etc" "$T/opt/go2rtc" "$T/releases" \
  "$T/system/etc/systemd/system" "$T/system/usr/local/sbin"
printf '[deploy]\nrepo = "owner/name"\n' >"$T/etc/hub.toml"

# go2rtc is already there, and so is ffmpeg.
cp "$HERE/GO2RTC_VERSION" "$T/opt/go2rtc/VERSION"
printf '#!/bin/sh\n' >"$T/bin/ffmpeg"
cat >"$T/bin/systemctl" <<'S'
#!/bin/bash
echo "$*" >>"$T/systemctl.log"
if [[ "$*" == restart*hub.service* ]]; then
  if [ -f "$T/hub.pid" ]; then
    kill "$(cat "$T/hub.pid")" 2>/dev/null
    while kill -0 "$(cat "$T/hub.pid")" 2>/dev/null; do sleep 0.05; done
  fi
  # Not holding the updater's lock (fd 9), as systemd wouldn't.
  "$T/opt/current/hub" run >/dev/null 2>&1 9>&- &
  echo $! >"$T/hub.pid"
fi
S
chmod +x "$T/bin/"*

# Puts a release up. $2 is "works" or "broken" (its hub stops at once).
function release {
  local tag="$1" hub="$2" pkg="$T/pkg"
  rm -rf -- "${T:?}/pkg"
  mkdir -p "$pkg/deploy/pi/status" "$T/releases/$tag"
  echo "$tag" >"$pkg/VERSION"
  cp "$HERE/update.sh" "$HERE/GO2RTC_VERSION" "$HERE"/*.service "$HERE"/*.timer "$pkg/deploy/pi/"
  cp "$HERE/status/server.py" "$pkg/deploy/pi/status/"
  if [ "$hub" = works ]; then
    cat >"$pkg/hub" <<'P'
#!/usr/bin/env python3
import http.server, os
class Health(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200 if self.path == "/api/health" else 404)
        self.end_headers()
http.server.HTTPServer(("127.0.0.1", int(os.environ["PORT"])), Health).serve_forever()
P
  else
    printf '#!/bin/sh\nexit 1\n' >"$pkg/hub"
  fi
  chmod +x "$pkg/hub"
  tar -czf "$T/releases/$tag/homecommand-aarch64.tar.gz" -C "$pkg" .
  (cd "$T/releases/$tag" && sha256sum homecommand-aarch64.tar.gz >homecommand-aarch64.tar.gz.sha256)
}

function update {
  HOMECOMMAND_TAG="$1" bash "$HERE/update.sh" >"$T/log" 2>&1
}

function fail {
  echo "FAILED: $*"
  cat "$T/log"
  exit 1
}

function running {
  [ "$(cat "$T/opt/current/VERSION")" = "$1" ] || fail "expected $1 to be live"
  # Going back doesn't wait for the old hub to be up again.
  for _ in $(seq 1 40); do
    if curl -fs "$HOMECOMMAND_HEALTH" >/dev/null; then return; fi
    sleep 0.1
  done
  fail "the hub isn't answering"
}

release v0.3.8 works
release v0.3.9 works
update v0.3.8 || fail "first install"
running v0.3.8
update v0.3.9 || fail "v0.3.9"
running v0.3.9
cmp -s "$HERE/update.sh" "$T/system/usr/local/sbin/homecommand-update" || fail "the updater didn't update itself"
echo "ok: installs a release"

release v2026.12.24.31 works
update v2026.12.24.31 || fail "date version"
running v2026.12.24.31
echo "ok: goes from a hand-made version to a dated one"

release v2026.12.24.32 broken
if update v2026.12.24.32; then fail "a broken release should fail"; fi
running v2026.12.24.31
restarts=$(grep -c '^restart.*hub' "$T/systemctl.log")
update v2026.12.24.32 || fail "a known bad release should be skipped"
[ "$(grep -c '^restart.*hub' "$T/systemctl.log")" = "$restarts" ] || fail "a bad release was tried again"
echo "ok: goes back when the hub doesn't start, and doesn't try it again"

release v2026.12.25.9 works
echo "tampered" >>"$T/releases/v2026.12.25.9/homecommand-aarch64.tar.gz"
if update v2026.12.25.9; then fail "a corrupt download should fail"; fi
running v2026.12.24.31
echo "ok: refuses a corrupt download"

release v2027.1.2.100 works
update v2027.1.2.100 || fail "next year"
running v2027.1.2.100
left=$(ls "$T/opt/releases" | sort -V | xargs)
[ "$left" = "v2026.12.24.31 v2026.12.24.32 v2027.1.2.100" ] || fail "kept: $left"
echo "ok: removes the oldest releases"
