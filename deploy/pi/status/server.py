#!/usr/bin/env python3
"""The Pi's status page: http://hub.local/ (port 80), and /status.json.

Installed from the SD card on first boot and started before anything else, so
it answers as soon as the Pi is on the network: long before the hub itself is
downloaded. It shows setup progress (from the updater's progress file), the
hub's services and devices (from the hub's /api/status, when it's up) and the
Pi's own health. Standard library only.

Everything is collected every few seconds in the background; a request only
renders the latest snapshot, so the page is fast. A check that fails shows
"unknown" and never breaks the page.
"""

import html
import json
import os
import socket
import subprocess
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PORT = int(os.environ.get("HC_PORT", "80"))
STATE = Path(os.environ.get("HC_STATE", "/var/lib/homecommand"))
ROOT = Path(os.environ.get("HC_ROOT", "/opt/homecommand"))
HUB = os.environ.get("HC_HUB", "http://127.0.0.1:8080")
COLLECT_EVERY = 5  # seconds

OK, WARN, BAD, INFO = "ok", "warn", "bad", "info"
RANK = {INFO: 0, OK: 0, WARN: 1, BAD: 2}

# Setup steps, in order, as update.sh and firstboot.sh write them.
STEPS = [
    ("card", "Read the SD card"),
    ("release", "Find a release on GitHub"),
    ("packages", "Install ffmpeg"),
    ("download", "Download the hub"),
    ("start", "Start the hub"),
]


def row(label, value, level=INFO, when=None):
    """A row; `when` ("3 min ago") shows in small text under the value."""
    r = {"label": label, "value": str(value), "level": level}
    if when:
        r["when"] = when
    return r


def safe(label, fn):
    """Runs one check; any failure becomes an 'unknown' row."""
    try:
        result = fn()
        return result if isinstance(result, list) else [result]
    except Exception as e:  # noqa: BLE001 - one broken check must not break the page
        return [row(label, f"unknown ({type(e).__name__})", WARN)]


def run(*cmd):
    return subprocess.run(cmd, capture_output=True, text=True, timeout=3).stdout


def ago(seconds):
    seconds = max(0, int(seconds))
    if seconds < 60:
        return f"{seconds}s ago"
    if seconds < 3600:
        return f"{seconds // 60} min ago"
    if seconds < 86400:
        return f"{seconds // 3600} h ago"
    return f"{seconds // 86400} days ago"


def duration(seconds):
    seconds = int(seconds)
    days, rest = divmod(seconds, 86400)
    hours, rest = divmod(rest, 3600)
    minutes = rest // 60
    if days:
        return f"{days}d {hours}h"
    if hours:
        return f"{hours}h {minutes}m"
    return f"{minutes}m"


def size(n):
    for unit in ("B", "KB", "MB", "GB"):
        if n < 1024 or unit == "GB":
            return f"{n:.0f} {unit}" if unit in ("B", "KB") else f"{n:.1f} {unit}"
        n /= 1024


# --- Parsers: pure, tested on sample text in test_server.py ---------------


def parse_progress(text):
    """The latest entry per step from the progress file (JSON lines)."""
    steps = {}
    for line in text.splitlines():
        try:
            entry = json.loads(line)
            steps[entry["step"]] = entry
        except (ValueError, KeyError, TypeError):
            continue
    return steps


def parse_meminfo(text):
    info = {}
    for line in text.splitlines():
        key, _, value = line.partition(":")
        if value.strip():
            info[key] = int(value.split()[0]) * 1024
    return info["MemTotal"], info["MemAvailable"]


def parse_df(text):
    """`df -P /` → (total, free) bytes."""
    fields = text.strip().splitlines()[-1].split()
    return int(fields[1]) * 1024, int(fields[3]) * 1024


