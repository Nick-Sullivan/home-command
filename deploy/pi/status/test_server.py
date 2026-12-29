"""Tests for the status page: python3 -m unittest (in deploy/pi/status).

The /proc, df, vcgencmd, ip and systemctl samples are written from those
tools' documented formats, not yet captured from the Pi: replace them with
real captures once it's running (see CLAUDE.md, "Fakes come from real
captures").
"""

import json
import unittest

import server as s

MEMINFO_SAMPLE = """MemTotal:         921148 kB
MemFree:          302412 kB
MemAvailable:     612340 kB
Buffers:           21236 kB
"""

DF_SAMPLE = """Filesystem     1024-blocks    Used Available Capacity Mounted on
/dev/mmcblk0p2     7123456 3012345   3790123      45% /
"""

WIRELESS_SAMPLE = """Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlan0: 0000   48.  -62.  -256        0      0      0      7     12        0
"""

IP_SAMPLE = """1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
3: wlan0    inet 192.168.1.50/24 brd 192.168.1.255 scope global dynamic wlan0\\       valid_lft 86000sec
"""

SYSTEMCTL_SAMPLE = """Id=hub.service
ActiveState=active
Result=success
ExecMainExitTimestamp=

Id=go2rtc.service
ActiveState=failed
Result=exit-code
ExecMainExitTimestamp=@1000

Id=homecommand-update.service
ActiveState=inactive
Result=success
ExecMainExitTimestamp=@900
"""

# Captured from a Pi 3 on first boot (2026-12-12): the updater's wall-clock
# exit time was written before NTP set the clock, so it reads 18 h old; the
# monotonic time says 88 s after boot. /proc/uptime read 217.60 then.
SYSTEMCTL_PI = """Result=success
ExecMainExitTimestamp=
ExecMainExitTimestampMonotonic=0
Id=hub.service
ActiveState=inactive

Result=success
ExecMainExitTimestamp=
ExecMainExitTimestampMonotonic=0
Id=go2rtc.service
ActiveState=inactive

Result=success
ExecMainExitTimestamp=@1796962569
ExecMainExitTimestampMonotonic=87840806
Id=homecommand-update.service
ActiveState=inactive
"""
PI_NOW = 1797029763  # the Pi's clock at the capture, after NTP
PI_UPTIME = 217.60


def progress(*entries):
    return "\n".join(json.dumps(e) for e in entries)


class Parsers(unittest.TestCase):
    def test_meminfo(self):
        self.assertEqual(s.parse_meminfo(MEMINFO_SAMPLE), (921148 * 1024, 612340 * 1024))

    def test_df(self):
        self.assertEqual(s.parse_df(DF_SAMPLE), (7123456 * 1024, 3790123 * 1024))

    def test_wireless(self):
        self.assertEqual(s.parse_wireless(WIRELESS_SAMPLE), {"wlan0": -62})

    def test_addresses_skip_loopback(self):
        self.assertEqual(s.parse_addresses(IP_SAMPLE), [("wlan0", "192.168.1.50")])

    def test_systemctl_show(self):
        units = s.parse_systemctl_show(SYSTEMCTL_SAMPLE)
        self.assertEqual(units["go2rtc.service"]["ActiveState"], "failed")
        self.assertEqual(units["homecommand-update.service"]["ExecMainExitTimestamp"], "@900")

    def test_throttled(self):
        self.assertEqual(s.parse_throttled("throttled=0x0")["level"], s.OK)
        self.assertEqual(s.parse_throttled("throttled=0x50005")["level"], s.BAD)
        self.assertEqual(s.parse_throttled("throttled=0x50000")["level"], s.WARN)

    def test_progress_keeps_the_latest_per_step_and_skips_junk(self):
        text = progress(
            {"step": "release", "state": "failed", "detail": "no release on GitHub yet", "at": 1},
            {"step": "release", "state": "ok", "detail": "v0.1.0", "at": 2},
        ) + "\nnot json\n"
        steps = s.parse_progress(text)
        self.assertEqual(steps["release"]["state"], "ok")


