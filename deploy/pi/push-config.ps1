# Sends config\hub.toml to the Pi and restarts the hub with it. Run from the
# repo root after changing hub.toml. Only for a Pi without the key to
# config\hub.toml.age; with it, hub.toml comes with each release (see
# deploy\README.md):
#   mise run push-config
# Uses the SSH key prepare-sd.ps1 put on the card. On the Pi,
# apply-config.sh checks the hub can read the file first, and puts the old
# one back if the hub doesn't start with it.
param(
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

# ProviderPath: in a WSL folder, the plain path has a prefix scp can't read.
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).ProviderPath
$hubToml = Join-Path $repo 'config\hub.toml'
if (-not (Test-Path $hubToml)) {
    throw "config\hub.toml is missing (see deploy\README.md)"
}
foreach ($tool in 'ssh', 'scp') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "$tool is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
    }
}

# A re-flashed card has new SSH keys; accept-new takes the first key it sees
# (prepare-sd.ps1 forgets the old one).
$ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
$target = "admin@$Pi"

Write-Host "Sending hub.toml to $Pi..."
& scp @ssh -q $hubToml (Join-Path $PSScriptRoot 'apply-config.sh') "${target}:"
if ($LASTEXITCODE -ne 0) {
    throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
}
& ssh @ssh $target 'mv hub.toml hub.toml.new && bash apply-config.sh; status=$?; rm -f apply-config.sh; exit $status'
if ($LASTEXITCODE -ne 0) { exit 1 }
