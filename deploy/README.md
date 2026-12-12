# Running the hub on a Raspberry Pi

## You need

- A Raspberry Pi 3, 4 or 5, its power supply and an SD card.
- `config/hub.toml` with your devices and their passwords (copy
  `config/hub.example.toml`), and under `[deploy]` the GitHub repo
  the Pi installs releases from.

## Set up the Pi

1. Open **Raspberry Pi Imager** and choose **Raspberry Pi OS Lite (64-bit)**.
   When it offers customisation settings, choose **No**. Write the card.
2. Take the card out and plug it back in. A drive called `bootfs` appears
   (say `D:`). From the repo root in Windows Terminal, run:
   ```powershell
   .\deploy\pi\prepare-sd.ps1 D:
   ```
   Pick your Wi-Fi from the list, then give its password and your country.
3. Put the card in the Pi and power it on.
4. Open **http://hub.local/** and watch it set itself up. This takes about
   10 to 15 minutes.

When the page says **All OK**, the app finds the Pi under the name **hub**.
Stop the hub and go2rtc on your laptop, if they're running, so the app finds
only the Pi.

## Change hub.toml

After editing `config/hub.toml`, send it to the Pi:

```powershell
.\deploy\pi\push-config.ps1
```

The Pi checks the hub can read it, restarts the hub with it, and puts the
old one back if the hub doesn't start. A setting the Pi's hub doesn't know
yet (from a newer version) is refused: release that version first.

To change the Wi-Fi, set the card up again from step 1.

## Release a new version

See [Release](../README.md#release) in the main README. The first time you
set up a Pi, push a tag, or the Pi has nothing to install.

## If something's wrong

Open **http://hub.local/**. Anything wrong is listed at the top under
**Needs attention**.

For more detail, log in from the laptop that prepared the card:

```powershell
ssh admin@hub.local
sudo journalctl -u hub -e     # the hub's log
```

If all else fails, set the card up again from step 1.
