---
name: add-device
description: How to add a device driver end to end (hub driver → API → app tile), using the Dahua NVR work as the worked example. Load before starting the Meross garage door or any new device.
---

# Adding a device, end to end

Dahua is the worked example: `hub/src/dahua/`, `hub/tests/dahua_*.rs`,
`hub/src/api.rs`, `app/lib/cameras/`. Copy its shape. Build only the step the
user has asked for, and stop at each **checkpoint** to show them the result.

## Order of work

1. **Find the device on the LAN.** `ipconfig` shows the laptop's
   address and subnet. Ping-sweep the /24 in parallel, then `arp -a`. Match
   the MAC prefix to the vendor (Dahua was `4c-11-bf` and `08-ed-ed`). Probe
   the likely ports with `Test-NetConnection` and send an unauthenticated
   request to see the auth scheme (Dahua gave a Digest challenge whose realm
   was the serial number).
2. **Prove auth works, read-only**, with one request; on failure stop and ask
   (devices lock out after repeated bad logins). Credentials come from an env
   var. The user can set it as a Windows *user* env var, read back with
   `powershell.exe -Command "[Environment]::GetEnvironmentVariable('X','User')"`.
3. **Record real responses before writing parsers.** Use `curl` (with
   `--digest` or whatever the device uses) into
   `hub/tests/fixtures/<driver>/<device>/`. Keep the headers too: HTTP
   version, `Connection: close`, content types and challenge formats all
   matter.
4. **Parsers + tests on those recordings** (`hub/tests/<driver>_parsing.rs`).
   Look at the real data for surprises before trusting your model of it.
   (Dahua's encode table had gaps where channels only said `ErrorId=0`, and a
   parser that stopped at the first gap missed half the cameras.)
5. **A fake device on localhost** (`hub/tests/<driver>_live.rs`, see
   `dahua_live.rs`) that replays the *exact* recorded headers and
   challenges. Test auth, wrong credentials, unreachable, the device going
   quiet, and recovery.
6. **Config + CLI.** Add a `[[<driver>]]` section in `hub/src/config.rs`
   (`deny_unknown_fields`, password via `password_env`) and an example in
   `config/hub.example.toml`. Read-only subcommands come first
   (`cargo hub <driver> info|state …`). Anything that moves something physical
   is a separate subcommand that asks for confirmation unless given `--yes`.
   **Checkpoint.**
7. **Watcher → `EventBus`.** Publish `HubEvent`s (`hub/src/events.rs`; dotted
   `type` names such as `device.online`). Liveness must not depend on the
   device volunteering data (the NVR never sent its heartbeats), so poll a
   cheap request and go offline after N failures, with backoff on reconnect.
   Use one watcher per device, not per sub-thing.
8. **API** in `hub/src/api.rs`, tested in `hub/tests/api_<device>.rs` against fakes
   shaped from real responses. The app talks only to this API.
9. **App.** Add an interface method on `Hub` (`app/lib/hub/hub.dart`), the
   `HttpHub` implementation with a `MockClient` test, a feature folder
   `app/lib/<feature>/`, and a tile on `app/lib/home/home_screen.dart` (the
   Garage door tile is already there, greyed out). Add a fake to
   `test/widget_test.dart`. Follow the UI rules in CLAUDE.md and screenshot
   it on the emulator (into the gitignored `screenshots/`). **Checkpoint.**
10. **On the phone**, see the verify skill. Check the phone is awake and the
    app is in front before any tap.

## Pitfalls we hit (and their fixes)

