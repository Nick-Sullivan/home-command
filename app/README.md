# Home Command (Android)

Lists the hub's cameras and plays them live, on the home Wi-Fi. Talks only
to the hub API (`../hub/src/api.rs`); video is WebRTC from go2rtc.

```sh
flutter pub get
flutter test
flutter run            # needs the hub and go2rtc running; see ../README.md
```

Hub address: `10.0.2.2:8080` from the emulator, the laptop's LAN IP and port
8080 from a phone.