def parse_throttled(text):
    """`vcgencmd get_throttled` → a row for the power supply."""
    flags = int(text.strip().split("=")[1], 16)
    if flags & 0x1:
        return row("Power", "under-voltage now: use a better power supply", BAD)
    if flags & 0x6:
        return row("Power", "CPU throttled now", WARN)
    if flags & 0x10000:
        return row("Power", "under-voltage has happened since boot", WARN)
    if flags & 0x60000:
        return row("Power", "throttling has happened since boot", WARN)
    return row("Power", "OK", OK)


def parse_wireless(text):
    """/proc/net/wireless → {interface: signal dBm}."""
    signals = {}
    for line in text.splitlines()[2:]:
        iface, _, rest = line.partition(":")
        fields = rest.split()
        if len(fields) >= 3:
            signals[iface.strip()] = int(float(fields[2].rstrip(".")))
    return signals


def parse_addresses(text):
    """`ip -4 -o addr show` → [(interface, address)], loopback left out."""
    out = []
    for line in text.splitlines():
        fields = line.split()
        if len(fields) >= 4 and fields[1] != "lo":
            out.append((fields[1], fields[3].split("/")[0]))
    return out


def parse_systemctl_show(text):
    """`systemctl show a b -p ...` → {Id: {property: value}}."""
    units = {}
    for block in text.strip().split("\n\n"):
        props = dict(line.split("=", 1) for line in block.splitlines() if "=" in line)
        if "Id" in props:
            units[props["Id"]] = props
    return units


# --- Sections -----------------------------------------------------------------


def age(entry, now, boot=None, uptime=None):
    """Seconds since a progress entry. Uses the time since boot when it was
    written this boot: the Pi has no clock battery, so wall-clock times written
    before NTP sets the clock can be hours off."""
    if boot and uptime is not None and entry.get("boot") == boot and "up" in entry:
        return max(0, int(uptime - float(entry["up"])))
    return max(0, int(now - entry.get("at", now)))


def setup_section(progress, now, boot=None, uptime=None):
    """Setup steps, or None once the hub has run."""
    if progress.get("start", {}).get("state") == "ok":
        return None
    rows = []
    for step, label in STEPS:
        entry = progress.get(step)
        if not entry:
            rows.append(row(label, "waiting"))
            continue
        detail = entry.get("detail") or ""
        when = ago(age(entry, now, boot, uptime))
        state = entry.get("state")
        if state == "ok":
            rows.append(row(label, f"done{': ' + detail if detail else ''}", OK, when))
        elif state == "failed":
            rows.append(row(label, detail or "failed", BAD, when))
        else:
            rows.append(row(label, f"{detail or 'working'}…", INFO, when))
    return {"title": "Setup", "rows": rows}


def hub_section(units, current, bad_tags, now, setting_up, uptime=None):
    rows = [row("Version", current or "not installed yet", OK if current else INFO)]
    for unit, label in (("hub.service", "Hub service"), ("go2rtc.service", "go2rtc service")):
        state = units.get(unit, {}).get("ActiveState", "unknown")
        if not current:
            level = INFO
        else:
            level = OK if state == "active" else WARN if state == "activating" else BAD
        rows.append(row(label, state, level))
    updater = units.get("homecommand-update.service", {})
    if updater.get("ActiveState") == "activating":
        rows.append(row("Updater", "running now", INFO))
    elif not setting_up:
        # While setting up, the Setup section says what the updater did.
        exited = updater.get("ExecMainExitTimestamp", "").lstrip("@")
        mono = updater.get("ExecMainExitTimestampMonotonic", "")
        if uptime is not None and mono.isdigit() and int(mono) > 0:
            # Since boot, as wall-clock times can jump (no clock battery).
            when = ago(max(0, int(uptime - int(mono) / 1e6)))
        else:
            when = ago(now - int(exited)) if exited.isdigit() else None
        if not when:
            rows.append(row("Updater", "not run yet", INFO))
        elif updater.get("Result") == "success":
            rows.append(row("Updater", "last run OK", OK, when))
        else:
            rows.append(row("Updater", "last run failed", WARN, when))
    if bad_tags:
        rows.append(row("Rolled back", ", ".join(bad_tags), WARN))
    return {"title": "Hub", "rows": rows}


