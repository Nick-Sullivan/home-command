# home_command

I use google home for some home automation, but it's just not very reliable. I often need to open up the dedicated apps to perform what I want.

I've also found that AI is quite good at discovering interfaces to interact with hardware.
So I figured, why not create a hub that interacts with the hardware directly? This bypasses the dedicated servers for each brand's device.

## Setup

Device registration is done in `config/hub.toml` (copy
`config/hub.example.toml`): the one file describing a home, passwords
included. go2rtc's camera list is generated from it:

```sh
cargo hub go2rtc-config --output config/go2rtc.streams.json
tools/go2rtc.exe -c config/go2rtc.yaml -c config/go2rtc.streams.json
```

To run the hub on a Raspberry Pi instead of this laptop, see
[deploy/README.md](deploy/README.md).

## Run

All commands are run from the repo root. `cargo hub` is an alias for
`cargo run -q -p hub --`. A `<target>` is a device name from hub.toml (`nvr`)
or a camera name (`garage`, i.e. a channel on the NVR).

```sh
cargo hub dahua info nvr              # model, serial, firmware: proves auth works
cargo hub dahua channels nvr          # channel numbers and their titles
cargo hub dahua codecs nvr            # every channel's streams; flags H.265
cargo hub dahua events nvr            # live events for all channels; Ctrl+C to stop
cargo hub dahua events nvr --record hub/tests/fixtures/dahua/event_stream.<model>.bin
cargo hub run                         # watch all devices, log hub events, serve the app API
```

### App API

`cargo hub run` also serves the app, over HTTPS on `0.0.0.0:8443`
(`[api]` in hub.toml). Only paired phones get in: each shows the client
certificate the hub signed when it paired. Plain HTTP is on
`127.0.0.1:8080` only, for the Pi's status page and updater.

```sh
cargo hub pair nick-pixel             # shows a QR code to scan in the app (hub must be running)
cargo hub phones                      # the paired phones
cargo hub unpair nick-pixel           # the hub refuses that phone from its next request
```

The hub keeps its CA and the paired phones in `state/` (gitignored; on
the Pi, `/var/lib/homecommand`). Pairing is in `hub/src/pairing.rs`.

```
POST /api/pair                   one-time code + the phone's key -> its certificate
GET  /api/health                 {"ok": true} (no certificate needed)
GET  /api/cameras                [{"name": "garage", "live": true}, ...]
POST /api/cameras/{name}/webrtc  {"type":"offer","sdp":...} -> go2rtc's answer
GET  /api/status                 version, uptime, devices, each camera's video, door, lights
```

The garage door and lights endpoints are listed in `hub/src/api.rs`.
`/api/status` feeds the Pi's status page (`http://hub.local/`, see
[deploy/README.md](deploy/README.md)).

The hub also advertises itself on the network over mDNS as
`_homecommand._tcp` (the name from `[hub] name`, or the computer's name), on
its LAN addresses only (not Tailscale or WSL), so the app lists it on its Hub
screen. Windows Firewall may ask to allow `hub.exe` for that too (UDP 5353).

`live` means go2rtc has a stream of that name. go2rtc's own API stays on
localhost; WebRTC media goes from go2rtc (port 8555) to the phone directly.
Windows Firewall asks to allow `hub.exe` and `go2rtc.exe` the first time;
allow them on private networks so a phone can connect.

## Checks

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
(cd app && dart format --set-exit-if-changed . && flutter analyze && flutter test)
```

The tests run offline. Parsers are tested against recorded camera traffic in
`hub/tests/fixtures/`.

## Release

Commit and push, then tag a new version and push the tag:

```powershell
git tag v0.1.1
git push origin v0.1.1
```

GitHub Actions runs the checks and builds the Pi release (about 2 minutes).
The Pi installs it within 5 minutes after that, and
[http://hub.local/](http://hub.local/) shows the new version. If the new hub
doesn't start, the Pi goes back to the old one and never tries that tag again.

- Each release needs a new, higher tag; pushing an old one again does nothing.
- A tag with a hyphen, like `v0.2.0-test`, is a prerelease: it builds, but the
  Pi ignores it.

A release never carries `hub.toml` (it holds passwords). After changing it,
run `.\deploy\pi\push-config.ps1`; release first if the change uses a setting
that's new in this version.

Once it builds, you can update it quicker with:
```powershell
./deploy/pi/update-now.ps1
./deploy/pi/push-config.ps1
```
