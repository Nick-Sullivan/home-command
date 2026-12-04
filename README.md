# home_command

A local-only home hub (Rust) plus an Android app. The hub talks to
devices directly over their LAN protocols. See [CLAUDE.md](CLAUDE.md) for the
design and the phase plan.

Current stage: the hub runs on a laptop and talks to the Dahua NVR (all cameras
are channels on it); the app shows the cameras live on the home Wi-Fi.

## Layout

```
hub/        Rust crate: drivers, event bus, CLI (`cargo hub ...`)
config/     hub.example.toml (copy to gitignored hub.toml), go2rtc.yaml
tools/      gitignored local binaries (go2rtc.exe, ffmpeg.exe)
app/        Flutter Android app (see app/README.md)
```

## Setup

The Rust toolchain is pinned in `rust-toolchain.toml`.

```sh
cp config/hub.example.toml config/hub.toml   # set the NVR IP and user
# Save the hub user's password as a Windows user env var (persists; restart VS Code):
#   [Environment]::SetEnvironmentVariable('DAHUA_PASS', '...', 'User')
```

On the NVR, create a dedicated **non-admin user** for the hub, and set
every stream you'll use to **H.264** (Encode settings in the camera's web UI).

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

Hub events: `device.online`/`device.offline` (the hub's connection to the NVR),
`camera.online`/`camera.offline` (the NVR losing a camera's video), and
`camera.event` for everything else (including the NVR's own motion events,
which aren't relied on).

Set `RUST_LOG=debug` to also see every raw event and heartbeat.

### Live video (go2rtc)

Download the Windows amd64 build of go2rtc from its GitHub releases page into
`tools/go2rtc.exe`, and ffmpeg (gyan.dev "essentials" build) into
`tools/ffmpeg.exe`: the garage camera's stream needs ffmpeg to fix its
timestamps (see config/go2rtc.yaml). Then:

```sh
export DAHUA_USER=hub NVR_HOST=192.168.1.20   # plus DAHUA_PASS
tools/go2rtc.exe -c config/go2rtc.yaml
```

Then open http://localhost:1984 and play `garage`. Snapshots aren't
available: this NVR's firmware won't serve them.


### App API

`cargo hub run` also serves the app on `0.0.0.0:8080` (`[api]` in hub.toml):

```
GET  /api/health                 {"ok": true}
GET  /api/cameras                [{"name": "garage", "live": true}, ...]
POST /api/cameras/{name}/webrtc  {"type":"offer","sdp":...} -> go2rtc's answer
```

The hub also advertises itself on the network over mDNS as
`_homecommand._tcp` (the name from `[hub] name`, or the computer's name), on
its LAN addresses only (not Tailscale or WSL), so the app lists it on its Hub
screen. Windows Firewall may ask to allow `hub.exe` for that too (UDP 5353).

`live` means go2rtc has a stream of that name. go2rtc's own API stays on
localhost; WebRTC media goes from go2rtc (port 8555) to the phone directly.
Windows Firewall asks to allow `hub.exe` and `go2rtc.exe` the first time;
allow them on private networks so a phone can connect.

### The app

Start go2rtc, then the hub, then the app (`app/`; see its README). On a phone
the hub shows up on the Hub screen by itself; otherwise type its address:
`10.0.2.2:8080` on the emulator, `<laptop LAN IP>:8080` on a phone.

## Checks

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
(cd app && dart format --set-exit-if-changed . && flutter analyze && flutter test)
```

The tests run offline. Parsers are tested against recorded camera traffic in
`hub/tests/fixtures/`. The client and the reconnect logic are tested against a
fake camera on localhost, and the API against a fake go2rtc. The app is tested
with a fake hub and a fake video player.
