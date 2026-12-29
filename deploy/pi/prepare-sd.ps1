# Prepares a freshly flashed Raspberry Pi OS card to become the hub. Run from
# the repo root, with the card's boot partition (the "bootfs" drive):
#   mise run prepare-sd E:
# Asks for the Wi-Fi, then writes cloud-init's first-boot files and
# config\hub.toml onto the boot partition. The Pi's first boot moves hub.toml
# off it again (firstboot.sh).
param(
    [Parameter(Mandatory)] [string] $Boot,
    # Asked for when not given.
    [string] $Ssid,
    [securestring] $WifiPassword,
    [string] $Country,
    # Where the SSH key that may log in to the Pi lives (made if missing).
    [string] $SshDir = "$HOME\.ssh"
)
$ErrorActionPreference = 'Stop'

# ProviderPath: in a WSL folder, the plain path has a prefix scp can't read.
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).ProviderPath
$Boot = $Boot.TrimEnd('\', '/')
if ($Boot -match '^[A-Za-z]:?$') { $Boot = $Boot.Substring(0, 1) + ':' }
if (-not (Test-Path "$Boot\config.txt") -or -not (Test-Path "$Boot\cmdline.txt")) {
    throw "$Boot doesn't look like a Raspberry Pi boot partition (no config.txt)"
}
$hubToml = Join-Path $repo 'config\hub.toml'
if (-not (Test-Path $hubToml)) {
    throw "config\hub.toml is missing (see deploy\README.md)"
}
# The Pi installs releases from this repo; without it, it never gets the hub.
$toml = Get-Content -Raw $hubToml
if ($toml -notmatch '(?ms)^\[deploy\]\s*$.*?^\s*repo\s*=\s*"([^"/\s]+/[^"/\s]+)"' -or
    $Matches[1] -like 'your-github-name/*') {
    throw 'config\hub.toml needs your GitHub repo: [deploy] repo = "owner/name" (see config\hub.example.toml)'
}

function Get-WifiNetworks {
    # Networks in range, from a fresh scan: @{Ssid; Bands; Signal; Connected}.
    # Empty if this computer has no Wi-Fi or Windows won't list networks
    # (Windows 11 needs location access turned on for that).
    $interfaces = netsh wlan show interfaces 2>$null
    if ($LASTEXITCODE -ne 0) { return @() }
    $guid = $interfaces | Select-String '^\s*GUID\s*:\s*(\S+)' | Select-Object -First 1
    $connected = $interfaces | Select-String '^\s*SSID\s*:\s*(.+?)\s*$' | Select-Object -First 1
    $connected = if ($connected) { $connected.Matches[0].Groups[1].Value }
    if ($guid) {
        # Windows lists what its last scan saw, which can be minutes old.
        try {
            if (-not ('HomeCommandWlan' -as [type])) {
                Add-Type -Name HomeCommandWlan -Namespace '' -ErrorAction Stop -MemberDefinition @'
[DllImport("wlanapi.dll")] public static extern int WlanOpenHandle(uint version, IntPtr reserved, out uint negotiated, out IntPtr handle);
[DllImport("wlanapi.dll")] public static extern int WlanScan(IntPtr handle, ref Guid iface, IntPtr ssid, IntPtr ie, IntPtr reserved);
[DllImport("wlanapi.dll")] public static extern int WlanCloseHandle(IntPtr handle, IntPtr reserved);
'@
            }
            $negotiated = 0; $handle = [IntPtr]::Zero
            if ([HomeCommandWlan]::WlanOpenHandle(2, [IntPtr]::Zero, [ref] $negotiated, [ref] $handle) -eq 0) {
                $id = [Guid] $guid.Matches[0].Groups[1].Value
                [void] [HomeCommandWlan]::WlanScan($handle, [ref] $id, [IntPtr]::Zero, [IntPtr]::Zero, [IntPtr]::Zero)
                [void] [HomeCommandWlan]::WlanCloseHandle($handle, [IntPtr]::Zero)
                Write-Host 'Looking for Wi-Fi networks...'
                Start-Sleep -Seconds 4
            }
        } catch { }  # the old list is still useful
    }
    $found = [ordered] @{}
    $current = $null
    foreach ($line in (netsh wlan show networks mode=bssid 2>$null)) {
        if ($line -match '^SSID \d+\s*:\s*(.*?)\s*$') {
            $name = $Matches[1]
            $current = if ($name) {
                if (-not $found.Contains($name)) {
                    $found[$name] = @{ Ssid = $name; Bands = @(); Signal = 0; Connected = ($name -eq $connected) }
                }
                $found[$name]
            }
        } elseif ($current -and $line -match '^\s*Signal\s*:\s*(\d+)%') {
            $current.Signal = [Math]::Max($current.Signal, [int] $Matches[1])
        } elseif ($current -and $line -match '^\s*Band\s*:\s*(.+?)\s*$' -and $current.Bands -notcontains $Matches[1]) {
            $current.Bands += $Matches[1]
        }
    }
    $found.Values | Sort-Object { -not $_.Connected }, { -$_.Signal }
}

function Select-WifiName {
    # A numbered list of the networks in range, or typing the name.
    $networks = @(Get-WifiNetworks)
    if (-not $networks) { return Read-Host 'Wi-Fi name (SSID)' }
    Write-Host 'Wi-Fi networks in range:'
    $width = ($networks | ForEach-Object { $_.Ssid.Length } | Measure-Object -Maximum).Maximum
    for ($i = 0; $i -lt $networks.Count; $i++) {
        $n = $networks[$i]
        $bands = if ($n.Bands) { ($n.Bands | Sort-Object) -join ', ' } else { '' }
        $note = if ($n.Connected) { 'connected' } else { '' }
        Write-Host ("  {0,2}) {1}  {2,-15} {3}" -f ($i + 1), $n.Ssid.PadRight($width), $bands, $note)
    }
    Write-Host '   0) Another network: type its name'
    if ($networks | Where-Object { $_.Bands -and $_.Bands -notcontains '2.4 GHz' }) {
        Write-Host 'A Pi 3 or older only joins 2.4 GHz networks.'
    }
    while ($true) {
        $pick = Read-Host 'Wi-Fi network (number)'
        if ($pick -eq '0') { return Read-Host 'Wi-Fi name (SSID)' }
        if ($pick -match '^\d+$' -and [int] $pick -ge 1 -and [int] $pick -le $networks.Count) {
            return $networks[[int] $pick - 1].Ssid
        }
    }
}

if (-not $Ssid) { $Ssid = Select-WifiName }
if (-not $WifiPassword) { $WifiPassword = Read-Host 'Wi-Fi password' -AsSecureString }
if (-not $Country) { $Country = Read-Host 'Wi-Fi country code (e.g. AU, GB, US)' }
$Country = $Country.ToUpperInvariant()
$pass = [System.Net.NetworkCredential]::new('', $WifiPassword).Password
if (-not $Ssid -or -not $pass -or $Country -notmatch '^[A-Z]{2}$') {
    throw 'Need a Wi-Fi name, a password and a two-letter country code'
}

function YamlString([string] $s) {
    # A double-quoted YAML string.
    '"' + $s.Replace('\', '\\').Replace('"', '\"') + '"'
}

function Write-LinuxFile([string] $path, [string[]] $lines) {
    # LF line endings and no BOM: cloud-init reads "#cloud-config" literally.
    $text = ($lines -join "`n") + "`n"
    [System.IO.File]::WriteAllText($path, $text, [System.Text.UTF8Encoding]::new($false))
}

# SSH is for debugging: the Pi lets in this laptop's key, never a password.
# With no key yet, make the standard one, so plain `ssh admin@hub.local`
# works. No passphrase, so this script never stops to ask.
$keyPath = @("$SshDir\id_ed25519.pub", "$SshDir\id_rsa.pub") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $keyPath -and (Get-Command ssh-keygen -ErrorAction SilentlyContinue)) {
    New-Item -ItemType Directory -Force $SshDir | Out-Null
    # Windows PowerShell 5.1 drops an empty argument; '""' gets through.
    $empty = if ($PSVersionTable.PSVersion.Major -ge 7) { '' } else { '""' }
    & ssh-keygen -q -t ed25519 -f "$SshDir\id_ed25519" -N $empty -C "$env:USERNAME@$env:COMPUTERNAME"
    if ($LASTEXITCODE -ne 0) { throw 'ssh-keygen failed' }
    $keyPath = "$SshDir\id_ed25519.pub"
    Write-Host "SSH: made a key at $SshDir\id_ed25519"
}
$sshKey = $null
if ($keyPath) {
    $sshKey = (Get-Content -Raw $keyPath).Trim()
    Write-Host "SSH: the Pi lets in $keyPath as admin@hub.local"
} else {
    Write-Host 'SSH: ssh-keygen is missing, so the Pi will have no login at all'
}

# cloud-init reads these three from the boot partition on first boot.
# A new instance-id makes it treat the card as a new machine.
Write-LinuxFile "$Boot\meta-data" @(
    "instance-id: hub-$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())"
)

Write-LinuxFile "$Boot\network-config" @(
    'network:'
    '  version: 2'
    '  wifis:'
    '    wlan0:'
    '      dhcp4: true'
    '      optional: true'
    "      regulatory-domain: $Country"
    '      access-points:'
    "        $(YamlString $Ssid):"
    "          password: $(YamlString $pass)"
)

$userData = @(
    '#cloud-config'
    'hostname: hub'
    'manage_etc_hosts: true'
    'users:'
    '  - name: admin'
    '    groups: users,adm,sudo,netdev,video'
    '    shell: /bin/bash'
    '    lock_passwd: true'
    '    sudo: ALL=(ALL) NOPASSWD:ALL'
)
if ($sshKey) {
    $userData += '    ssh_authorized_keys:'
    $userData += "      - $(YamlString $sshKey)"
}
$userData += @(
    'ssh_pwauth: false'
    # bootcmd runs early (before the network) and on every boot, so the
    # status page starts as soon as possible; firstboot.sh deletes itself.
    'bootcmd:'
    '  - [sh, -c, "if [ -f /boot/firmware/homecommand/firstboot.sh ]; then bash /boot/firmware/homecommand/firstboot.sh; fi"]'
)
if ($sshKey) {
    # Late: the admin user and the SSH host keys exist by then.
    $userData += @(
        'runcmd:'
        '  - [systemctl, enable, --now, ssh]'
    )
}
Write-LinuxFile "$Boot\user-data" $userData

$dest = New-Item -ItemType Directory -Force "$Boot\homecommand"
foreach ($f in 'firstboot.sh', 'update.sh', 'homecommand-update.service',
    'homecommand-update.timer', 'homecommand-status.service') {
    Copy-Item (Join-Path $PSScriptRoot $f) $dest
}
Copy-Item (Join-Path $PSScriptRoot 'status\server.py') "$dest\status.py"
Copy-Item $hubToml $dest
# The key to the hub.toml in releases, if this home keeps it in git
# (deploy\config_file.py).
$ageKey = Join-Path $HOME '.config\homecommand\age.key'
if (Test-Path $ageKey) { Copy-Item $ageKey $dest }

# The new card gives the Pi new SSH keys; forget the old ones, or ssh (and
# push-config.ps1) refuses to connect, warning that the key changed.
$knownHosts = Join-Path $SshDir 'known_hosts'
if ((Test-Path $knownHosts) -and (Get-Command ssh-keygen -ErrorAction SilentlyContinue) -and
    (Select-String -Quiet -SimpleMatch 'hub.local' $knownHosts)) {
    & ssh-keygen -q -R hub.local -f $knownHosts | Out-Null
    Write-Host 'SSH: forgot the old Pi''s key for hub.local (this card makes a new one)'
}

Write-Host 'Card ready. Eject it, put it in the Pi and power it on.'
Write-Host 'About a minute after it joins the Wi-Fi, http://hub.local/ shows its setup.'
