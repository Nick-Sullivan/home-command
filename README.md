# home_command

I use google home for some home automation, but it's just not very reliable. I often need to open up the dedicated apps to perform what I want.

I've also found that AI is quite good at discovering interfaces to interact with hardware.
So I figured, why not create a hub that interacts with the hardware directly? This bypasses the dedicated servers for each brand's device.

It also unlocks extra benefits, such as showing the garage camera on the same page as the 'open/close garage door' button, and using the garage camera as an extra sensor to detect whether the garage door is open or closed.

## High level architecture

I run an android app, that communicates to a AWS IoT Core, which forwards messages to a hub running on a Raspberry Pi on my home network.
The hub directly interacts with hardware devices.

To keep things secure, the hub pairs with the app. Being on the network is not enough to be able to control my hardware.

```
                at home: straight to the hub (HTTPS)
  [Android app] ───────────────────────────────────┐
        │                                          v
        │ away: through AWS IoT Core      [Raspberry Pi]
        └──> [AWS IoT Core] ─────────────> hub ──> cameras (Dahua NVR)
                                           │  ──> garage door (Meross)
                                           │  ──> lights (Kasa plug)
                                           go2rtc: camera video, sent to the app directly
```

The pieces:

- **The hub** (`hub/`, Rust) runs on the Pi. It talks to each device in the
  device's own local protocol, so no vendor app or cloud is involved, and
  serves the app an API.
- **go2rtc** turns the cameras' streams into video the app can play. The hub
  only sets each stream up.
- **The app** (`app/`, Flutter, Android) shows the cameras, the garage door and
  the lights. It only ever talks to the hub.
- **Pairing**: the hub has its own certificate authority. A phone pairs once
  by scanning a QR code and gets a certificate. The hub refuses anyone
  without one, even on the home Wi-Fi.
- **The relay** (AWS IoT Core, set up with Terraform in `terraform/`) carries
  the app's encrypted connection to the hub when you're away from home. It
  can't read it.
- **Releases**: pushing to main makes GitHub check, build and release the hub.
  The Pi installs it by itself and goes back if it doesn't start. A changed app
  goes to Google Play's internal testing track.
- **`config/hub.toml`** describes the home: its devices, their addresses and
  passwords. Git has only an encrypted copy, `config/hub.toml.age`.

## Deployment

### Deploying the relay

```sh
mise run relay -Plan    # see what it would create
mise run relay          # create it and point the hub at it
```

Both ends keep an outbound connection to IoT Core. The hub logs in with its own relay certificate registered by Terraform. The phone logs in with a certificate from pairing.

Video doesn't go through the relay, it's setup through the relay and sent via go2rtc.

### Pair or remove a phone

```sh
mise run pair nick-pixel         # shows a QR code: in the app, Hub > Scan pairing code
mise run pair -List              # the paired phones
mise run pair -Unpair nick-pixel # a lost phone: refused from its next request
```

More: [deploy/README.md](deploy/README.md#pair-a-phone).

### Change a device or a setting

Edit `config/hub.toml` (every option is explained in
`config/hub.example.toml`), then encrypt it:

```sh
mise run config-encrypt
```

Commit `config/hub.toml.age` and push to main. The Pi gets it with the next
release, and goes back to the old one if the hub won't start with it. Setting
up the key: [deploy/README.md](deploy/README.md#change-hubtoml). What each device needs, and commands for checking one on its own:
[docs/devices.md](docs/devices.md).

### Deploy a new hub version

Push to main. If anything the Pi runs has changed since the last release,
GitHub checks, builds and releases it, with an automatic version like
`v2026.12.24.31` (the date and the run number). The Pi installs it within a
minute and [http://hub.local/](http://hub.local/) shows the new version. A
release that doesn't start is rolled back and never tried again. To install it
straight away: `mise run update-pi`.

- To roll back, revert the commit on main: that makes a new release.
- Changes to only the docs, the app or tests don't touch the Pi
  (`deploy/changed-since-release.sh` decides).
- hub.toml goes with the code, so a new setting and the code that reads it
  can be one push. After a revert, `mise run config-decrypt` puts the old
  hub.toml back on the laptop too.

### Set up a new hub

Write Raspberry Pi OS Lite to a card, run `mise run prepare-sd D:`,
put the card in, and watch [http://hub.local/](http://hub.local/) set it up
(10 to 15 minutes). Then pair your phones again. Step by step:
[deploy/README.md](deploy/README.md).

### Something isn't working

1. Open [http://hub.local/](http://hub.local/). Anything wrong is listed at
   the top under **Needs attention**, such as a device that's offline or a
   camera without video.
2. The hub's log: `ssh admin@hub.local`, then `sudo journalctl -u hub -e`.
3. One device on its own: the commands in [docs/devices.md](docs/devices.md).

### Running the hub locally

Run the hub on this laptop against the real devices (stop the Pi's hub
first, so the app finds only one):

```sh
mise run dev
```

That's go2rtc and the hub together; Ctrl+C stops both. [mise](https://mise.jdx.dev)
installs the tools the tasks need, at the versions CI uses.

The code lives in WSL, but anything that uses the home network runs as a
Windows program, because WSL can't be reached from it (`deploy/windows.sh`). So
use `mise run hub <command>` where the docs say `cargo hub <command>`. The first
run builds the hub with Windows' Rust, which takes a few minutes.

The hub keeps its CA and paired phones in `state/`, so pair with
`mise run hub pair <name>` here.

Before committing:

```sh
mise run check
terraform.exe fmt -check terraform/remote   # `mise run relay -Plan` validates it
```

`mise run check` is what CI runs, for the hub (`mise run check-hub`) and the app
(`mise -C app run check`).

The tests run offline, against recorded device traffic in
`hub/tests/fixtures/` and fake devices on localhost.

To go deeper:

| To understand | Read |
| --- | --- |
| The rules and decisions behind the project | `CLAUDE.md` |
| The app API, every endpoint | the top of `hub/src/api.rs` |
| Pairing and the certificates | `hub/src/pairing.rs` |
| Remote access | `hub/src/relay/mod.rs`, `terraform/remote/` |
| Each device | [docs/devices.md](docs/devices.md), `.claude/skills/add-device/` |
| The garage door camera sensor | `vision-lab/README.md`, `vision-lab/FINDINGS.md` |
| The Pi | [deploy/README.md](deploy/README.md) |
