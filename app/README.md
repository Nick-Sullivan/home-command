# Home Command (Android)

Shows the hub's cameras, lights, garage door and vacuum. It talks only to the
hub API (`../hub/src/api.rs`); video is WebRTC from go2rtc.

From the repo root:

```sh
mise -C app run check           # formatting, the analyzer and the tests
mise -C app run push-to-phone   # build the .dev app and install it
mise -C app run icons           # draw the launcher and Play Store icons again
```

The app connects to the hub over HTTPS on port 8443, once paired. With the hub
running on this laptop (`mise run dev`), `mise run hub pair <name>` shows a QR
code: in the app, **Hub** > **Scan pairing code**. More:
[docs/development.md](../docs/development.md).
