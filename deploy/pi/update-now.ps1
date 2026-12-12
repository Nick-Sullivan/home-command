# Makes the Pi install the newest release now, instead of within 5 minutes.
# Run from the repo root after the release for your tag is published:
#   .\deploy\pi\update-now.ps1
# It runs the same updater as the timer (deploy/pi/update.sh), so a release
# that doesn't start is rolled back just the same.
param(
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

if (-not (Get-Command ssh -ErrorAction SilentlyContinue)) {
    throw "ssh is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
}

$ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
# Waits for the updater to finish (it's a oneshot), then shows what this run
# logged and the version now running.
$remote = @'
start=$(date +%s)
sudo systemctl start homecommand-update.service
status=$?
sudo journalctl -u homecommand-update.service --since "@$start" -o cat --no-pager \
  | grep -v -e '^Starting ' -e '^Finished ' -e 'Deactivated successfully'
echo "Running: $(cat /opt/homecommand/current/VERSION 2>/dev/null || echo nothing)"
exit $status
'@ -replace "`r", ''   # bash on the Pi chokes on CRLF

Write-Host "Checking $Pi for a new release..."
& ssh @ssh "admin@$Pi" $remote | Tee-Object -Variable output
$status = $LASTEXITCODE
if ($status -eq 255) {
    throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
}
if ($status -ne 0) { exit 1 }
if (-not ($output -match '^Updating ')) {
    Write-Host "Nothing new. If you just pushed a tag, its release may still be building: see the repo's Actions tab."
}
