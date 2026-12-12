---
name: push-to-phone
description: Build the app as a local debug APK and install it on the user's phone over wireless debugging (adb over Wi-Fi), keeping its pairing with the hub. Use when the user asks to put, push or install the current app on their phone.
---

# Pushing the app to the phone

A debug build from this laptop, installed over the one on the phone with
`adb install -r`. `-r` keeps the app's data: its hub address, and the
Keystore key and certificate from pairing. So the phone stays paired and
doesn't need to scan the QR code again.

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

## 2. Build

From `app/`, with `flutter analyze` and `flutter test` already green:

```powershell
flutter build apk --debug
```

The APK is `app/build/app/outputs/flutter-apk/app-debug.apk`.

## 3. Install

```powershell
adb -s <serial> install -r build\app\outputs\flutter-apk\app-debug.apk
```

- `Success` is what you want. Check with
  `adb -s <serial> shell dumpsys package com.homecommand.app | findstr lastUpdateTime`.
- `INSTALL_FAILED_UPDATE_INCOMPATIBLE` means the app on the phone was signed
  with another machine's debug key. Only uninstalling fixes that, and it wipes
  the pairing. Stop and ask the user before uninstalling. Afterwards they
  pair again (Hub → Scan pairing code, with `deploy/pi/pair.ps1 <name>` on
  the laptop).
- Never `pm clear` or uninstall to get past an error: both unpair the phone.

## 4. Start it (optional)

```powershell
adb -s <serial> shell am start -n com.homecommand.app/.MainActivity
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
- Tagging a hub release doesn't update the app: releases carry only the
  hub. The phone gets new app code only this way.
