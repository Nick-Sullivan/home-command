<!-- golden:start -->
@~/wslprojects/golden-rules/rules/core.md
@~/wslprojects/golden-rules/rules/ui.md
@~/wslprojects/golden-rules/rules/flutter.md
@~/wslprojects/golden-rules/rules/terraform.md
<!-- golden:end -->

# Home Hub Project — Context & Plan

This file started as the handoff summary from an exploratory design session. The plan below is still the roadmap.

## Status (2026-12-04)
Everything runs **on this laptop** on the home Wi-Fi; no Pi yet. Device addresses are in the gitignored `config/hub.toml`. Working and checked against real hardware:
- **Hub** (Rust, `hub/`; commands in README): talks to the **Dahua NVR**. All cameras are channels on it; see the verify skill for its quirks.
- **go2rtc** (`config/go2rtc.yaml`) restreams the 6 working cameras. Garage goes through ffmpeg to fix its broken timestamps.
- **Garage door** (Meross MSG100, `hub/src/meross/`): state polling, open/close with poll-until-there (never resends), `cargo hub meross info|state|open|close`. Open and close were pressed by the user in the app on 2026-12-04 and worked. Quirks are in the add-device skill.
- **Garage presses across a network change** (2026-12-24; `hub/src/moves.rs`, `app/lib/hub/routed_hub.dart`): each press has an ID (`X-Command-Id`) that the hub runs once, in a task of its own, so a phone dropping off doesn't end the move. The app sends the same press again for up to 10 s, by home or the relay, whichever answers, then follows it through `move` in `GET /api/garage-door`. It only sends again if the hub's door reply has `move`; with an older hub it sends once. Checked on an emulator with the fake opener, switching Wi-Fi and mobile data (the relay only in tests); not yet on the phone, the Pi or the real door.
- **Driveway lights** (Kasa HS110 plug, `hub/src/kasa/`): local protocol on TCP 9999, no login. State polling, on/off with read-back, `cargo hub kasa info|state|on|off`. Switched on and off by the user from the app on 2026-12-04. Quirks are in the add-device skill.
- **Pairing + mTLS** (phase 4, 2026-12-12; `hub/src/pairing.rs`, `hub/src/tls.rs`, `app/.../HubTls.kt`): the hub makes its own CA; `hub pair <name>` (on the Pi: `mise run pair <name>`) shows a QR with the CA fingerprint and a one-time code; the app's Android Keystore key gets a client certificate; `hub unpair` revokes. Phones use HTTPS on `:8443` and need a paired certificate; plain HTTP is localhost-only (`:8080`, for the status page and updater). Checked on the emulator against the laptop hub (pair, read lights, unpair → refused); not yet on the phone or the Pi.
- **Hub API** (`hub/src/api.rs`): the camera list, the WebRTC handshake passed through to go2rtc, `GET`/`POST /api/garage-door`, `GET /api/lights` / `POST /api/lights/{name}`, and `GET /api/vacuum`.
- **Android app** (`app/`, package `com.nicksullivan.home_command`; local builds are a separate app, `.dev`): Home → Cameras (list → live video), Lights (a switch per light), and Garage door (the linked garage camera, and any `more_cameras` from hub.toml, above the state and one Open/Close button with a confirm dialog). Verified on the phone and the emulator.
- **Door state from the camera** (2026-12-13; `hub/src/vision/`, `[[vision]]` in hub.toml): open/closed/opening/closing from the garage camera's substream (ffmpeg on go2rtc's restream), with Meross as the fallback and cross-check. `/api/garage-door` adds `source`, `sensor` and `camera_state`; the app shows Opening/Closing, and a line under the state comparing the two ("Camera: closing · Sensor: open"). `open_percent` (2026-12-19) is an estimate of how far open the door is, from its bottom edge or else panel travel, snapped to 0/100 at the ends; the app shows it only partway ("Opening · 45%"). It was checked on the recorded clips; not yet seen live. Chosen and tuned in `vision-lab/` (see its FINDINGS.md). Adding a clip or changing the detector: `vision-lab/README.md`. `cargo vision-eval` fails if the total score is worse than in the committed `vision-lab/baseline.json` (a single clip may get worse; the user's rule, 2026-12-24); `--accept` saves the scores, and `cargo test` fails while the detector differs from the one last accepted. Never edit the baseline or the points to get a change through: ask. Clip names are committed, so they say what a clip shows, never when. Checked live on the laptop with the door at rest. It runs on the Pi and is still wrong at times (2026-12-22: a false opening after dark, stuck on open for an hour; since 2026-12-23 the sensor plus the closed door's look undo that after 8 s, checked on spliced clips only; 2026-12-24: two 3 s false openings when the garage lights went off, fixed the same day by ignoring poor pattern matches, checked on those clips, not yet live).
- **Door recordings** (2026-12-23; `hub/src/vision/record.rs`): with `record_minutes` in `[[vision]]`, the hub saves a clip of every real or false move, from a minute before it, with what the live detector said (`camera.csv`). `vision-lab/pull.ps1` moves them to `vision-lab/data/`. Runs on the Pi: its first 4 clips (2026-12-23) were real moves the live detector got right. The next 4 (2026-12-24) held its first two false openings.
- **Roborock vacuum** (2026-12-25; `hub/src/roborock/`): read-only: `cargo hub roborock state vacuum`, `GET /api/vacuum`, and the app's Vacuum screen (state and battery; progress, area and time while cleaning; a button that opens the Roborock app on the vacuum's map, checked on the phone 2026-12-28; it needs `duid` in hub.toml, and without it the app just opens). Local protocol on TCP 58867 with a key from the account. Read on the real vacuum by the CLI and the API; the app was checked on the emulator with the fake, not yet on the phone or the Pi. The client's only request is `get_status`, and the fake (`hub/tests/support/fake_roborock.rs`) replays captures from one whole clean; `cargo run -p hub --example fake_roborock -- cleaning` runs it for the app. No controls: ask first. Quirks are in the add-device skill.
- **Hub discovery**: the hub advertises `_homecommand._tcp` over mDNS and the app's Hub screen lists hubs it finds. Verified on this laptop and on the phone (2026-12-04).

