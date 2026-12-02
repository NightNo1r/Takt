"""Regression tests for the CLI's wire contract and local scheduling."""
import datetime as dt
import fcntl
import io
import os
import plistlib
from pathlib import Path
import runpy
import tempfile
import unittest
from unittest.mock import patch, MagicMock
from zoneinfo import ZoneInfo


cli = runpy.run_path(str(Path(__file__).with_name("takt")))
NY = ZoneInfo("America/New_York")


def request(argv, now):
    return cli["request_args"](cli["parse_args"](argv), now)


class ScheduleTest(unittest.TestCase):
    def test_schedule_rules_and_integrations(self):
        now = dt.datetime.now(ZoneInfo("UTC"))
        rule = '{"kind":"planned"}'
        for argv, channel, payload in [
            (["reminder", "schedule"], "cli:board-schedule", []),
            (["reminder", "schedule", "--days", "fri,mon", "--time", "12:30", "--time", "09:00"],
             "cli:set-board-schedule", [{"weekdays":[1,5], "times":["12:30","09:00"]}]),
            (["reminder", "schedule", "--days", "none"], "cli:set-board-schedule", [{"weekdays":[]}]),
            (["reminder", "schedule", "--clear-times"], "cli:set-board-schedule", [{"times":[]}]),
            (["reminder", "add-rule", "task", rule, "--if-revision", "rev", "--request-id", "key"],
             "task:add-reminder-rule", [{"id":"task","rule":{"kind":"planned"},"ifRevision":"rev"}]),
            (["reminder", "remove-rule", "task", rule],
             "task:remove-reminder-rule", [{"id":"task","rule":{"kind":"planned"}}]),
            (["sync", "on", "calendar", "--source", "cloud"], "cli:sync-on", [{"service":"calendar","sourceId":"cloud"}]),
            (["sync", "off", "reminders"], "cli:sync-off", [{"service":"reminders"}]),
            (["sync", "sources", "calendar"], "cli:sync-sources", [{"service":"calendar"}]),
        ]:
            with self.subTest(argv=argv):
                args = cli["parse_args"](argv)
                self.assertEqual(args.channel, channel)
                self.assertEqual(cli["request_args"](args, now), payload)

    def test_sync_and_unscheduled(self):
        now = dt.datetime.now(NY)
        cases = [
            (["sync", "status", "--task", "abc"], "cli:sync-status", [{"taskId":"abc"}]),
            (["sync", "status", "reminders"], "cli:sync-status", [{"service":"reminders"}]),
            (["sync", "now", "calendar"], "calendar:sync", []),
            (["sync", "now", "reminders"], "reminders:force-sync", []),
            (["task", "list", "--started", "--without-next-reminder"], "task:list", [{"started":True, "withoutNextReminder":True}]),
            (["task", "remind", "first", "second", "--remind-every", "2h"], "task:bulk-change",
             [{"ids":["first","second"], "addReminderRules":[{"kind":"interval","minutes":120}]}]),
            (["reminder", "coverage"], "notifications:coverage", []),
            (["task", "list", "--unscheduled"], "task:list", [{"unscheduled":True}]),
        ]
        for argv, channel, payload in cases:
            with self.subTest(argv=argv):
                args = cli["parse_args"](argv)
                self.assertEqual((args.channel, cli["request_args"](args, now)), (channel, payload))

    def test_planned_start_and_batch_preview(self):
        now = dt.datetime(2026, 12, 2, 14, tzinfo=NY)
        fields, = request(["task", "add", "Report", "--plan", "tomorrow", "--plan-at", "09:00",
                           "--due", "2026-12-11", "--at", "17:00", "--remind-every", "2h", "--remind-on-start"], now)
        self.assertEqual(fields, {"title":"Report", "plannedDate":"2026-12-03T09:00",
            "dueDate":"2026-12-11T17:00", "reminderIntervalMinutes":120, "reminderRules":[{"kind":"planned"}]})
        args = cli["parse_args"](["task", "batch", "--dry-run"])
        with patch("sys.stdin", io.StringIO('[{"op":"add","title":"Report"}]')):
            self.assertEqual((args.channel, cli["request_args"](args, now)),
                             ("cli:batch-preview", [[{"op":"add","title":"Report"}]]))

    def test_tomorrow_reminders(self):
        now = dt.datetime(2026, 12, 31, 23, 45, tzinfo=NY)
        fields, = request(["task", "add", "--due", "tomorrow", "--at", "07:45",
                           "--remind-at", "07:15", "--remind-at", "07:30", "--", "- Позвонить"], now)
        self.assertEqual(fields, {"title": "- Позвонить", "dueDate": "2027-01-01T07:45",
                                  "reminderTimes": ["07:15", "07:30"]})

    def test_capture_source_commands(self):
        now = dt.datetime(2026, 12, 31, tzinfo=NY)
        self.assertEqual(request(["capture","save","Handle tomorrow","--request-id","key"],now),
                         [{"text":"Handle tomorrow"}])
        self.assertEqual(request(["capture","link","s","a","b"],now), [{"id":"s","taskIds":["a","b"]}])
        with patch("sys.stdin",io.StringIO('[{"op":"add","title":"Review"}]')):
            self.assertEqual(request(["capture","apply","s","--request-id","process-s"],now),
                             [{"id":"s","operations":[{"op":"add","title":"Review"}]}])

    def test_series_zone_relative_day(self):
        now = dt.datetime(2027, 3, 26, 21, 30, tzinfo=NY)
        fields, = request(["task", "add", "Berlin", "--tz", "Europe/Berlin", "--recurrence", "weekly",
                           "--due", "tomorrow", "--at", "09:00"], now)
        self.assertEqual(fields["recurrenceZone"], "Europe/Berlin")
        self.assertEqual(fields["dueDate"][:16], "2027-03-28T09:00")
        self.assertEqual(request(["task", "update", "id", "--clear-tz"], now),
                         [{"id":"id", "recurrenceZone":None}])

    def test_working_hours_and_pause(self):
        now = dt.datetime(2027, 3, 10, tzinfo=NY)
        fields, = request(["task", "add", "Report", "--remind-every", "2h",
                           "--remind-window", "10:00-18:00", "--remind-days", "weekdays",
                           "--pause-until", "2027-03-16T13:15"], now)
        self.assertEqual(fields["reminderIntervalWindow"], {"start":"10:00","end":"18:00","weekdays":[1,2,3,4,5]})
        self.assertEqual(fields["reminderPausedUntil"], "2027-03-16T13:15:00-04:00")
        self.assertEqual(request(["task", "update", "id", "--resume-reminders", "--clear-window"], now),
                         [{"id":"id","reminderPausedUntil":None,"reminderIntervalWindow":None}])
        for flags in [["--remind-days", "mon"], ["--remind-window", "18:00-10:00"],
                      ["--remind-window", "10:00-18:00", "--remind-days", "moonday"],
                      ["--pause-until", "2027-03-14T02:30"]]:
            with self.subTest(flags=flags), self.assertRaises(ValueError):
                request(["task", "update", "id", *flags], now)

    def test_interval_without_deadline(self):
        now = dt.datetime(2026, 12, 2, tzinfo=NY)
        self.assertEqual(request(["task", "add", "report", "--remind-every", "2h"], now),
                         [{"title": "report", "reminderIntervalMinutes": 120}])
        self.assertEqual(request(["task", "update", "id", "--clear-interval"], now),
                         [{"id": "id", "reminderIntervalMinutes": None}])
        with self.assertRaises(SystemExit), patch("sys.stderr", new_callable=io.StringIO):
            request(["task", "add", "report", "--remind-every", "169h"], now)

    def test_elapsed_across_dst(self):
        now = dt.datetime(2026, 3, 8, 1, 45, tzinfo=NY)
        self.assertEqual(request(["task", "add", "report", "--in", "30m"], now)[0]["dueDate"],
                         "2026-03-08T03:15:00-04:00")
        now = dt.datetime(2026, 11, 1, 1, 45, tzinfo=NY)
        self.assertEqual(request(["task", "add", "report", "--in", "30m"], now)[0]["dueDate"],
                         "2026-11-01T01:15:00-05:00")

    def test_invalid_wall_time(self):
        now = dt.datetime(2026, 1, 1, tzinfo=NY)
        for args in [["--due", "2026-03-08T02:30"], ["--due", "2026-11-01T01:30"],
                     ["--due", "2026-02-29"], ["--at", "13:45"], ["--in", "0m"],
                     ["--in", "30m", "--at", "13:45"], ["--remind-at", "12:00"]]:
            with self.subTest(args=args), self.assertRaises(ValueError):
                request(["task", "add", "report"] + args, now)
        absolute = request(["task", "add", "report", "--due", "2026-11-01T06:30Z"], now)
        self.assertEqual(absolute[0]["dueDate"], "2026-11-01T06:30:00+00:00")

    def test_fixed_instant_and_wall_dates(self):
        now = dt.datetime(2026, 3, 7, 23, 45, 37, tzinfo=NY)
        for value in ("2026-03-08T11:00+01:00", "2026-03-08T11:00:00+01:00"):
            fields, = request(["task", "add", "report", "--due", value, "--plan", value], now)
            self.assertEqual(fields["dueDate"], "2026-03-08T11:00:00+01:00")
            self.assertEqual(fields["plannedDate"], fields["dueDate"])
        elapsed = request(["task", "add", "report", "--in", "5h"], now)[0]["dueDate"]
        self.assertEqual(elapsed, "2026-03-08T05:45:37-04:00")
        wall = request(["task", "add", "report", "--due", "tomorrow", "--at", "09:00"], now)[0]["dueDate"]
        self.assertEqual(wall, "2026-03-08T09:00")

    def test_zoned_retry_and_old_receipts(self):
        anchor = {"instant":"2026-03-08T04:30:45Z","zone":"America/New_York"}
        now = cli["replay_clock"](anchor, ZoneInfo("Europe/Moscow"))
        self.assertEqual(now.date().isoformat(), "2026-03-07")
        fields, = request(["task", "add", "report", "--in", "5h", "--plan", "tomorrow"], now)
        self.assertEqual(fields["dueDate"], "2026-03-08T05:30:45-04:00")
        self.assertEqual(fields["plannedDate"], "2026-03-08")
        args = cli["parse_args"](["task","add","old","--due","2042-06-05T10:00+01:00","--plan","2042-06-05T10:00:15+01:00"])
        fields, = cli["request_args"](args, now)
        cli["legacy_schedules"](fields, args, now.tzinfo)
        self.assertEqual(fields["dueDate"], "2042-06-05T05:00")
        self.assertEqual(fields["plannedDate"], "2042-06-05T05:00:15-04:00")

    def test_guarded_actions_series_and_signals(self):
        now = dt.datetime(2026, 12, 2, tzinfo=NY)
        for argv, channel, fields in [
            (["task", "update", "t", "--title", "OK", "--if-revision", "rev"], "task:update",
             [{"id":"t","title":"OK","ifRevision":"rev"}]),
            (["task", "history", "--head"], "cli:history-head", []),
            (["task", "undo", "--if-action", "head"], "task:undo-last-user-action", [{"ifAction":"head"}]),
            (["task", "list", "--plan-from", "2026-12-01", "--plan-to", "2026-12-07"], "task:list",
             [{"planFrom":"2026-12-01","planTo":"2026-12-07"}]),
            (["task", "skip", "t", "--request-id", "q"], "task:skip", [{"id":"t"}]),
            (["task", "series", "t"], "task:series", [{"id":"t"}]),
            (["task", "reopen", "t", "--standalone"], "task:reopen", [{"id":"t","standalone":True}]),
            (["reminder", "list", "--task", "t", "--view", "upcoming", "--limit", "3", "--cursor", "c"],
             "notifications:occurrences", [{"taskId":"t","view":"upcoming","limit":3,"cursor":"c"}]),
            (["reminder", "snooze", "sig", "--for", "tomorrow"], "notifications:snooze", [{"signal":"sig","action":"tomorrow"}]),
        ]:
            with self.subTest(argv=argv):
                args = cli["parse_args"](argv)
                self.assertEqual((args.channel, cli["request_args"](args, now)), (channel, fields))
        with self.assertRaises(ValueError):
            request(["reminder", "snooze", "t", "--at", "1", "--for", "30m"], now)
        with self.assertRaises(ValueError):
            request(["task", "update", "t", "--if-revision", "r"], now)

    def test_patch_keeps_fields(self):
        now = dt.datetime(2026, 1, 1, tzinfo=NY)
        self.assertEqual(request(["task", "update", "id", "--no-today"], now),
                         [{"id": "id", "today": False}])
        self.assertEqual(request(["task", "update", "id", "--clear-due", "--clear-reminders"], now),
                         [{"id": "id", "dueDate": None, "reminderTimes": []}])
        self.assertEqual(request(["task", "delete", "id"], now), ["id"])
        self.assertEqual(request(["task", "done", "id", "--cascade"], now),
                         [{"id": "id", "completeChildren": True}])

    def test_iso_clock_and_relative_plan(self):
        now = dt.datetime(2026, 12, 2, 9, 0, tzinfo=NY)
        value = "2026-12-03T11:00:42.123456+03:00"
        fields, = request(["task", "add", "report", "--due", value, "--plan", "today", "--plan-at", "12:45",
                           "--parent", "p", "--status", "waiting", "--recurrence", "weekly",
                           "--remind-before", "3d", "--remind-before", "1h"], now)
        self.assertEqual(dt.datetime.fromisoformat(fields["dueDate"]), dt.datetime.fromisoformat(value))
        self.assertEqual(fields["plannedDate"], "2026-12-02T12:45")
        self.assertEqual(fields["reminderRules"], [{"kind":"before","minutes":4320},{"kind":"before","minutes":60}])
        self.assertEqual((fields["parentId"], fields["status"], fields["recurrence"]), ("p","waiting","weekly"))
        self.assertEqual(request(["task","add","report","--due",now.isoformat()], now)[0]["dueDate"], now.isoformat())

    def test_view_and_next_page(self):
        now = dt.datetime(2026,12,2,tzinfo=NY)
        fields, = request(["task","list","--view","upcoming","--sort","due","--due-from","2026-12-03",
                           "--due-to","2026-12-09","--limit","10","--offset","10"], now)
        self.assertEqual(fields, {"view":"upcoming","sort":"due","dueFrom":"2026-12-03","dueTo":"2026-12-09","limit":10,"offset":10})
        self.assertEqual(request(["search","abc","--chats","--limit","1"], now),
                         [{"query":"abc", "includeChats":True, "limit":1}])

    def test_batch_and_attachment_wire(self):
        now = dt.datetime(2026,12,2,tzinfo=NY)
        with patch("sys.stdin",io.StringIO('[{"op":"add","title":"hello"}]')):
            self.assertEqual(request(["task","batch","--request-id","A"],now), [[{"op":"add","title":"hello"}]])
        with tempfile.TemporaryDirectory() as name:
            path=Path(name)/"alpha.txt"
            path.write_bytes(b"abc")
            fields, = request(["attachment","add",str(path),"--note","n","--request-id","key"],now)
            self.assertEqual(fields,{"filename":"alpha.txt","data":"YWJj","mimeType":"text/plain","noteId":"n"})
        self.assertEqual(request(["reminder","snooze","t","--generation","g","--at","42","--for","2h"],now),
                         [{"id":"t","generation":"g","at":42,"action":"2h"}])

    def test_trash_and_guarded_commands(self):
        now = dt.datetime(2027, 1, 1, tzinfo=NY)
        self.assertEqual(request(["task","restore","A","B"],now), [{"ids":["A","B"]}])
        self.assertEqual(request(["task","trash"],now), [])
        self.assertEqual(request(["task","done","A","--if-revision","abc"],now),
                         [{"id":"A","ifRevision":"abc"}])
        self.assertEqual(request(["task","delete","A","--if-revision","abc"],now),
                         [{"id":"A","ifRevision":"abc"}])
        self.assertEqual(request(["task","move","waiting","A","B","--if-revision","rev1","--if-revision","rev2"],now),
                         [{"ids":["A","B"],"status":"waiting","ifRevisions":{"A":"rev1","B":"rev2"}}])
        with self.assertRaises(ValueError):
            request(["task","delete","A","B","--if-revision","rev1"],now)
        self.assertEqual(request(["note","edit-block","N","2.1","updated","--if-revision","rev"],now),
                         [{"id":"N","path":"2.1","text":"updated","ifRevision":"rev"}])

    def test_bulk_request(self):
        now = dt.datetime(2026, 1, 1, tzinfo=NY)
        for argv, channel, fields in [
                (["move", "waiting", "A", "B"], "task:bulk-change", {"ids": ["A", "B"], "status": "waiting"}),
                (["delete", "A", "B"], "task:bulk-change", {"ids": ["A", "B"], "delete": True}),
                (["delete", "A", "--cascade"], "task:delete", {"id": "A", "cascade": True})]:
            args = cli["parse_args"](["task"] + argv)
            self.assertEqual(args.channel, channel)
            self.assertEqual(cli["request_args"](args, now), [fields])


