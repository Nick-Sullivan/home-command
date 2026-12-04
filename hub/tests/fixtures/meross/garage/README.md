Real captures from the MSG100 at 192.168.1.30 (hw 7.0.0, fw 7.1.2).
`*.request.json` is what was sent (signed with the real key, which isn't
here); `*.response.txt` is the full reply with headers.

Taken 2026-11-30 with `curl -i`:
- `sign_error`: unsigned request → `ERROR 5001 sign error`.
- `system_all_closed`, `door_state_closed`: door closed.
- `door_config`: travel times (30 s each way).
- `system_ability`: what the firmware supports.

Taken 2026-12-04 from the hub's debug log, when the user pressed Open and then
Close in the app:
- `set_open`, `set_close`: the SET and its SETACK. **The SETACK's `open` is
  where the door was before the pulse**, not where it's going (`execute: 1`
  means the relay fired), so the driver ignores it and polls instead.
- `system_all_open`: a poll while the door was open.

The hub logs bodies only, so these three replies carry the status line and
headers every curl capture had (`HTTP/1.1 200 OK`, `Content-Type:
application/json`, `Connection: close`, no Content-Length, CRLF). That part is
assumed; the bodies are as received.

**Scrubbed:** personal identifiers are replaced with same-length placeholders,
and every new capture gets the same before it is saved:
- device uuid (it embeds the opener's MAC) → `00000000000000000000000000000001`
- `macAddress` → `00:00:00:00:00:01`; `wifiMac` (the router) → `00:00:00:00:00:02`
- `userId` (Meross account) → `1000000`; `bindId` → `XXXXXXXXXXXXXXXX`
Everything else is byte for byte as recorded.
