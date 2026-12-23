# Fetches the clips the hub recorded when the garage door moved, for the
# vision lab (see vision-lab/README.md). Run from the repo root:
#   .\vision-lab\pull.ps1
# Each goes in vision-lab\data\<when it starts, local time>\ (gitignored:
# it's footage of your garage). Clips are deleted from the Pi once they're
# checked here. Uses the SSH key prepare-sd.ps1 put on the card.
param(
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

foreach ($tool in 'ssh', 'scp') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "$tool is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
    }
}
$ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
$target = "admin@$Pi"
$recordings = '/var/lib/homecommand/recordings'

function Invoke-Pi([string] $command) {
    $out = & ssh @ssh $target $command
    if ($LASTEXITCODE -eq 255) {
        throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
    }
    if ($LASTEXITCODE -ne 0) { throw "Failed on ${Pi}: $command" }
    $out
}

# Clips are named by when they start, in Unix seconds. Anything else there
# (one being written) is left alone.
$clips = @(Invoke-Pi "sudo mkdir -p $recordings && sudo ls -1 $recordings" |
        Where-Object { $_ -match '^\d+$' })
if (-not $clips) {
    Write-Host "No new clips on $Pi."
    return
}

$data = Join-Path $PSScriptRoot 'data'
$staging = Join-Path $data ".pull-$PID"
New-Item -ItemType Directory -Force $staging | Out-Null
$tar = 'door-clips.tar'
try {
    Write-Host "Fetching $($clips.Count) clips from $Pi..."
    $sum = Invoke-Pi "sudo tar -C $recordings -cf - $($clips -join ' ') > $tar && sha256sum $tar"
    $local = Join-Path $staging $tar
    & scp @ssh -q "${target}:$tar" $local
    if ($LASTEXITCODE -ne 0) { throw "Copying the clips from $Pi failed; they're still there" }
    if ((Get-FileHash $local -Algorithm SHA256).Hash -ne ("$sum" -split '\s')[0]) {
        throw "The clips were damaged on the way; they're still on $Pi. Run this again."
    }
    # Windows' own tar: Git's reads C: as a computer's name.
    & "$env:SystemRoot\System32\tar.exe" -xf $local -C $staging
    if ($LASTEXITCODE -ne 0) { throw "Unpacking the clips failed; they're still on $Pi" }

    $done = @()
    foreach ($clip in $clips) {
        $from = Join-Path $staging $clip
        $when = [DateTimeOffset]::FromUnixTimeSeconds([long]$clip).LocalDateTime
        $name = $when.ToString('yyyy-MM-dd_HH-mm-ss')
        $to = Join-Path $data $name
        if (Test-Path $to) {
            # From a run that stopped before it deleted them from the Pi.
            $same = (Get-FileHash (Join-Path $from 'sub.mkv')).Hash -eq
                (Get-FileHash (Join-Path $to 'sub.mkv')).Hash
            if (-not $same) {
                Write-Warning "$name is already here and different: left on $Pi"
                continue
            }
        } else {
            Move-Item $from $to
        }
        $done += $clip
        Write-Host ('{0}  {1:N1} MB' -f $name, ((Get-Item (Join-Path $to 'sub.mkv')).Length / 1MB))
    }
    if ($done) {
        $paths = ($done | ForEach-Object { "$recordings/$_" }) -join ' '
        Invoke-Pi "sudo rm -rf -- $paths"
    }
    Write-Host "Saved to $data"
} finally {
    Remove-Item -Recurse -Force $staging
    & ssh @ssh $target "rm -f $tar"
}