class Sections(unittest.TestCase):
    def test_setup_shows_each_step_until_the_hub_has_started(self):
        steps = s.parse_progress(progress(
            {"step": "card", "state": "ok", "at": 100},
            {"step": "release", "state": "failed", "detail": "no release on GitHub yet", "at": 160},
        ))
        section = s.setup_section(steps, now=200)
        values = {r["label"]: (r["value"], r.get("when"), r["level"]) for r in section["rows"]}
        self.assertEqual(values["Read the SD card"], ("done", "1 min ago", s.OK))
        self.assertEqual(values["Find a release on GitHub"],
                         ("no release on GitHub yet", "40s ago", s.BAD))
        self.assertEqual(values["Start the hub"], ("waiting", None, s.INFO))

        done = s.parse_progress(progress({"step": "start", "state": "ok", "at": 300}))
        self.assertIsNone(s.setup_section(done, now=400))

    def test_ages_use_time_since_boot_when_the_clock_jumped(self):
        # Written at 88 s after boot with the clock still 18 h behind.
        steps = s.parse_progress(progress(
            {"step": "card", "state": "ok", "at": 1796962518, "boot": "b1", "up": 37.2},
            {"step": "release", "state": "ok", "at": 1796962566, "boot": "b0", "up": 85.0},
        ))
        rows = {r["label"]: (r["value"], r.get("when")) for r in
                s.setup_section(steps, PI_NOW, boot="b1", uptime=PI_UPTIME)["rows"]}
        self.assertEqual(rows["Read the SD card"], ("done", "3 min ago"))
        # From an earlier boot: only the wall clock is left.
        self.assertEqual(rows["Find a release on GitHub"], ("done", "18 h ago"))

    def test_updater_age_uses_time_since_boot(self):
        units = s.parse_systemctl_show(SYSTEMCTL_PI)
        rows = {r["label"]: (r["value"], r.get("when")) for r in
                s.hub_section(units, "v0.1.0", [], PI_NOW, setting_up=False, uptime=PI_UPTIME)["rows"]}
        self.assertEqual(rows["Updater"], ("last run OK", "2 min ago"))

    def test_while_setting_up_the_updater_row_is_left_to_setup(self):
        units = s.parse_systemctl_show(SYSTEMCTL_PI)
        labels = [r["label"] for r in
                  s.hub_section(units, None, [], PI_NOW, setting_up=True, uptime=PI_UPTIME)["rows"]]
        self.assertNotIn("Updater", labels)

    def test_devices_say_when_the_hub_is_not_up(self):
        setting_up = s.devices_section(None, now=0, setting_up=True)
        self.assertEqual(setting_up["rows"][0]["value"], "not running yet")
        self.assertEqual(setting_up["rows"][0]["level"], s.INFO)
        later = s.devices_section(None, now=0, setting_up=False)
        self.assertEqual(later["rows"][0]["level"], s.BAD)

    def test_devices_from_the_hubs_status(self):
        status = {
            "devices": [
                {"name": "nvr", "online": False, "since": 40, "reason": "timed out"},
                {"name": "plug", "online": None, "since": None, "reason": None},
            ],
            "cameras": [{"name": "front", "video": "live"}, {"name": "shed", "video": "off"},
                        {"name": "garage", "video": "video_loss"}],
            "garage_door": {"name": "garage_door", "state": "closed", "online": True, "camera": None},
            "lights": [{"name": "driveway_lights", "on": None, "online": False}],
        }
        rows = {r["label"]: (r["value"], r["level"])
                for r in s.devices_section(status, now=100, setting_up=False)["rows"]}
        self.assertEqual(rows["nvr"], ("offline: timed out", s.BAD))
        self.assertEqual(rows["plug"], ("not heard from yet", s.INFO))
        self.assertEqual(rows["Camera front"], ("live", s.OK))
        self.assertEqual(rows["Camera shed"], ("not streamed", s.INFO))
        self.assertEqual(rows["Camera garage"], ("video loss", s.BAD))
        self.assertEqual(rows["Garage door"], ("closed", s.OK))
        self.assertEqual(rows["Light driveway_lights"], ("unknown, offline", s.BAD))

    def test_hub_section(self):
        units = s.parse_systemctl_show(SYSTEMCTL_SAMPLE)
        rows = {r["label"]: (r["value"], r["level"])
                for r in s.hub_section(units, "v0.1.0", ["v0.0.9"], now=1000, setting_up=False)["rows"]}
        self.assertEqual(rows["Version"], ("v0.1.0", s.OK))
        self.assertEqual(rows["Hub service"], ("active", s.OK))
        self.assertEqual(rows["go2rtc service"], ("failed", s.BAD))
        self.assertEqual(rows["Updater"], ("last run OK", s.OK))
        self.assertEqual(rows["Rolled back"], ("v0.0.9", s.WARN))

    def test_before_install_services_are_not_problems(self):
        rows = s.hub_section({}, None, [], now=0, setting_up=True)["rows"]
        self.assertTrue(all(r["level"] == s.INFO for r in rows), rows)


class Page(unittest.TestCase):
    def data(self, overall, rows, setting_up=False):
        return {"hostname": "hub", "checked_at": 0, "overall": overall,
                "setting_up": setting_up, "sections": [{"title": "Devices", "rows": rows}]}

    def test_names_are_escaped(self):
        page = s.render(self.data("ok", [s.row("<script>x", "a&b", s.OK)]))
        self.assertIn("&lt;script&gt;x", page)
        self.assertIn("a&amp;b", page)
        self.assertNotIn("<script>x", page)

    def test_the_browser_shows_the_checked_time_in_its_own_timezone(self):
        page = s.render(self.data("ok", []) | {"checked_at": 1700000000})
        self.assertIn("<time id='checked'>", page)
        self.assertIn("new Date(1700000000 * 1000).toLocaleTimeString", page)

    def test_the_time_goes_under_the_value(self):
        page = s.render(self.data("ok", [s.row("Read the SD card", "done", s.OK, "11 min ago")]))
        self.assertIn("done<small>11 min ago</small></span>", page)
        self.assertNotIn("<small>", s.render(self.data("ok", [s.row("Version", "v0.1.0", s.OK)])))

    def test_problems_are_listed_and_refresh_follows_setup(self):
        page = s.render(self.data("attention", [s.row("nvr", "offline", s.BAD)]))
        self.assertIn("Needs attention", page)
        self.assertIn("content='30'", page)
        setting_up = s.render(self.data("setting_up", [s.row("Hub", "not running yet")], True))
        self.assertIn("content='5'", setting_up)
        self.assertNotIn("<h2>Needs attention", setting_up)
        # A failed setup step needs attention, and still refreshes fast.
        stuck = s.render(self.data("attention", [s.row("Release", "none", s.BAD)], True))
        self.assertIn("Needs attention", stuck)
        self.assertIn("content='5'", stuck)


if __name__ == "__main__":
    unittest.main()
