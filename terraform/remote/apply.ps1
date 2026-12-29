# Sets up the relay that reaches the hub from outside the home (AWS IoT
# Core), then points the hub at it. Run from the repo root:
#   mise run tf:plan          # show what would change; changes nothing
#   mise run tf:apply         # the hub on the Pi (hub.local)
#   mise run tf:apply -Local  # the hub on this computer (mise run dev)
# Needs the AWS CLI signed in to the account (`aws configure`) and Terraform.
# State is in the nicks-terraform-states bucket, like the other projects.
#
# It asks the hub for its certificates (`hub remote certs`; the keys stay on
# the hub), writes them to hub.auto.tfvars.json, runs Terraform (which asks
# before changing anything), and puts the relay's endpoint in
# config\hub.toml under [remote]. For the Pi, `mise run tf:apply` then encrypts
# hub.toml for you to commit and push; without a key this sends it with
# push-config.ps1.
# Running it again changes nothing unless something did.
param(
    # Show Terraform's plan and stop.
    [switch] $Plan,
    # The hub runs on this computer, not the Pi.
    [switch] $Local,
    # The Pi's name on the network.
    [string] $Pi = 'hub.local'
)
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
# ProviderPath: in a WSL folder, the plain path has a prefix scp can't read.
$repo = (Resolve-Path (Join-Path $here '..\..')).ProviderPath
$region = 'ap-southeast-2'
$hubToml = Join-Path $repo 'config\hub.toml'

foreach ($tool in 'terraform', 'aws') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "$tool is missing: install it (e.g. choco install $(if ($tool -eq 'aws') { 'awscli' } else { 'terraform' }))"
    }
}
if (-not $Local -and -not (Get-Command ssh -ErrorAction SilentlyContinue)) {
    throw "ssh is missing: turn on Windows' OpenSSH Client (Settings > System > Optional features)"
}
if (-not (Test-Path $hubToml)) {
    throw "config\hub.toml is missing (see deploy\README.md)"
}
& aws sts get-caller-identity --query Account --output text *> $null
if ($LASTEXITCODE -ne 0) {
    throw "The AWS CLI isn't signed in: run 'aws configure' (or set AWS_PROFILE)"
}

# Proof for AWS that the hub holds its CA's key: the hub signs a
# certificate for this account's registration code. Reading the code
# changes nothing in AWS.
$code = (& aws iot get-registration-code --region $region --query registrationCode --output text).Trim()
if ($LASTEXITCODE -ne 0 -or -not $code) { throw "Couldn't read the IoT registration code" }

Write-Host "Asking the hub for its certificates..."
$certs = if ($Local) {
    Push-Location $repo
    try { & cargo hub remote certs --registration-code $code } finally { Pop-Location }
} else {
    $ssh = @('-o', 'BatchMode=yes', '-o', 'ConnectTimeout=10', '-o', 'StrictHostKeyChecking=accept-new')
    $hub = 'sudo -u homecommand env HUB_CONFIG=/etc/homecommand/hub.toml HUB_STATE=/var/lib/homecommand /opt/homecommand/current/hub'
    & ssh @ssh "admin@$Pi" "$hub remote certs --registration-code $code"
    if ($LASTEXITCODE -eq 255) {
        throw "Couldn't reach $Pi over SSH. Is it on (http://$Pi/), and was its card prepared on this computer?"
    }
}
if ($LASTEXITCODE -ne 0) {
    throw "The hub couldn't make its certificates. Does it have the relay (a release from after 2026-12-13)? The output above says why."
}
# Only the JSON: the hub logs to the same output.
$text = ($certs -join "`n")
$start = $text.IndexOf('{'); $end = $text.LastIndexOf('}')
if ($start -lt 0 -or $end -lt $start) { throw "The hub didn't print its certificates" }
$json = $text.Substring($start, $end - $start + 1)
$hubId = ($json | ConvertFrom-Json).hub_id
# UTF-8 without a byte order mark, which Terraform reads.
[IO.File]::WriteAllText((Join-Path $here 'hub.auto.tfvars.json'), $json, (New-Object Text.UTF8Encoding $false))
Write-Host "Hub $hubId."

& terraform "-chdir=$here" init -input=false
if ($LASTEXITCODE -ne 0) { exit 1 }
if ($Plan) {
    & terraform "-chdir=$here" plan
    exit $LASTEXITCODE
}
& terraform "-chdir=$here" apply
if ($LASTEXITCODE -ne 0) { exit 1 }
$endpoint = (& terraform "-chdir=$here" output -raw iot_endpoint).Trim()
if (-not $endpoint) { throw "Terraform gave no iot_endpoint" }

# Put the endpoint in hub.toml's [remote], keeping everything else.
$toml = [IO.File]::ReadAllText($hubToml)
$nl = if ($toml.Contains("`r`n")) { "`r`n" } else { "`n" }
$line = "endpoint = `"$endpoint`""
if ($toml -match '(?m)^\[remote\]') {
    if ($toml -match '(?ms)^\[remote\][^\[]*?^endpoint[ \t]*=') {
        $toml = [regex]::Replace($toml, '(?ms)(^\[remote\][^\[]*?)^endpoint[ \t]*=[^\r\n]*', "`${1}$line")
    } else {
        $toml = [regex]::Replace($toml, '(?m)^\[remote\][ \t]*\r?$', "[remote]$nl$line")
    }
} else {
    $toml = $toml.TrimEnd() + "$nl$nl# Reaching the hub from outside the home (terraform/remote/apply.ps1).$nl[remote]$nl$line$nl"
}
[IO.File]::WriteAllText($hubToml, $toml, (New-Object Text.UTF8Encoding $false))
Write-Host "config\hub.toml: [remote] endpoint = $endpoint"

if ($Local) {
    Write-Host "Restart 'mise run dev' to connect it, then check with: mise run hub remote probe"
} else {
    if (Test-Path (Join-Path $HOME '.config\homecommand\age.key')) {
        # `mise run tf:apply` encrypts it next: Windows' mise can't run in a WSL folder.
        Write-Host 'If config\hub.toml.age changes, commit and push it, and wait for the Pi to update.'
    } else {
        & (Join-Path $repo 'deploy\pi\push-config.ps1') -Pi $Pi
        if ($LASTEXITCODE -ne 0) { exit 1 }
    }
    Write-Host "Check the relay end to end (it asks the hub's /api/health through IoT Core):"
    Write-Host "  ssh admin@$Pi 'sudo -u homecommand env HUB_CONFIG=/etc/homecommand/hub.toml HUB_STATE=/var/lib/homecommand /opt/homecommand/current/hub remote probe'"
}
