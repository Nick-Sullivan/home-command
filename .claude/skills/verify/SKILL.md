---
name: verify
description: How to check the hub against real devices on the LAN from this laptop: setup, commands, what good output looks like, and gotchas.
---

# Verifying the hub against real hardware

The real surface is the laptop on the home LAN. Run everything from the repo
root with the Bash tool.

The repo is in WSL, which the home network can't reach, so run the real hub as a
Windows program: use `mise run hub <command>` for every `cargo hub <command>`
below, and `curl.exe` instead of `curl` for `localhost`. `adb` below means
`Android/Sdk/platform-tools/adb.exe` in Windows' `%LOCALAPPDATA%`; give it
Windows paths (`wslpath -w`).

Real addresses never go in committed files. The devices' addresses are in the
gitignored `config/hub.toml` (`host = ...`); the laptop's comes from
`ipconfig.exe`; ask the user for the phone's. Addresses in this skill and the
tests are placeholders on `192.168.1.x`.

## Starting everything from a fresh session
Nothing keeps running between sessions. From the repo root, in the Bash tool:
1. The passwords are `password`/`key` in `config/hub.toml`. If it uses
   `password_env` instead and the variable isn't set, ask the user (don't
   read `notes.txt` unless they say to).
2. go2rtc, in the background: `cargo hub go2rtc-config --output config/go2rtc.streams.json && tools/go2rtc.exe -c config/go2rtc.yaml -c config/go2rtc.streams.json`.
   The first command writes the camera list from hub.toml (gitignored; it
   holds the passwords). Rerun it after changing cameras in hub.toml.
   (`tools/` holds go2rtc.exe and ffmpeg.exe and is gitignored; if they're
   missing, ask the user to download them, since Claude isn't allowed to
   download and run executables here).
3. The hub, in the background: `cargo hub run`. Check with `curl localhost:8080/api/cameras`.
4. The phone: it's paired for wireless debugging, so
   `adb connect <phone ip>:<port>`. The port changes when wireless
   debugging restarts or the phone reconnects: ask the user for the "IP
   address & Port" on the Wireless debugging screen, or try `adb mdns services`.
   Wireless adb drops while the phone dozes, so ask them to keep it awake.
   If it was never paired with this laptop, pair with the 6-digit code from
   "Pair device with pairing code" (the pairing port shows up in
   `adb mdns services` as `_adb-tls-pairing`).

## Devices
- **NVR**: every camera is a channel on it. Device name `nvr` in
  `config/hub.toml`.
- Door station (VTO): not used yet.
- **Garage door** (Meross MSG100): device name `garage_door` in
  `config/hub.toml`, key there too (`key`). Never open or
  close it (CLAUDE.md, "Garage door safety"); reading state is fine.
- **Phone:** wireless debugging, screen 1080x2424. App package
  `com.nicksullivan.home_command.dev`. Hub address on the phone: the laptop's Wi-Fi
  address, port 8443, set by pairing (see "Pairing" below).
- **Laptop:** on Wi-Fi. It also has Tailscale and WSL adapters, which a phone
  can't reach.

## Known facts about this NVR (firmware 3.203.0000.0, 2017)
- Channels: 1 Front, 2 Gate, 3 Garage, 4 Alfresco, 5 Backyard, 6 Shed,
  7 Laundry, 8 Water Feature; 9-16 empty. Alfresco and Shed are offline
  (Encode returns only `ErrorId=0`). All working streams are already H.264.
- Responses are HTTP/1.0 with `Connection: close`.
- `snapShot.cgi` returns 500 for every channel (lowercase `snapshot.cgi`
  gives 200 with 0 bytes). Get stills from RTSP/go2rtc instead.
- The event stream ignores `heartbeat=` and is silent when nothing happens,
  so liveness uses a `global.cgi?action=getCurrentTime` probe.
- Motion detection was off on every channel (2026-11-29); no motion events
  arrive until it is enabled in the NVR UI.
- The Garage camera (channel 3) stamps only keyframes with a new RTP
  timestamp (every ~4.5 s), so WebRTC shows a frozen picture. go2rtc pulls it
  through ffmpeg with arrival-time timestamps (`#input=rtsp/wallclock`,
  video copied, not re-encoded), so `tools/ffmpeg.exe` is required. go2rtc preloads it (keeps it running) because starting that pipeline cold took 8-9.5 s. Check any
  camera with: `tools/ffmpeg.exe -rtsp_transport tcp -copyts -i <rtsp url>
  -map 0:v -c copy -f framecrc -` and look for repeated pts values.
- go2rtc's local RTSP listener is on 18554: the Android emulator holds 8554.

## Credentials
The passwords are in the gitignored `config/hub.toml` (`password`, `key`).
Never echo them or copy them anywhere else. If hub.toml names an env var
instead (`password_env`), it's a Windows *user* env var the Claude Code shell
may predate, so load it per command:
```bash
export DAHUA_PASS="$(powershell.exe -NoProfile -Command "[Environment]::GetEnvironmentVariable('DAHUA_PASS','User')" | tr -d '\r')"
```
Dahua locks the account after ~5 bad logins, so on an auth error stop and
ask; don't retry.

## Steps and expected results
1. `cargo hub dahua info nvr` prints the type, serial and firmware.
2. `cargo hub dahua channels nvr` lists the channel titles; map them to names
   in `cameras = { ... }` in hub.toml.