def devices_section(status, now, setting_up):
    """From the hub's /api/status, or a note that the hub isn't up."""
    if status is None:
        return {
            "title": "Devices",
            "rows": [row("Hub", "not running yet" if setting_up else "not answering",
                         INFO if setting_up else BAD)],
        }
    rows = []
    for d in status.get("devices", []):
        if d.get("online") is None:
            rows.append(row(d["name"], "not heard from yet", INFO))
        elif d["online"]:
            rows.append(row(d["name"], "online", OK))
        else:
            since = ago(now - d["since"]) if d.get("since") else None
            reason = f": {d['reason']}" if d.get("reason") else ""
            rows.append(row(d["name"], f"offline{reason}", BAD, since))
    video = {
        "live": ("live", OK),
        "not_live": ("not live", WARN),
        "video_loss": ("video loss", BAD),
        "off": ("not streamed", INFO),
    }
    for c in status.get("cameras", []):
        text, level = video.get(c.get("video"), (c.get("video"), WARN))
        rows.append(row(f"Camera {c['name']}", text, level))
    door = status.get("garage_door")
    if door:
        text = door["state"] if door.get("online") else f"{door['state']}, offline"
        rows.append(row("Garage door", text, OK if door.get("online") else BAD))
    for light in status.get("lights", []):
        on = {True: "on", False: "off", None: "unknown"}[light.get("on")]
        text = on if light.get("online") else f"{on}, offline"
        rows.append(row(f"Light {light['name']}", text, OK if light.get("online") else BAD))
    return {"title": "Devices", "rows": rows}


def pi_section():
    rows = []

    def network():
        addrs = parse_addresses(run("ip", "-4", "-o", "addr", "show"))
        if not addrs:
            return row("Network", "no address yet", WARN)
        return row("Network", " · ".join(f"{a} ({i})" for i, a in addrs), OK)
    rows += safe("Network", network)

    def wifi():
        signals = parse_wireless(Path("/proc/net/wireless").read_text())
        if not signals:
            return []
        dbm = max(signals.values())
        level = OK if dbm >= -67 else WARN if dbm >= -75 else BAD
        return row("Wi-Fi signal", f"{dbm} dBm", level)
    rows += safe("Wi-Fi signal", wifi)

    def uptime():
        seconds = float(Path("/proc/uptime").read_text().split()[0])
        load = float(Path("/proc/loadavg").read_text().split()[0])
        cores = os.cpu_count() or 1
        level = OK if load <= cores else WARN
        return [row("Uptime", duration(seconds)), row("Load", f"{load:.1f} on {cores} cores", level)]
    rows += safe("Uptime", uptime)

    def temperature():
        celsius = int(Path("/sys/class/thermal/thermal_zone0/temp").read_text()) / 1000
        level = OK if celsius < 70 else WARN if celsius < 80 else BAD
        return row("CPU temperature", f"{celsius:.0f} °C", level)
    rows += safe("CPU temperature", temperature)

    def memory():
        total, available = parse_meminfo(Path("/proc/meminfo").read_text())
        level = OK if available / total > 0.1 else WARN
        return row("Memory free", f"{size(available)} of {size(total)}", level)
    rows += safe("Memory free", memory)

    def disk():
        total, free = parse_df(run("df", "-P", "/"))
        ratio = free / total
        level = OK if ratio > 0.1 else WARN if ratio > 0.05 else BAD
        return row("Disk free", f"{size(free)} of {size(total)}", level)
    rows += safe("Disk free", disk)

    rows += safe("Power", lambda: parse_throttled(run("vcgencmd", "get_throttled")))
    return {"title": "Pi", "rows": rows}


