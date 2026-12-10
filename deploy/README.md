# Running the hub on a Raspberry Pi

The hub and go2rtc run as two systemd services on a dedicated Pi (a Pi 4 or
5 with 2 GB+; the Rust build needs the memory). The hub is built on the Pi
itself, so the laptop needs nothing beyond Git Bash and `ssh`.

## Set up the Pi

Use Raspberry Pi Imager to write **Raspberry Pi OS Lite (64-bit)** to an SD
card. In its customisation settings:
- Set the hostname to `homehub`, so the Pi is `homehub.local` on the network.
- Pick a username. The services run as that user from `~/home_command`.
- Connect to the Wi-Fi (or use Ethernet) and enable SSH.

Boot it and wait for `ping homehub.local` to answer (the first boot takes a
few minutes). Give it a DHCP reservation on the router.

## On the laptop

From the repo root:

1. Have a working `config/hub.toml` (the laptop's one works as is).
2. Copy `deploy/hub.env.example` to `deploy/hub.env` and fill it in: the
   camera login and NVR address for go2rtc, and any `password_env`/`key_env`
   that hub.toml names. Both files are gitignored.
3. Stop the hub and go2rtc on the laptop, so the app finds only the Pi.
4. Copy everything over:
   ```sh
   deploy/push.sh <user>@homehub.local
   ```

## On the Pi

```sh
ssh <user>@homehub.local bash home_command/deploy/bootstrap.sh
```

It installs ffmpeg and Rust, downloads go2rtc, builds the hub (the first
build takes a while), and starts both services. It ends by checking
`/api/health`. Rerunning it is safe.

## Updating

Run `deploy/push.sh` and `bootstrap.sh` again. Rebuilds are incremental.

## Checking it

- `curl http://homehub.local:8080/api/health` answers `{"ok":true}`.
- The app's Hub screen lists `homehub`.
- After `sudo reboot`, both services come back by themselves.

Logs:
```sh
sudo journalctl -u hub -u go2rtc -e
systemctl status hub go2rtc
```
