# Records the garage camera while you open and close the door, for the
# vision lab (see vision-lab/README.md). Run from the repo root:
#   mise run record-clip open-close-day
#   mise run record-clip idle-dusk -Seconds 3600
# Ctrl+C stops it early; what was recorded so far is kept.
#
# Saves to vision-lab\data\<name>\ (gitignored: it's footage of your garage):
#   sub.mkv, main.mkv  the camera's substream and main stream, video copied
#                      (not re-encoded), each frame stamped with its arrival
#                      time in Unix seconds (the garage camera's own
#                      timestamps are broken)
#   meross.csv         the opener's open/closed, read about once a second
#                      (reading only; it never moves the door)
param(
    [Parameter(Mandatory)] [string] $Name,
    [int] $Seconds = 180,
    # As named in config/hub.toml.
    [string] $Camera = 'garage',
    [string] $Door = 'garage_door'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

$ffmpeg = Join-Path $root 'tools\ffmpeg.exe'
if (-not (Test-Path $ffmpeg)) { throw "tools\ffmpeg.exe is missing (see README: go2rtc needs it too)" }
$out = Join-Path $PSScriptRoot "data\$Name"
if (Test-Path $out) { throw "$out already exists: pick another name" }

Write-Host 'Building the hub...'
cargo build -q -p hub
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$hub = Join-Path $target 'debug\hub.exe'

# The camera's RTSP address, from the same generator go2rtc uses. It holds
# the password, so it's only kept in memory and never printed.
$tmp = New-TemporaryFile
try {
    & $hub go2rtc-config --output $tmp.FullName
    if ($LASTEXITCODE -ne 0) { throw 'hub go2rtc-config failed' }
    $streams = (Get-Content $tmp.FullName -Raw | ConvertFrom-Json).streams
} finally {
    Remove-Item $tmp.FullName -Force
}
$source = @($streams.$Camera)[0]
if (-not $source) { throw "no camera named '$Camera' in config/hub.toml" }
# go2rtc's wrapper (ffmpeg:...#input=...) off; plain RTSP for the substream.
$sub = ($source -replace '^ffmpeg:', '') -replace '#.*$', ''
if ($sub -notmatch 'subtype=1') { throw "expected the substream in go2rtc's source for '$Camera'" }
$main = $sub -replace 'subtype=1', 'subtype=0'

New-Item -ItemType Directory -Force $out | Out-Null

function Start-Recording($url, $file) {
    # Arrival-time stamps, kept absolute (-copyts) so both streams and
    # meross.csv share one clock. -t is on the input side: on the output it
    # would count from Unix time 0 and stop after one frame.
    $ffArgs = @('-hide_banner', '-loglevel', 'error',
        '-use_wallclock_as_timestamps', '1', '-rtsp_transport', 'tcp', '-timeout', '5000000',
        '-t', "$Seconds", '-i', $url, '-map', '0:v', '-c', 'copy', '-copyts', $file)
    Start-Process -FilePath $ffmpeg -ArgumentList $ffArgs -NoNewWindow -PassThru `
        -RedirectStandardError "$file.log"
}

$csv = Join-Path $out 'meross.csv'
'unix_time,position' | Set-Content $csv
$procs = @(
    Start-Recording $sub (Join-Path $out 'sub.mkv')
    Start-Recording $main (Join-Path $out 'main.mkv')
)
$end = (Get-Date).AddSeconds($Seconds)
Write-Host "Recording '$Name' for up to $Seconds s (Ctrl+C to stop). Move the door from the app now."
try {
    while ((Get-Date) -lt $end -and ($procs | Where-Object { -not $_.HasExited })) {
        $line = & $hub meross state $Door 2>$null
        $t = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds() / 1000
        $position = if ("$line" -match ': (open|closed) ') { $Matches[1] } else { 'error' }
        "$t,$position" | Add-Content $csv
        Write-Host -NoNewline "`r$([int]($end - (Get-Date)).TotalSeconds) s left, door: $position   "
        Start-Sleep -Milliseconds 700
    }
} finally {
    Write-Host ''
    foreach ($p in $procs) {
        if (-not $p.WaitForExit(15000)) { Stop-Process -Id $p.Id -Force }
    }
    foreach ($f in 'sub.mkv', 'main.mkv') {
        $path = Join-Path $out $f
        $log = Get-Content "$path.log" -Raw -ErrorAction SilentlyContinue
        if ($log) { Write-Warning "${f}: $($log.Trim() -replace 'rtsp://\S+', 'rtsp://<hidden>')" }
        if (-not $log) { Remove-Item "$path.log" -ErrorAction SilentlyContinue }
        $size = if (Test-Path $path) { '{0:N1} MB' -f ((Get-Item $path).Length / 1MB) } else { 'missing' }
        Write-Host "$f  $size"
    }
    Write-Host "Saved to $out"
}