def collect():
    now = time.time()
    try:
        boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
        uptime = float(Path("/proc/uptime").read_text().split()[0])
    except (OSError, ValueError):
        boot, uptime = None, None
    progress = {}
    try:
        progress = parse_progress((STATE / "progress").read_text())
    except OSError:
        pass
    try:
        current = os.readlink(ROOT / "current").rsplit("/", 1)[-1]
    except OSError:
        current = None
    try:
        bad_tags = (STATE / "bad-tags").read_text().split()
    except OSError:
        bad_tags = []
    units = {}
    try:
        units = parse_systemctl_show(run(
            "systemctl", "show", "hub.service", "go2rtc.service", "homecommand-update.service",
            "--timestamp=unix", "-p", "Id,ActiveState,Result,ExecMainExitTimestamp,ExecMainExitTimestampMonotonic"))
    except Exception:  # noqa: BLE001
        pass
    hub_status = None
    try:
        with urllib.request.urlopen(f"{HUB}/api/status", timeout=1) as resp:
            hub_status = json.load(resp)
    except Exception:  # noqa: BLE001 - not up yet, or down
        pass

    setup = setup_section(progress, now, boot, uptime)
    setting_up = setup is not None
    sections = [s for s in (
        setup,
        hub_section(units, current, bad_tags, now, setting_up, uptime),
        devices_section(hub_status, now, setting_up),
        pi_section(),
    ) if s]
    worst = max((RANK[r["level"]] for s in sections for r in s["rows"]), default=0)
    overall = "setting_up" if setting_up and worst < RANK[BAD] else (
        "ok" if worst == 0 else "attention")
    return {
        "hostname": socket.gethostname(),
        "checked_at": int(now),
        "overall": overall,
        "setting_up": setting_up,
        "sections": sections,
    }


# --- Page -------------------------------------------------------------------

STYLE = """
:root{color-scheme:light dark;--bg:#f6f7f9;--panel:#fff;--text:#1d2129;--muted:#667085;
--line:#e4e7ec;--ok:#12805c;--warn:#b54708;--bad:#c4320a;--info:#475467}
@media (prefers-color-scheme:dark){:root{--bg:#101318;--panel:#181c23;--text:#e6e8eb;
--muted:#98a2b3;--line:#2a303a;--ok:#4cc38a;--warn:#f5a524;--bad:#f97066;--info:#98a2b3}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--text);
font:15px/1.45 system-ui,-apple-system,Segoe UI,Roboto,sans-serif}
main{max-width:980px;margin:0 auto;padding:20px 16px 32px}
header{display:flex;justify-content:space-between;align-items:center;gap:12px;margin-bottom:16px}
h1{font-size:22px;margin:0}h2{font-size:13px;text-transform:uppercase;letter-spacing:.04em;
color:var(--muted);margin:0 0 8px}
.pill{border-radius:999px;padding:4px 12px;font-weight:600;border:1px solid var(--line);background:var(--panel)}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(290px,1fr));gap:12px}
.panel{background:var(--panel);border:1px solid var(--line);border-radius:10px;padding:14px}
.row{display:flex;justify-content:space-between;gap:12px;padding:5px 0;border-top:1px solid var(--line)}
.row:first-of-type{border-top:0}.label{color:var(--muted)}.value{text-align:right}
.value small{display:block;font-size:12px;color:var(--muted)}
.ok{color:var(--ok)}.warn{color:var(--warn)}.bad{color:var(--bad)}.info{color:var(--text)}
.attention{border-left:4px solid var(--bad);margin-bottom:12px}
.attention.warn{border-left-color:var(--warn)}.attention ul{margin:0;padding-left:18px}
footer{color:var(--muted);font-size:13px;margin-top:14px;display:flex;justify-content:space-between}
a{color:inherit}
"""

OVERALL = {
    "setting_up": ("Setting up", "info"),
    "ok": ("All OK", "ok"),
    "attention": ("Needs attention", "bad"),
}


def esc(value):
    return html.escape(str(value))


