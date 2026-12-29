# Development

## Running the hub locally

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

## Checking a change

```sh
mise run check
```

CI runs the same checks for the hub (`mise run check-hub`) and the app
(`mise -C app run check`). The Terraform formatting (`mise run tf:fmt`) and
`config/hub.toml.age` are checked only here. `mise run tf:plan` validates the
Terraform, and needs the Pi and AWS.

The tests run offline, against recorded device traffic in
`hub/tests/fixtures/` and fake devices on localhost.

## Finding your way around

| To understand | Read |
| --- | --- |
| The rules and decisions behind the project | `CLAUDE.md` |
| The app API, every endpoint | the top of `hub/src/api.rs` |
| Pairing and the certificates | `hub/src/pairing.rs` |
| Remote access | `hub/src/relay/mod.rs`, `terraform/remote/` |
| Each device | [devices.md](devices.md), `.claude/skills/add-device/` |
| The garage door camera sensor | `vision-lab/README.md`, `vision-lab/FINDINGS.md` |
| The Pi | [deploy/README.md](../deploy/README.md) |
