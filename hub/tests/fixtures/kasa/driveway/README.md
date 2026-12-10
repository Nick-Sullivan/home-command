Captures from the Kasa HS110(AU) driveway lights plug at 192.168.1.40
(hw 2.0, fw 1.5.7 Build 191125), over its local protocol on TCP 9999.

On the wire each message is a 4-byte big-endian length, then the JSON
XOR-encrypted with an autokey starting at 171 (`hub/src/kasa/client.rs`).
`*.request.bin` / `*.response.bin` are whole messages as framed on the wire;
`*.response.json` is the same reply decrypted, for reading.

Taken 2026-12-04 with a Python socket script (read-only):
- `sysinfo_off`: `{"system":{"get_sysinfo":{}}}` with the lights off.
  The plug kept the connection open after replying.

Taken 2026-12-04 from the hub's debug log (`RUST_LOG=hub::kasa=debug`) when
the user switched the lights on and then off in the app:
- `set_on`, `set_off`: `set_relay_state` and its reply
  (`{"err_code":0}`, the same for both). The relay read back switched on
  the very next request.
- `sysinfo_on`: the read-back with the lights on. Against `sysinfo_off`
  only `relay_state` and `rssi` differ (`on_time` was still 0).
The hub logs the JSON exactly as sent and received; `*.bin` is that JSON
framed with the codec.

Written from the protocol's documented format, **not yet seen from this
plug** (`*.sample.*`):
- `unknown_method.sample.response.json`: the reply to a method the plug
  doesn't have.

**Scrubbed:** personal identifiers are replaced with same-length
placeholders, so the length prefix still matches, and `*.response.bin` is the
scrubbed JSON re-framed. Re-framing the unscrubbed reply reproduced the
captured bytes exactly, so the codec is checked against the real plug.
- `mac` → `00:00:00:00:00:01`
- `deviceId` → `000…0001` (40), `hwId` → `000…0001` (32), `oemId` → `000…0002` (32)
- `latitude_i` → `-100000`, `longitude_i` → `1000000` (the plug's location)
Everything else, `alias` included, is byte for byte as recorded.
