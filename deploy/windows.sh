#!/bin/bash
# Runs the hub, or one of the .ps1 scripts, as a Windows program from WSL.
# WSL is on a network of its own: a phone can't reach a hub inside it, and
# hub.local isn't found from it. Windows programs use the laptop's Wi-Fi.
#   deploy/windows.sh hub <args>            like `cargo hub <args>`
#   deploy/windows.sh <script>.ps1 <args>
# The tasks in mise.toml call this.
set -euo pipefail
cd "$(dirname "$0")/.."

# On the Windows drive, apart from WSL's own build in target/.
local_app_data=$(cd /mnt/c && cmd.exe /c 'echo %LOCALAPPDATA%' | tr -d '\r')
export CARGO_TARGET_DIR="$local_app_data\\home-command-target"
# Windows' Terraform can't lock its files in a WSL folder.
export TF_DATA_DIR="$local_app_data\\home-command-terraform"
export WSLENV="${WSLENV:+$WSLENV:}CARGO_TARGET_DIR:TF_DATA_DIR"

what="${1:?usage: $0 hub|<script>.ps1 [args]}"
shift
case "$what" in
hub) exec cargo.exe hub "$@" ;;
# Windows won't run unsigned scripts from a WSL folder without Bypass.
*.ps1) exec powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$(wslpath -w "$what")" "$@" ;;
*)
  echo "usage: $0 hub|<script>.ps1 [args]" >&2
  exit 2
  ;;
esac
