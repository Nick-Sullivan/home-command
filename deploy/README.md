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
   (say `D:`). From the repo root in WSL, run:
   ```sh
   mise run prepare-sd D:
   ```
   Pick your Wi-Fi from the list, then give its password and your country.
3. Put the card in the Pi and power it on.
4. Open **http://hub.local/** and watch it set itself up. This takes about
   10 to 15 minutes.

When the page says **All OK**, pair your phone (below). Stop the hub and
go2rtc on your laptop, if they're running, so the app finds only the Pi.

## Pair a phone

The hub answers only phones it has paired with. From the repo root:

```sh
mise run pair nick-pixel
```

It shows a QR code. In Home Command, open **Hub** and tap **Scan pairing
code**. The code works once, within 10 minutes; the script says when the
phone has paired. Pairing the same name again replaces that phone. If the Pi's address
changes, pair again the same way.

```sh
mise run pair -List              # the paired phones
mise run pair -Unpair nick-pixel # e.g. a lost phone: refused from now on
```

Only the computer that prepared the card can pair phones (it uses the SSH
key). The hub's CA and the paired phones live on the Pi in
`/var/lib/homecommand`; setting the card up again makes a new CA, so every
phone pairs again.

## Change hub.toml

`config/hub.toml` holds passwords, so git has only an encrypted copy,
`config/hub.toml.age`. After editing `config/hub.toml`:

```sh
mise run config-encrypt
```

Commit `config/hub.toml.age` and push to main. The Pi gets it with the
release, checks that the new hub can read it, and puts the old one back if the
hub doesn't start.

### The key

One key opens the file. The first `config-encrypt` makes it, in
`%USERPROFILE%\.config\homecommand\age.key`. **Save a copy in your password
manager:** without it, a new laptop can't read the file.

- **A Pi that's already running** needs the key once: `mise run push-key`.
  `prepare-sd.ps1` puts it on new cards.
- **A new laptop:** put the key back in that folder, then
  `mise run config-decrypt`.
- **If the key leaks,** change every password in hub.toml. Git keeps the old
  versions, so a new key alone isn't enough.

### Without a key

If your releases don't carry your hub.toml (say they come from someone else's
repo), send it to the Pi directly. The Pi makes the same checks:

```sh
mise run push-config
```

To change the Wi-Fi, set the card up again from step 1.

## Release a new version

Push to main: see [the main README](../README.md#deploy-a-new-hub-version). A new
Pi installs the latest release.

The Pi checks for a new release every minute. To install it now, once
the release has been published (the repo's Actions tab shows the build):

```sh
mise run update-pi
```

It runs the same updater, so a release that doesn't start is still rolled
back.

## If something's wrong

Open **http://hub.local/**. Anything wrong is listed at the top under
**Needs attention**.

For more detail, log in from the laptop that prepared the card:

```sh
ssh admin@hub.local
sudo journalctl -u hub -e     # the hub's log
```

If all else fails, set the card up again from step 1.
