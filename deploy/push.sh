#!/bin/bash
# Copy the repo to the Pi, from the laptop (Git Bash), at the repo root:
#   deploy/push.sh user@homehub.local
# Includes the gitignored config/hub.toml and deploy/hub.env. Safe to rerun;
# the Pi keeps its target/ so rebuilds are incremental.
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: deploy/push.sh user@host" >&2
  exit 1
fi
HOST="$1"

cd "$(dirname "$0")/.."
for f in config/hub.toml deploy/hub.env; do
  if [ ! -f "$f" ]; then
    echo "$f is missing (see deploy/README.md)" >&2
    exit 1
  fi
done

tar -cz \
  --exclude=./.git \
  --exclude=./target \
  --exclude=./tools \
  --exclude=./app \
  --exclude=./recordings \
  --exclude=./notes.txt \
  . | ssh "$HOST" 'mkdir -p ~/home_command && tar -xz -C ~/home_command'

echo "Copied. Now:  ssh $HOST bash home_command/deploy/bootstrap.sh"
