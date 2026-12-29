# Puts the key for config\hub.toml.age on the Pi, so its updater can read the
# config in each release. Needed once per Pi (prepare-sd.ps1 does it for a new
# card). Run from the repo root, after `mise run config-encrypt`:
#   mise run push-key
# It first checks that the key opens this repo's hub.toml.age on the Pi, and
# says whether that's the config the Pi is using now. It changes nothing else.
param(
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

# ProviderPath: in a WSL folder, the plain path has a prefix scp can't read.
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).ProviderPath
$key = Join-Path $HOME '.config\homecommand\age.key'
$encrypted = Join-Path $repo 'config\hub.toml.age'
foreach ($file in $key, $encrypted) {
    if (-not (Test-Path $file)) { throw "$file is missing: run 'mise run config-encrypt' first" }
}
foreach ($tool in 'ssh', 'scp') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "$tool is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
    }
}

$ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
$target = "admin@$Pi"

# The key only ever goes in a folder that nobody else can read.
Write-Host "Sending the key to $Pi..."
& ssh @ssh $target 'mkdir -p -m 700 ~/homecommand-key'
if ($LASTEXITCODE -ne 0) {
    throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
}
& scp @ssh -q $key $encrypted (Join-Path $PSScriptRoot 'apply-key.sh') "${target}:homecommand-key/"
if ($LASTEXITCODE -ne 0) {
    & ssh @ssh $target 'rm -rf ~/homecommand-key'
    throw "Couldn't copy the key to $Pi"
}
& ssh @ssh $target 'bash ~/homecommand-key/apply-key.sh'
if ($LASTEXITCODE -ne 0) { exit 1 }
