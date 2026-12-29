# Devices

Each device the hub drives: what it needs in `config/hub.toml` (see
`config/hub.example.toml` for every option) and the commands for checking it
on its own. Run them from the repo root. `cargo hub` is an alias for
`cargo run -q -p hub --`. A command reads the device unless it says it
changes something.

Give every device a DHCP reservation, so its address in hub.toml stays right.

How a driver was worked out, its quirks, and how to add a new device are in
`.claude/skills/add-device/SKILL.md`. Checking against the real hardware from
this laptop is in `.claude/skills/verify/SKILL.md`.

In WSL, use `mise run hub <command>` for each `cargo hub <command>` below: it runs
as a Windows program, on the home network.

## Cameras: Dahua NVR

All cameras are channels on the NVR (`[[dahua]]`, with `[dahua.cameras]`
naming the channels). Use a dedicated non-admin user. Set every stream to
H.264: many Android WebRTC players can't decode H.265.

A `<target>` is a device name from hub.toml (`nvr`) or a camera name
(`garage`, which picks its device and channel).

```sh
cargo hub dahua info nvr              # model, serial, firmware: proves the login works
cargo hub dahua channels nvr          # channel numbers and the titles set on the NVR
cargo hub dahua codecs nvr            # every channel's streams; flags H.265
cargo hub dahua snapshot garage       # saves snapshot.jpg (-o for another name)
cargo hub dahua events nvr            # live events for all channels; Ctrl+C to stop
cargo hub dahua events nvr --record hub/tests/fixtures/dahua/event_stream.<model>.bin
```

### Video: go2rtc

go2rtc restreams the NVR's RTSP as WebRTC without re-encoding. Its camera
list is generated from hub.toml (it holds the camera passwords, so it's
gitignored); `config/go2rtc.yaml` holds the settings that are the same for
every home.

```sh
cargo hub go2rtc-config --output config/go2rtc.streams.json
tools/go2rtc.exe -c config/go2rtc.yaml -c config/go2rtc.streams.json
```

Its UI is on `http://localhost:1984`. Its API stays on localhost; WebRTC
media goes from go2rtc (port 8555) straight to the phone. Windows Firewall
asks to allow `go2rtc.exe` the first time: allow it on private networks.

A camera whose video freezes in the app (it repeats timestamps; the garage
camera does) gets `restamp = true`, which runs it through ffmpeg.

## Garage door: Meross MSG100

`[[meross]]`, with the device key that comes once from the Meross account.
`camera` links the camera shown above the door in the app.

```sh
cargo hub meross info garage_door     # model, firmware, uuid: proves the key works
cargo hub meross state garage_door    # open or closed, and when it last changed
cargo hub meross open garage_door     # CHANGES: moves the door (asks first; --yes skips)
cargo hub meross close garage_door    # CHANGES: moves the door (asks first; --yes skips)
```

Open and close send one command, then poll until the door gets there. They
never resend.

## Garage door seen by its camera

Optional (`[[vision]]`): open, closed, opening or closing from the garage
camera's substream, with the opener's sensor as the fallback and
cross-check. The numbers are for one camera's view: measure your own in
`vision-lab/` (see its README and FINDINGS.md).

```sh
cargo hub vision watch                # the door's state as the camera sees it, live (needs go2rtc)
cargo vision-eval                     # scores the detector on the labelled clips in vision-lab/data
```

To add a clip or change the detector, see `vision-lab/README.md`: the total score
may not get worse (`vision-lab/baseline.json`).

## Lights: Kasa HS110 plug

`[[kasa]]`, one plug per light. Local protocol on TCP 9999, no login.
`camera` links the camera that shows what the light lights.

```sh
cargo hub kasa info driveway_lights   # model, firmware, and the name set in the Kasa app
cargo hub kasa state driveway_lights  # on or off
cargo hub kasa on driveway_lights     # CHANGES: switches it on, then reads it back
cargo hub kasa off driveway_lights    # CHANGES: switches it off, then reads it back
```

## Vacuum: Roborock

`[[roborock]]`, with the 16-character local key that comes once from the
Roborock account. Local protocol on TCP 58867. Read-only for now: the hub can't
start, stop or change it. One vacuum at most. The app shows it on its Vacuum
screen (`GET /api/vacuum`, read from the vacuum every 10 seconds).

```sh
cargo hub roborock state vacuum       # what it's doing, its battery, and any error
```