**Pi deploy** (`deploy/README.md`, rewritten 2026-12-10): headless and replaceable. Stock Pi OS Lite plus `deploy/pi/prepare-sd.ps1` (PowerShell), which writes the Wi-Fi and `hub.toml` onto the card for cloud-init. The Pi installs new GitHub releases itself (`deploy/pi/update.sh` on a 1-minute timer, rolling back if `/api/health` fails). **Every push to main is a production deploy:** if anything the Pi runs has changed since the last release (`deploy/changed-since-release.sh`), CI releases it with an automatic version, `v<UTC date>.<run number>` (`.github/workflows/release.yml`). If the app has changed since its last upload (tagged `app-v…`), CI then uploads it to Google Play's internal testing track, after the hub's release; promoting it to production is done in Play. Roll back by reverting on main. `update.sh` is tested by `mise run test-updater`. Releases carry `config/hub.toml.age` (2026-12-24; `deploy/config_file.py`). A Pi with the key (`/etc/homecommand/age.key`, put there by `push-key.ps1` or `prepare-sd.ps1`) decrypts it, checks it with the new hub, and rolls it back with the code; tested with a fake hub only, not yet on the Pi. A Pi without the key keeps its own `hub.toml`, sent with `deploy/pi/push-config.ps1`. The Pi is `hub.local`. **Status page** at `http://hub.local/` (`deploy/pi/status/server.py`, Python stdlib, port 80): installed from the card and started first on first boot, so it shows setup progress long before the hub exists, then the hub's `/api/status` and the Pi's health. Checked on a Pi 3 (2026-12-12): the card, Wi-Fi, SSH and the status page work (page up about 2 minutes after power-on). The Pi has no clock battery, so ages on the page come from the time since boot. The hub runs on the Pi (the user, 2026-12-12).

**Remote access** (phases 5–6, 2026-12-13; `hub/src/relay/`, `terraform/remote/`, `app/.../HubRelay.kt`, `app/lib/hub/routed_hub.dart`):
- **How it works:** AWS IoT Core is a blind byte pipe carrying the phone's existing mTLS connection end to end. The phone logs in with its paired certificate, which JITP registers on the hub's CA. The app uses the home address if it answers within 1.5 s, and the relay otherwise. Garage commands carry `X-Sent-At`, and the hub refuses any more than 15 s old. Video only sets up through the relay, then goes peer to peer using STUN (go2rtc on random UDP ports).
- **Checked on the phone over PIA (v0.3.2):** lights and live camera video both worked.
- **How video connects:** the app logs it as `stream <camera>: connected <local> -> <remote> (<protocol>)` (`app/lib/video/ice_log.dart`). A failed start logs the candidate types each side offered. Over PIA and over mobile data (2026-12-13), every camera connected `srflx -> srflx (udp)`, with no TURN needed. Decide on TURN only if a network fails.