| Symptom | Cause | Fix |
|---|---|---|
| NVR went "offline" every 15 s | The firmware ignores `heartbeat=` and the stream is silent | A `getCurrentTime` probe every 30 s |
| Half the cameras missing | Channels with only `ErrorId=0` left gaps | Parse every index present |
| Garage video frozen | The camera repeats its RTP timestamp until the next keyframe | `restamp = true` on the camera in hub.toml: go2rtc pulls it through ffmpeg with `-use_wallclock_as_timestamps 1` |
| App crashed opening video | libwebrtc aborts without `ACCESS_NETWORK_STATE` | Add the permission to the manifest |
| go2rtc "rtsp module disabled" | The Android emulator holds port 8554 | Use 18554 |
| `cargo test` "Access is denied" | The running hub locks `hub.exe` | Stop it first |
| Snapshot HTTP 500 | This NVR firmware doesn't serve snapshots | Use stream frames instead |
| Phone can't connect | Windows Firewall | Allow `hub.exe`/`go2rtc.exe` on private networks |

## Personal data in fixtures and docs

Before saving a capture or writing docs, scrub anything that identifies the
user or their home: device uuids and serials, MAC addresses, account/user
ids, cloud bind ids, timezone and DST rules, and real IP addresses. Use
placeholders of the same length (see `hub/tests/fixtures/meross/garage/README.md`)
and `192.168.1.x` for addresses. Real addresses live only in the gitignored
`config/hub.toml`.

## Kasa (done: `hub/src/kasa/`, HS110(AU) hw 2.0 fw 1.5.7)

- Found by Kasa's own UDP discovery: broadcast the encrypted
  `{"system":{"get_sysinfo":{}}}` (no length prefix) to port 9999. One packet
  gave the model, firmware and state. Newer Kasa firmware uses KLAP over
  HTTP with the TP-Link account instead; this one doesn't.
- TCP 9999: a 4-byte big-endian length, then JSON XOR-encrypted with an
  autokey starting at 171. No login. Re-framing a decrypted capture
  reproduced the plug's bytes exactly, so the codec is checked.
- **The plug keeps the connection open after replying**, so read exactly
  the prefix's length, not until EOF. The client closes each connection
  straight away. The plug dropped off Wi-Fi for 1–2 minutes after a capture
  script had held a connection open for 3 s, so don't hold connections open.
- Its Wi-Fi is patchy (outdoors, RSSI −61 to −65): pings sometimes fail and
  it vanishes briefly. The watcher only reports offline after 3 failed
  10 s polls.
- `set_relay_state` replies `{"err_code":0}`, and the relay reads back
  switched on the very next request. Errors are a non-zero `err_code` with
  `err_msg`.
- Kasa-app schedules live on the plug (`active_mode: "schedule"`,
  `next_action`) and run without the app or cloud. The hub leaves them alone;
  the app polls, so it sees them.
- Scrub `mac`, `deviceId`, `hwId`, `oemId`, `latitude_i` and `longitude_i`
  (same length). Scrub before re-encoding, because the identifiers are
  encrypted on the wire.
- Write replies were captured from the hub's debug log
  (`RUST_LOG=info,hub::kasa=debug`) while the user pressed the switch in the
  app.

## Meross (done: `hub/src/meross/`, MSG100 fw 7.1.2)

- `POST http://<ip>/config` with signed JSON:
  `sign = MD5(messageId + key + timestamp)`. The firmware says `encrypt:1`
  but accepts plain signed JSON.
- **A repeated messageId gets no reply at all** (the connection just closes),
  so every request needs a fresh one.
- Replies are HTTP/1.1, `Connection: close`, no Content-Length, CRLF.
- The **SETACK reports where the door was before the pulse** (`execute:1`
  means the relay fired), so ignore it and poll `Appliance.System.All`.
- The sensor only knows closed / not closed: opening reads as open within
  ~1.5 s, closing reads as closed only when the door is fully down (~18 s).
  Travel time is in `Appliance.GarageDoor.Config` (30 s).
- Each command is a relay pulse, and a second pulse stops or reverses the
  door, so never resend automatically: poll until travel + margin, then
  report.
- The key came once from the Meross cloud (sign in, `devList`, log out) and
  lives in hub.toml as `key`.
- Safety rules in CLAUDE.md ("Garage door safety") override everything here.

