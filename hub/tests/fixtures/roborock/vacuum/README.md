Captures from a Roborock vacuum (`roborock.vacuum.a210`) at 192.168.1.150,
over its local protocol: TCP 58867, and its own broadcast on UDP 58866.

Taken 2026-12-25 with a Python script that can send only hello, ping and
`get_status` (read-only), during a clean the user started in the Roborock
app. The wire format is in `hub/src/roborock/client.rs`, and
`hub/tests/support/fake_roborock.rs` replays these files.

`*.request.bin` / `*.response.bin` are whole messages as framed on the wire,
length prefix included. `status_*.response.json` is the reply's inner JSON
decrypted, for reading.

- `hello`, `ping`: no payload. The vacuum's replies have no CRC: the hello
  reply ends in four zero bytes, the ping reply right after its type.
- `status_docked`: on the dock at 100% (`state` 8).
- `status_cleaning`: cleaning chosen rooms (`state` 18, `in_cleaning` 3).
- `status_returning`: driving back (`state` 6, `in_returning` 1).
- `status_emptying`: the dock emptying the bin (`state` 22).
- Each `status_*.response.bin` holds two messages: an empty type 5
  acknowledging the request, then the answer as type 4 with the vacuum's own
  `seq`.
- `broadcast.bin`: one of the UDP packets it sends every 5 s.

**Scrubbed:** placeholders are the same length, so every length still
matches. The messages are then re-encrypted and their CRCs recomputed.
Doing that to the unscrubbed messages reproduced the captured bytes exactly,
so the codec is checked against the real vacuum.
- local key → `0123456789abcdef` (what these files decrypt with)
- broadcast `duid` → `000…0001` (22), `ip` → `192.168.1.150`
- every message timestamp and `t` → `1700000000`; `last_clean_t` → `1699990000`
- `clean_area` → `3` then zeros (the home's floor area)
Everything else is as recorded.