class TransportTest(unittest.TestCase):
    def test_cold_start_uses_app_permissions(self):
        # A direct child process inherits the terminal's TCC attribution on macOS.
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            bundle = root / "With spaces" / "Takt.app"
            ready = object()
            namespace = cli["connect"].__globals__
            probe = MagicMock(side_effect=[None, None, ready])
            with patch.dict(namespace, try_connect=probe, executable=lambda: bundle / "Contents/MacOS/takt"), patch.object(namespace["subprocess"], "Popen") as launch:
                launch.return_value.poll.return_value = 0
                self.assertIs(cli["connect"](root), ready)
            command, = launch.call_args.args
            self.assertEqual(list(map(str, command)), ["/usr/bin/open", "-g", "-a", str(bundle),
                                                        "--env", f"TAKT_PROFILE_DIR={root}", "--args", "--cli-background"])
            self.assertNotIn("TZ", launch.call_args.kwargs["env"])

    def test_waits_for_current_owner(self):
        # A GUI that already holds the profile lock can still be building its windows.
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)
            with (path / "owner.lock").open("w") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX)
                ready = object()
                namespace = cli["connect"].__globals__
                probe = MagicMock(side_effect=[None, None, ready])
                with patch.dict(namespace, try_connect=probe), patch.object(namespace["subprocess"], "Popen") as launch:
                    self.assertIs(cli["connect"](path), ready)
                    launch.assert_not_called()
                with patch.dict(namespace, START_TIMEOUT=0.01), patch.object(namespace["subprocess"], "Popen") as launch:
                    with self.assertRaisesRegex(ValueError, "Quit any old Takt version"):
                        cli["connect"](path)
                    launch.assert_not_called()

    def test_no_retry_on_lost_reply(self):
        stream = MagicMock()
        stream.__enter__.return_value = stream
        stream.makefile.return_value = io.BytesIO()
        with patch.dict(cli["execute"].__globals__, connect=lambda root: stream):
            with self.assertRaisesRegex(ValueError, "Unknown command outcome"):
                cli["execute"]("task:create", [{"title": "once"}])
        stream.sendall.assert_called_once()

    def test_untrusted_endpoint(self):
        with tempfile.TemporaryDirectory() as name:
            path = Path(name)
            (path / "redirect").write_text("/tmp/socket")
            (path / "cli-endpoint").symlink_to(path / "redirect")
            with self.assertRaisesRegex(ValueError, "unsafe ownership or permissions"):
                cli["try_connect"](path)


class InstallTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.home = Path(self.temp.name).resolve()
        self.repo = self.home / "Documents/Git/Takt"
        self.bin = self.home / ".local/bin"
        self.skills = self.home / ".codex/skills"
        self.links = (self.bin / "takt", self.skills / "takt-cli")
        self.installer = runpy.run_path(str(Path(__file__).with_name("install-cli.py")))
        self.bundle = self.repo / "src-tauri/target/release/bundle/macos/Takt.app"
        self.resources = self.bundle / "Contents/Resources"
        self.bin.mkdir(parents=True)
        self.skills.mkdir(parents=True)
        home = patch.object(Path, "home", return_value=self.home)
        home.start()
        self.addCleanup(home.stop)

    def write_assets(self, base, layout):
        cli, skill = (base / suffix for suffix in layout)
        cli.parent.mkdir(parents=True, exist_ok=True)
        cli.write_text("#!/usr/bin/env python3\n")
        cli.chmod(0o755)
        skill.mkdir(parents=True, exist_ok=True)
        (skill / "SKILL.md").write_text("---\nname: takt-cli\n---\n")
        return cli, skill

    def bundle_assets(self):
        sources = self.write_assets(self.bundle, self.installer["BUNDLED"])
        binary = self.bundle / "Contents/MacOS/takt"
        binary.parent.mkdir()
        binary.touch(mode=0o755)
        with (self.bundle / "Contents/Info.plist").open("wb") as file:
            plistlib.dump({"CFBundleIdentifier": "dev.takt.desktop"}, file)
        return sources

    def install(self, root):
        with patch("sys.stdout", new=io.StringIO()):
            self.installer["install"](root, self.bin, self.skills)

    def test_repairs_renamed_checkout(self):
        sources = self.bundle_assets()
        legacy = self.repo.with_name("smartScheduler")
        for link, suffix in zip(self.links, self.installer["CHECKOUT"]):
            link.symlink_to(legacy / suffix)
        self.install(self.resources)
        self.assertEqual(tuple(p.readlink() for p in self.links), sources)
        inodes = [p.lstat().st_ino for p in self.links]
        self.install(self.resources)
        self.assertEqual([p.lstat().st_ino for p in self.links], inodes)

    def test_upgrades_source_install(self):
        source = self.write_assets(self.repo, self.installer["CHECKOUT"])
        self.assertEqual(self.installer["assets"](self.repo), source)
        self.install(self.repo)
        bundled = self.bundle_assets()
        self.install(self.repo)
        self.assertEqual(tuple(p.readlink() for p in self.links), bundled)

    def test_moving_a_bundle(self):
        self.bundle_assets()
        self.install(self.resources)
        moved = self.home / "With spaces" / "Personal Takt.app"
        moved.parent.mkdir()
        self.bundle.rename(moved)
        self.install(moved / "Contents/Resources")
        self.assertEqual(tuple(p.readlink() for p in self.links),
                         tuple(moved / p for p in self.installer["BUNDLED"]))
        # Test executable discovery from the actual installed symlink, after the move.
        with patch.dict(cli["executable"].__globals__, __file__=str(self.links[0])), patch.dict(os.environ):
            os.environ.pop("TAKT_APP", None)
            self.assertEqual(cli["executable"](), moved / "Contents/MacOS/takt")

    def test_keeps_foreign_entries(self):
        self.bundle_assets()
        original = self.repo.with_name("smartScheduler") / "scripts/takt"
        self.links[0].symlink_to(original)
        self.links[1].symlink_to(self.home / "unrelated" / "skills/takt-cli")
        with self.assertRaises(FileExistsError):
            self.install(self.repo)
        self.assertEqual(self.links[0].readlink(), original)
        self.assertEqual(self.links[1].readlink(), self.home / "unrelated" / "skills/takt-cli")
        self.links[1].unlink()
        self.links[1].write_text("private")
        with self.assertRaises(FileExistsError):
            self.install(self.repo)
        self.assertEqual(self.links[1].read_text(), "private")
        self.assertEqual(self.links[0].readlink(), original)


if __name__ == "__main__":
    unittest.main()