# "hc" in the app icon's colours, inline so it costs no extra request.
FAVICON = "data:image/svg+xml," + urllib.parse.quote(
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'>"
    "<circle cx='16' cy='16' r='15' fill='#2E313A'/>"
    "<circle cx='16' cy='16' r='13.6' fill='none' stroke='#D6926F' stroke-opacity='.6' stroke-width='1.2'/>"
    "<g transform='translate(-.4 1.5)' stroke='#EBE7DF' stroke-width='3.2' fill='none' stroke-linecap='round'>"
    "<path d='M8.5 7v15M8.5 22v-5a3.5 3.5 0 0 1 7 0v5'/><path d='M24.8 16.5a3.8 3.8 0 1 0 0 5.4'/>"
    "</g></svg>"
)


def render(data):
    host = esc(data["hostname"])
    text, level = OVERALL[data["overall"]]
    refresh = 5 if data.get("setting_up") else 30  # fast while it changes
    problems = [(s["title"], r) for s in data["sections"] for r in s["rows"]
                if r["level"] in (WARN, BAD)]
    out = [
        "<!doctype html><html lang='en'><head><meta charset='utf-8'>",
        "<meta name='viewport' content='width=device-width,initial-scale=1'>",
        f"<meta http-equiv='refresh' content='{refresh}'>",
        f"<link rel='icon' href='{FAVICON}'>",
        f"<title>{host} · {esc(text)}</title><style>{STYLE}</style></head><body><main>",
        f"<header><h1>{host}</h1><span class='pill {level}'>{esc(text)}</span></header>",
    ]
    if problems:
        worst = BAD if any(r["level"] == BAD for _, r in problems) else WARN
        items = "".join(f"<li class='{r['level']}'>{esc(t)} · {esc(r['label'])}: {esc(r['value'])}</li>"
                        for t, r in problems)
        out.append(f"<section class='panel attention {worst}'><h2>Needs attention</h2><ul>{items}</ul></section>")
    out.append("<div class='grid'>")
    for s in data["sections"]:
        rows = "".join(f"<div class='row'><span class='label'>{esc(r['label'])}</span>"
                       f"<span class='value {r['level']}'>{esc(r['value'])}"
                       + (f"<small>{esc(r['when'])}</small>" if r.get("when") else "")
                       + "</span></div>"
                       for r in s["rows"])
        out.append(f"<section class='panel'><h2>{esc(s['title'])}</h2>{rows}</section>")
    checked = time.strftime("%H:%M:%S", time.localtime(data["checked_at"]))
    out.append(f"</div><footer><span>Checked {checked} · refreshes every {refresh}s</span>"
               "<a href='/status.json'>JSON</a></footer></main></body></html>")
    return "".join(out)


# --- Server -----------------------------------------------------------------

_latest = None
_ready = threading.Event()


def collect_forever():
    global _latest
    while True:
        try:
            _latest = collect()
            _ready.set()
        except Exception as e:  # noqa: BLE001 - keep collecting
            print(f"collect failed: {e!r}", flush=True)
        time.sleep(COLLECT_EVERY)


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?")[0]
        _ready.wait(timeout=3)
        data = _latest or {"hostname": socket.gethostname(), "checked_at": int(time.time()),
                           "overall": "setting_up", "setting_up": True, "sections": []}
        if path == "/status.json":
            body, kind = json.dumps(data, indent=2), "application/json"
        elif path == "/":
            body, kind = render(data), "text/html; charset=utf-8"
        else:
            self.send_error(404)
            return
        encoded = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(encoded)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(encoded)

    def log_message(self, *args):
        pass  # the page refreshes itself; keep the journal quiet


class DualStackServer(ThreadingHTTPServer):
    """IPv6 and IPv4 on one socket: browsers often try hub.local's IPv6 first."""

    address_family = socket.AF_INET6

    def server_bind(self):
        try:
            self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
        except OSError:
            pass
        super().server_bind()


def main():
    threading.Thread(target=collect_forever, daemon=True).start()
    try:
        server = DualStackServer(("::", PORT), Handler)
    except OSError:
        server = ThreadingHTTPServer(("", PORT), Handler)
    print(f"Status page on port {PORT}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
