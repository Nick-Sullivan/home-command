# Pairs a phone with the hub on the Pi. Run from the repo root:
#   .\deploy\pi\pair.ps1 nick-pixel
# It shows a QR code: in Home Command, open Hub and scan it. The code works
# once, within 10 minutes. Pairing a name again replaces that phone.
#   .\deploy\pi\pair.ps1 -List              # the paired phones
#   .\deploy\pi\pair.ps1 -Unpair nick-pixel # the hub refuses that phone
# Uses the SSH key prepare-sd.ps1 put on the card, so only this computer can
# pair phones.
param(
    # What the hub calls the phone: letters, digits, - and _.
    [Parameter(Position = 0)] [string] $Name,
    [switch] $List,
    [string] $Unpair,
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

$phone = if ($Unpair) { $Unpair } else { $Name }
if (-not $List) {
    if (-not $phone) {
        throw "Name the phone, e.g. .\deploy\pi\pair.ps1 nick-pixel"
    }
    # It goes into a command line on the Pi.
    if ($phone -notmatch '^[A-Za-z0-9_-]{1,64}$') {
        throw "Phone name '$phone': use letters, digits, - and _ (e.g. nick-pixel)"
    }
}
if (-not (Get-Command ssh -ErrorAction SilentlyContinue)) {
    throw "ssh is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
}

# The QR code is drawn with block characters.
[Console]::OutputEncoding = [Text.Encoding]::UTF8
# -t so Ctrl+C reaches the hub, which then cancels the code.
$ssh = @('-t', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
$hub = 'sudo -u homecommand env HUB_CONFIG=/etc/homecommand/hub.toml HUB_STATE=/var/lib/homecommand /opt/homecommand/current/hub'
$command = if ($List) { "$hub phones" } elseif ($Unpair) { "$hub unpair $phone" } else { "$hub pair $phone" }

& ssh @ssh "admin@$Pi" $command
if ($LASTEXITCODE -eq 255) {
    throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
}
if ($LASTEXITCODE -ne 0) { exit 1 }