3. `cargo hub dahua codecs nvr`: no `<- H.265` markers on enabled streams.
4. Snapshots: not supported by this NVR (see above).

5. `cargo hub dahua events nvr` (run in the background, stop it after ~30 s):
   silence is normal; someone walking past gives `VideoMotion Start/Stop`
   with `index` = channel - 1. Ask the user to do the walking.
6. `cargo hub run`: `device.online` at start; `motion.started`/`stopped` named
   by camera; unplugging the NVR's network gives `device.offline` within
   ~60 s (two failed 30 s probes); unplugging one camera gives
   `camera.offline` (VideoLoss).
7. go2rtc, started as in step 2 above: `curl -s localhost:1984/api/streams`
   lists one stream per camera without `video = false`; the user checks
   playback in the browser.

## Recording fixtures
`cargo hub dahua events nvr --record hub/tests/fixtures/dahua/event_stream.<model>.bin`
while motion happens, then add a test in `hub/tests/dahua_parsing.rs` that
asserts the events it contains.

## The whole stack, for the app
Start in this order, each in the background, from the repo root:
1. go2rtc: `cargo hub go2rtc-config --output config/go2rtc.streams.json && tools/go2rtc.exe -c config/go2rtc.yaml -c config/go2rtc.streams.json`
2. The hub: `cargo hub run`. Phones use HTTPS on `0.0.0.0:8443` (paired
   phones only); plain HTTP is on localhost: `curl localhost:8080/api/cameras`
   lists the cameras with `live` flags.

Windows Firewall asks the first time `hub.exe` (8443) and `go2rtc.exe`
(8555, WebRTC media) listen; the user must allow them on private networks
for a phone to connect. The emulator reaches the laptop as `10.0.2.2`
regardless.

## The app on the emulator
Same recipe as `../command_tower`'s verify skill:
- `flutter emulators --launch Pixel_3a_API_34_extension_level_7_x86_64`,
  wait for `adb shell getprop sys.boot_completed` → 1. Check
  `adb devices` before launching another emulator.
- `mise -C app run build-dev`, then from `app/`
  `adb install -r build/app/outputs/flutter-apk/app-debug.apk` (`-r` keeps the
  saved hub address).
- Package `com.nicksullivan.home_command.dev`; start with
  `adb shell am start -n com.nicksullivan.home_command.dev/com.homecommand.app.MainActivity`.
- Screenshot with
  `adb exec-out screencap -p > screenshots/<name>.png` from the repo root
  (`mkdir -p screenshots`; it's gitignored) and Read it. Link it for the user. Pixel 3a is 1080x2220.
- Hub address on the emulator: `10.0.2.2:8443`. On a phone on the Wi-Fi:
  the laptop's address, port 8443. Both come from pairing.
- Expected: the camera list (Alfresco, Shed greyed out); opening one shows
  video within ~3 s (logcat: ICE `checking => connected`, then
  `c2.goldfish.h264.decoder`). Back closes the stream: go2rtc's
  `/api/streams` shows 0 consumers for it. Killing go2rtc mid-stream shows
  "Lost the video." with Retry, and Retry recovers once go2rtc is back.
- A native abort in `libjingle_peerconnection_so.so` with
  `jvm.cc ... Check failed` means a missing Android permission; WebRTC needs
  `ACCESS_NETWORK_STATE` (already in the manifest).

## Hub discovery (mDNS)
- `cargo hub run` advertises `_homecommand._tcp` on the LAN adapters only;
  `cargo test --test discovery` checks advertise → browse → goodbye on this
  machine (needs a LAN adapter; touches no other device).
- The app uses mDNS only while pairing, as a fallback when the addresses in
  the pairing code don't answer. There's no address to type: if the hub's
  address changes, pair again (Hub screen, ⚙ on Home).
- The emulator's virtual network doesn't pass mDNS through; add
  `addr=10.0.2.2%3A8443` to the pairing link (see Pairing).
- Before tapping on the phone, check `adb shell dumpsys window | grep
  mCurrentFocus` shows `com.nicksullivan.home_command.dev`, and that it isn't asleep
  (`dumpsys power | grep mWakefulness`). Never send taps to another app.

## Pairing
- The hub must be running. `cargo hub pair <name>` prints a QR code and the
  same link as text, then waits until a phone pairs (10 minutes, one use).
- **Phone:** the user scans the QR on the laptop screen (Hub → Scan pairing
  code). Claude can't point the phone's camera.
- **Emulator** (no camera): debug builds pair from the link the app is
  started with. Add the emulator's address for the laptop to the link, and
  quote it for adb's remote shell:
  `adb -s emulator-5554 shell "am start -S -n com.nicksullivan.home_command.dev/com.homecommand.app.MainActivity -d '<link>&addr=10.0.2.2%3A8443'"`.
  To start unpaired, first run
  `adb -s emulator-5554 shell pm clear com.nicksullivan.home_command.dev`.
  Always with that `-s`, and never on the phone: it wipes the app's data.
- `cargo hub phones` lists them, `cargo hub unpair <name>` revokes one: the
  app then shows "This phone isn't paired with the hub." on its next request
  (checked on the emulator 2026-12-12).
- `curl -k https://localhost:8443/api/lights` without a certificate → 401;
  `/api/health` answers anyone.
- On the Pi: `mise run pair <name>` (`-List`, `-Unpair <name>`).