## Roborock (read-only: `hub/src/roborock/`, `roborock.vacuum.a210`)

Captures are in `hub/tests/fixtures/roborock/vacuum/`, and
`hub/tests/support/fake_roborock.rs` replays them (on its own, for the app:
`hub/examples/fake_roborock.rs`). **Read-only so far**:
only hello, ping and `get_status` have been sent. The client has no way to
send anything else, and the fake's `assert_only_reads` checks it. The user starts and stops
cleans in the Roborock app.

Seen on the real vacuum (2026-12-25, through one whole 51-minute clean):
- **It broadcasts on UDP 58866 every 5 s**: `{"duid","ip"}`, AES-128-ECB with
  a key that is public (`BROADCAST_TOKEN` in python-roborock). The first three
  bytes are the protocol version. `1.0` works over the LAN; python-roborock
  has only the cloud for `B01`.
- TCP 58867, all big-endian: length (u32), then `1.0`, seq, random, timestamp
  (u32 each), type (u16), payload length (u16), payload, CRC32 of everything
  after the length prefix. Messages without a payload have no payload length,
  and the vacuum's have no CRC either.
- Payloads are AES-128-ECB, PKCS#7. The key is MD5(the message's timestamp as
  8 hex digits reordered 5,6,3,7,1,2,0,4 + the local key + a fixed salt).
- Types: hello 0 → 1, ping 2 → 3, request 4. A request is
  `{"dps":{"101":"<JSON of id, method, params>"},"t":…}`.
- **The answer to a request is not type 5.** That is an empty
  acknowledgement; the answer follows as type 4, in `dps` `102`. Match it by
  the `id` inside, since its `seq` is the vacuum's own.
- One connection stayed up for 54 minutes with a ping every 10 s and a
  `get_status` every 5 s. All 635 were answered, usually in 50 ms and at most
  170 ms. **It pushed nothing by itself** over the LAN, so poll.
- `state`: 8 charging (also when full, so use `battery` too), 18 cleaning
  chosen rooms, 6 returning, 22 emptying the bin. `clean_percent` rose to 93,
  then went to 0 when the clean ended, so it never says 100. `clean_time` (s)
  and `clean_area` (mm²) keep the last clean's totals.
- It goes 8 → 22 → 8 after docking: docked for 5 s, then emptying for 20 s.

Only from python-roborock's source, not seen here: the other states (5
cleaning, 10 paused, 12 error, 23 washing the mop, 26 going to wash it), the
error codes, every command that changes something, the `L01` variant
(AES-256-GCM) some models want, and that maps come only through the cloud.

Controls, from Home Assistant's `vacuum.py` (2026-12-28; none ever sent here):
`app_start`, `app_pause`, `app_stop`, `app_charge` (dock) and `find_me`, without
params; `app_segment_clean` with `[{"segments": [16, 17]}]` for rooms. To carry
on after a pause it goes by `in_cleaning`: 2 `resume_zoned_clean`, 3
`resume_segment_clean`, 4 `app_resume_build_map`, else `app_start`. Our
capture of a clean of chosen rooms has 3. Home Assistant's docs say the vacuum
blocks its local API while it has no internet.

Opening the Roborock app on the vacuum's own screen, map included
(`AppChannel.kt`; worked on the phone with app 4.78.12, 2026-12-28, both
closed and already open): the app's launch intent plus what its home-screen
widget sends, `goto_device` = the `duid` (in hub.toml), `goto_device_type` =
`appwidget`, `goto_device_by_appwidget` = true (boolean), and
`FLAG_ACTIVITY_CLEAR_TASK`. Undocumented, so an update may break it. No link
was found to a screen further in.

The local key is 16 characters and came once from the Roborock account
(emailed code, home data, `local_key`). It lasts until the vacuum is set up
again. It's `key` in hub.toml. What a wrong key does is not known: the fake
assumes silence. Scrub the key, `duid`, IP,
timestamps and `clean_area`.
