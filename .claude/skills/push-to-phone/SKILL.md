---
name: push-to-phone
description: Build the app as a local debug APK and install it on the user's phone over wireless debugging (adb over Wi-Fi), keeping its pairing with the hub. Use when the user asks to put, push or install the current app on their phone.
---

# Pushing the app to the phone

A debug build from this laptop. Debug builds are a separate app,
`com.nicksullivan.home_command.dev`, labelled "Home Command (dev)", so it
installs next to the Play copy (`com.nicksullivan.home_command`) and has its
own pairing. `adb install -r` keeps that pairing.

**It pairs with the hub on this laptop (`mise run dev`), never the Pi's**
(docs/deployment-rules.md). The first time, with that running, the user scans the
code from `cargo hub pair <name>`. It works at home only: the relay belongs to
the Pi's hub. With the real `config/hub.toml` it still moves the real door,
which the user is fine with; Claude never presses it.

The phone may still have the app under its old name, `com.homecommand.app`,
paired with the Pi. Never uninstall it unasked.

adb is at `%LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe` (not on PATH).
In Git Bash, `export MSYS_NO_PATHCONV=1` first. The phone's address and
ports are personal: never write them into the repo.

## 1. Connect over Wi-Fi

The phone and the laptop must be on the same Wi-Fi. On the phone:
Settings → System → Developer options → **Wireless debugging** on.

1. `adb devices -l`. If the phone is listed (adb often finds a phone it has
   paired with before over mDNS), go to step 2.
2. Otherwise ask the user for the **IP address & Port** shown at the top of
   the Wireless debugging screen, then `adb connect <ip>:<port>`. The port
   changes every time wireless debugging is switched on.
3. If it refuses because the laptop isn't paired (the first time, or after
   "Forget"), the user taps **Pair device with pairing code**, which shows a
   different `<ip>:<port>` and a 6-digit code. Run
   `adb pair <ip>:<pairing port> <code>`, then `adb connect` as in step 2.
   The code only works while that dialog is open.

If the emulator is also running, give every later command `-s <serial>`,
using the phone's serial from `adb devices` (`<ip>:<port>`, or
`adb-<id>._adb-tls-connect._tcp`).

## 2. Build and install

With `mise run check` already green, from the repo root in Git Bash:

```bash
ANDROID_SERIAL=<serial> mise -C app run push-to-phone
```

It builds `app/build/app/outputs/flutter-apk/app-debug.apk` and installs it with
`adb install -r`.

- `Success` is what you want. Check with
  `adb -s <serial> shell dumpsys package com.nicksullivan.home_command.dev | findstr lastUpdateTime`.
- `INSTALL_FAILED_UPDATE_INCOMPATIBLE` means the app on the phone was signed
  with another machine's debug key. Only uninstalling fixes that, and it wipes
  the pairing. Stop and ask the user before uninstalling. Afterwards they
  pair again (Hub → Scan pairing code, with `cargo hub pair <name>` on
  the laptop).
- Never `pm clear` or uninstall to get past an error: both unpair the phone.

## 3. Start it (optional)

```powershell
adb -s <serial> shell am start -n com.nicksullivan.home_command.dev/com.homecommand.app.MainActivity
```

The user checks the new build themselves. Claude doesn't need to tap
anything. If taps are needed, first check that the phone is awake and Home
Command is in front (`dumpsys window | findstr mCurrentFocus`; taps once went
into Firefox). Never tap the garage door's button: only the user moves the
door.

## Gotchas

- Wireless debugging switches itself off when the phone changes Wi-Fi or
  restarts: switch it on again and reconnect (step 1.2).
- The connection drops when the phone sleeps for a while; `adb connect`
  again.
- This never updates the Play copy. Pushing to main does, through Google
  Play's internal testing track (`.github/workflows/release.yml`).
