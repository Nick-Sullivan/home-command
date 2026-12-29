# Releasing

## A new hub version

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

## A new app version

A push to main that changes the app also uploads it to Google Play's internal
testing track, after the hub's release. Promote it to production in Play.

The rules behind this are in [deployment-rules.md](deployment-rules.md).