**Not yet:** alerts, motion detection (deliberately not built).

## Next
Phase 1 is done apart from its monitoring (alert after N failed polls). Later, not now: biometric confirmation before opening. Ask the user which phase to take next.

## Garage door safety
- **Claude never opens or closes the real door**, by any route: CLI, curl, the API or app taps. The user tests movement themselves by pressing the button in the app on their phone. Whenever Claude runs open/close (tests, emulator screenshots), the hub points at the fake Meross on localhost. Reading the door's state is always fine.
- Tests never touch the device; they use recorded traffic and a fake on localhost.
- The CLI's open/close asks for confirmation unless given `--yes`.
- **One press, at most one command to the opener:** a second pulse stops or reverses a moving door. Only copies of the same press (same `X-Command-Id` and `X-Sent-At`) may be sent again, and only to a hub that reports `move`.

## Working rules
- **Golden rule exceptions:** G12: `terraform/remote/apply.ps1` uses the Terraform and AWS CLI installed on Windows, because mise in WSL can't provide them. `main.tf` accepts only the Terraform version pinned in `mise.toml`. G10: `deploy/pi/status/server.py` stays one file, because the Pi's updater copies only that file.
- **Build only what was asked.** Suggest extras and wait for a yes. (A motion detector built unasked on 2026-11-29 was undone.)
- **Fakes come from real captures.** Fixtures and fake devices copy recorded traffic byte for byte (headers, HTTP version, quirks). When reporting on tests, say which behaviour was checked on real hardware and which is assumed.
- The hub is a Rust workspace at the repo root; the toolchain is pinned in `rust-toolchain.toml`. Keep `mise run check-hub` clean.
- **Deployment follows `docs/deployment-rules.md`** (shared by the user's repos, so don't edit it here). Tasks are in `mise.toml` and `app/mise.toml`, and CI runs the same ones: `mise run check` before a push, `mise run dev` for the hub and go2rtc on the laptop. Exceptions: Terraform is applied from the laptop (it needs the hub's certificates), and there's no staging. API changes only add.
- **The fake AWS IoT Core** (`hub/tests/support/fake_iot.rs`) uses Terraform's own policy templates (`terraform/remote/policies/`) and is held to what real IoT Core did: `hub remote observe` on the Pi writes `hub/tests/fixtures/iot/observed.json`, and `the_fake_answers_as_iot_core_did` needs the same answers. When IoT Core surprises us, add a step to `hub/src/relay/observe.rs`, capture again, then change the fake.
- Every driver's parsing is tested against fixtures in `hub/tests/fixtures/<driver>/`. Real captures sit next to any `*.sample.*` files written from vendor docs. Network behaviour (auth, reconnects, silence) is tested against a fake device on localhost (`hub/tests/dahua_live.rs`).
- Tests never touch real devices or the network, except `hub/tests/discovery.rs`, which uses the laptop's own LAN adapter.
- **`config/hub.toml` (gitignored) is the one per-home file:** devices, logins and passwords. go2rtc's camera list is generated from it (`cargo hub go2rtc-config`); `config/go2rtc.yaml` holds only settings that are the same for every home. After editing it, run `mise run config-encrypt` (`check` fails otherwise) and commit `config/hub.toml.age`. Its key is in `~/.config/homecommand/age.key`: never print, copy or commit it. Secrets never go in committed files unencrypted. `notes.txt` is gitignored scratch.
- **Setup is one documented command with no ad-hoc steps first.** If a script needs something (an SSH key, a folder, a package), it makes it and says so. The user's commands run in WSL, as mise tasks.
- **No personal details in the repo** (outside the gitignored `config/hub.toml` and `notes.txt`): no real IP addresses, MACs, serials, device uuids, account ids, names or locations. Docs and tests use placeholders on `192.168.1.x`; captures are scrubbed before saving (see the add-device skill).
- Drivers publish `HubEvent`s on the `EventBus` (`hub/src/events.rs`) and don't call each other.
- **WSL and Windows:** the repo is in WSL. Code is built and tested there with plain `cargo` and mise. Anything on the home network runs as a Windows program through `deploy/windows.sh`, because the phone can't reach WSL and `hub.local` isn't found from it: `mise run dev`, `mise run hub <command>` (instead of `cargo hub <command>`), and the `.ps1` scripts, each with its own task (`mise run pair`, `update-pi`, `tf:apply`, `pull-clips`…). Use `curl.exe` for the laptop hub's `localhost`. The Windows build is in `%LOCALAPPDATA%\home-command-target`; a running hub locks its `hub.exe`, so stop it before rebuilding. Put temporary files in the session scratchpad, and never `rm` a path built from a shell variable. Edit captures with `perl -pi` in binary mode or the Edit tool, to keep their CRLFs.
- **Phone over adb:** before sending any tap, check the phone is awake and Home Command is in front (`dumpsys window | grep mCurrentFocus`). Taps were once sent into Firefox by mistake.
- **The dev app on the phone** (`mise -C app run push-to-phone`, through the `push-to-phone` skill):
  - It pairs with the hub on this laptop (`mise run dev`), never the Pi's. The first time, the user scans the code from `mise run hub pair <name>` (Hub → Scan pairing code). It works at home only, because the relay belongs to the Pi's hub.
  - With the real `config/hub.toml` it still moves the real door, which the user is fine with. Claude never taps the door's button.
  - The phone may still have the app under its old name, `com.homecommand.app`, paired with the Pi. Never uninstall it unasked.
- For running everything against real hardware, the phone and the emulator, see `.claude/skills/verify/SKILL.md`.

## The app (`app/`)
Follows `../command_tower`: Flutter 3.32.8; feature folders under `lib/`; `ChangeNotifier`s plus `ListenableBuilder` with constructor injection (no state library); settings in `SharedPreferences` behind `AppSettings`; anything platform-bound behind an interface (`Hub`, `StreamPlayer`) so `test/widget_test.dart` drives `MyApp` with fakes; Gradle pins compile/target SDK 36, minSdk 24.
- **The app talks only to the hub API** (`hub/src/api.rs`), never to devices or go2rtc's API. Video is WebRTC straight from go2rtc; the hub only relays the offer/answer.
- Keep `mise -C app run check` clean: formatting, the analyzer, the Dart tests and the Kotlin ones (the relay against the fake IoT Core; they run `cargo`). Use the Edit tool for Dart (shell patching mangles `$` interpolation).

### UI design
Design a control before writing it. Words, placement and appearance are the feature, not polish.
- **Name it with the app's existing words.** Grep the UI strings before introducing a term.
- **Name the setting after what's being chosen,** never after one of its values.
- **Pick the control by meaning.** A switch turns one thing on or off; named alternatives are a `SegmentedButton`; several of one kind are chips.
- **Place it deliberately**, next to related ones, in an order that reads naturally.
- **Look at it before calling it done.** Screenshot it on the emulator and show the user.
- **Copy: show, don't tell.** No subtitles or helper lines restating what the UI makes evident; add text only when the user can't otherwise know something. When asked to trim copy, delete it. Status text is a word or two ("Reconnecting…", "Not sent"), never a sentence.

## Goal

Build my own Google Home–style system: an Android app (I'm an experienced Android dev) that controls my devices **without the vendor apps or clouds**, talking to them directly with their local protocols. Later it should be shareable: other people pair *their own* hub with the app (no keys baked into the app).

## My devices

- **Meross garage door opener** (MSG100, firmware 7.1.2)
- **Dahua NVR** (firmware 3.203.0000.0, 2017) with 8 cameras as channels: Front, Gate, Garage (3, points at the garage door), Alfresco and Shed (both offline), Backyard, Laundry, Water Feature
- **Dahua door station** (VTO), not used yet
- **Kasa HS110(AU) smart plug** (hw 2.0, firmware 1.5.7) switching the driveway lights
- **Roborock vacuum** (`roborock.vacuum.a210`)

## Decisions so far

- **Hub written in Rust** (tokio, reqwest; axum and rumqttc later). It builds to one small binary and cross-compiles to the Pi (aarch64). The app shares no code with it; the hub's JSON API is the contract between them.
- **Hub-based architecture.** A Raspberry Pi hub at home runs the device drivers. The app talks only to the hub's own API and never directly to devices. A phone can't hold background connections reliably, so the hub owns events, automations and alerts.
- **No Tailscale or VPN for remote access.** I already run PIA VPN on my phone, and Android allows only one VPN at a time. Remote access must work alongside PIA.
- **Avoid paying for always-on servers.** No EC2 or Lightsail sitting idle; pay-per-use only.
- **Remote path: AWS IoT Core** (I already have an AWS account) as a pay-per-message MQTT relay. The hub holds a persistent outbound connection, so **no router configuration or port forwarding is needed** and it works behind CGNAT.
  - The alternative I considered was a free port forward plus dynamic DNS (Route 53) plus Let's Encrypt (DNS challenge) plus a Caddy reverse proxy with mTLS. It only works with a public IPv4 address and isn't viable for other users. It's still an option for just my own home.
- **Video does not go through IoT Core.** IoT Core carries only WebRTC signaling (SDP offer/answer and ICE candidates). Media goes peer to peer over UDP (DTLS-SRTP), using free STUN servers for NAT traversal. TURN is the fallback if direct connections fail; decide based on real failure data.
- **Standards first, vendor drivers as fallback:** Matter (1.5 added cameras and closures such as garage doors), HomeKit Accessory Protocol (aiohomekit; many Meross openers are HomeKit), and ONVIF (most Dahua cameras), with Zigbee, Z-Wave and Thread possible later through USB dongles.

## Protocol notes

### Meross (local)
- `POST http://<ip>/config` with signed JSON. sign = MD5(messageId + key + timestamp). Garage namespace is `Appliance.GarageDoor.State`.
- The **device key** comes from the Meross cloud account once, or set your own key by re-pairing the device.
- The device can be re-pointed at a self-hosted MQTT broker.
- References: `krahabb/meross_lan` (HA integration; supports HTTP LAN, local MQTT and cloud MQTT; has debug protocol tracing), `albertogeniola/MerossIot` (`GarageOpenerMixin`).
- Reports say the close command can be unreliable, so poll state and retry rather than fire-and-forget.
- How the Meross app reaches the device remotely: the device keeps an outbound TLS MQTT connection to the Meross cloud, on topics like `/appliance/<uuid>/subscribe` and `/publish`.

### Dahua
- HTTP CGI API under `/cgi-bin/...` with **digest auth** (snapshots, PTZ, config).
- RTSP: `rtsp://user:pass@ip:554/cam/realmonitor?channel=1&subtype=0`. subtype=1 is the low-res substream.
- Events: `eventManager.cgi?action=attach` is a long-lived HTTP stream that pushes motion and alarm events.
- ONVIF is also supported.
- **Set the streams to H.264.** Dahua often defaults to H.265, which many Android WebRTC players can't decode, and transcoding on a Pi is expensive.
- The vendor app's remote access is Dahua P2P (Easy4ip/DMSS): hole punching with relay fallback.
- Don't expose the cameras to the internet; consider blocking their WAN access at the router.

## Architecture

```
[Meross] <-HTTP/LAN->  ┐
[Dahua]  <-CGI/RTSP->  ├─ [Pi hub: drivers + event bus + API + go2rtc]
                       │        │ persistent outbound MQTT (mTLS X.509)
                       │        v
                       │   [AWS IoT Core] <-MQTT/TLS (paired cert, JITP)-> [Android app]
                       │
                       └── WebRTC media: hub <-> phone directly (STUN; TURN fallback)
```

- **Hub service:** device drivers, an internal **event bus** (drivers publish events like `door.closing` and `motion.detected`; features subscribe), a local REST/WebSocket API, a `/health` endpoint, and **go2rtc** to restream RTSP as WebRTC with no re-encoding.
- **Push, not polling:** the hub subscribes to `hubs/<id>/cmd` over a persistent MQTT connection. IoT Core pushes commands instantly. Keep-alive pings every 30–60 s, auto-reconnect with backoff.
- **Commands carry timestamps** and the hub rejects stale ones, so a garage "open" queued while offline never runs late.
- **IoT Core features used:** Things (one per hub), per-hub X.509 certs, policies scoped with `${iot:Connection.Thing.ThingName}`, Device Shadow (last-known and desired state), Rules engine (e.g. event → Lambda → FCM), fleet provisioning (claim cert → unique cert), lifecycle connect/disconnect events.
- IoT Core terminates TLS, so payloads must be encrypted end to end. **As built (2026-12-13):** the relay tunnels the phone's own mTLS connection to the hub. That gives end-to-end encryption without libsodium or Noise. JITP registers phones by their paired certificates, so the app has no Cognito, no AWS SDK and no AWS keys. The relay doesn't use Device Shadow or fleet provisioning.
- **Pairing:** on first boot the hub generates its own CA and ID and shows a QR code (hub ID, CA fingerprint, one-time code). The app discovers the hub via mDNS (`_homecommand._tcp`; discovery is already built, see `hub/src/discovery.rs`), generates a key pair in the Android Keystore, and sends a CSR with the code. The hub signs a client cert and the app pins the hub CA. Per-phone revocation.
- **At home:** the app talks to the hub on the LAN directly. WebRTC finds LAN candidates automatically.
- **App UX:** biometric confirmation before opening the garage. **Linked devices** in the hub config (`garage_door → camera: garage_cam, region: {...}`), so tapping close also starts that camera's stream (start WebRTC setup at the same time as sending the command).
- **Alerts:** FCM sent from the hub (works when the app is closed); ntfy as the interim channel.
- An API Gateway WebSocket + Lambda + DynamoDB relay was considered. It works, but has 10-minute idle and 2-hour max connection limits and needs more code. IoT Core is preferred.

## Vision-based door state (first version built 2026-12-13; the original idea below)
A "virtual sensor" driver on the hub: grab snapshots or substream frames every few seconds, crop a fixed region of interest, classify open/closed/partial (start with reference-image comparison, then a small TFLite/MobileNet model trained on my own camera), debounce, and publish `garage/vision_state`. Auto-label training data using the Meross sensor state. Use it for mismatch alerts and to confirm a close after the command. Keep it local, not cloud vision.

## Implementation plan

**Progress (2026-12-04):**
- Phase 2 is done on the laptop: the NVR, go2rtc and liveness, but no alerting yet.
- Phase 3 is done for cameras: the API, the app and hub discovery.
- Phase 1 (Meross) is done on the laptop: state, open/close, the API and the app, but no alerting yet.
- Phase 0's Pi/systemd/monitoring is deliberately deferred.

Each phase must be testable by me and have automated down-detection. **Rule: alerts come from outside the thing being watched.** Every driver has automated tests against **recorded real device traffic**.

0. **Foundations:** Pi, repo, hub as a systemd service, structured logs, DHCP reservations, cameras set to H.264. *Monitoring:* hub pings healthchecks.io every minute (dead-man's switch), alerts via ntfy. *Verify:* unplug the Pi and the alert fires.
1. **Meross driver (LAN):** CLI to read state and open/close. *Verify:* moving the door by hand changes the state; open and close work. *Monitoring:* device unreachable N times → alert. Record traffic as test fixtures (meross_lan tracing helps).
2. **Dahua driver (LAN):** snapshots, event stream, go2rtc. *Verify:* snapshot saved, walking past logs an event, stream plays in the go2rtc UI. *Monitoring:* event stream down or stale snapshots → alert.
3. **Hub API + Android app on Wi-Fi:** REST/WebSocket, `/health`, door state and controls, live view. *Verify:* everything works from the phone on Wi-Fi.
4. **Pairing + mTLS:** hub CA, QR pairing, Keystore cert, revocation. *Verify:* curl without a cert is rejected; a revoked phone is rejected.
5. **IoT Core remote control:** provisioning, topics, shadow, expiring commands. *Verify:* open the garage on mobile data; a stale command is rejected. *Monitoring:* IoT disconnect event → rule → alert; a scheduled Lambda sends an echo round-trip every 5 minutes.
6. **Remote video:** WebRTC signaling over IoT Core with STUN. *Verify:* stream works on several networks. *Monitoring:* log connection type (host/srflx/relay) and failures; alert on repeated failures; use the data to decide on TURN.
7. **FCM push + linked devices** (close → stream). *Verify:* motion notification arrives with the app closed. FCM replaces ntfy.
8. **Later:** vision door state, Matter/HAP/ONVIF drivers, multi-user, optional relay for other users.

## Still to find out
- Whether the connection is behind CGNAT (compare the router's WAN IP with whatismyip). This only matters for the port-forward alternative.

Dahua is done: models, RTSP URLs and codecs are checked (all H.264).
