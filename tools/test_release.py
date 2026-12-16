import hashlib
import json
import statistics
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import benchmark
import release


class BenchmarkTests(unittest.TestCase):
    def test_wrong_output_or_nonzero_exit_stops_the_comparison(self):
        for script in ["print('wrong')", "print(42); exit(1)"]:
            with self.assertRaises(RuntimeError):
                benchmark.timed([sys.executable, "-c", script], "42\n")

    def test_aot_pairs_each_fresh_build_with_its_first_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "answer"
            build = ["jx", "build", "answer.jx", "-o", output]
            # Deliberately make the median of sums differ from the sum of medians.
            times = iter([99, 99, 1, 5, 2, 1, 8, 2])

            def timed(command, expected):
                if command == build:
                    self.assertEqual(expected, "")
                    output.touch(exist_ok=False)
                else:
                    self.assertEqual(command, [output])
                    self.assertEqual(expected, "JX 42\n")
                    self.assertTrue(output.is_file())
                return next(times)

            with patch("benchmark.timed", side_effect=timed):
                result = benchmark.sample({"aot": [output]}, "JX 42\n", 3, {"aot": build})
            self.assertEqual(result["aot_build"], [1, 2, 8])
            self.assertEqual(result["aot"], [5, 1, 2])
            self.assertEqual(result["aot_total"], [6, 3, 10])
            self.assertEqual(statistics.median(result["aot_total"]), 6)

    def test_compiled_runs_rotate_as_pairs_without_reusing_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            outputs = {k: Path(tmp) / k for k in ('aot', 'c_o2', 'c_o3')}
            commands = {k: [v] for k, v in outputs.items()}
            builds = {k: ['build', v] for k, v in outputs.items()}
            order = []

            def timed(command, expected):
                path = command[-1]
                if command[0] == 'build':
                    self.assertEqual(expected, '')
                    path.touch(exist_ok=False)
                    order.append(path.name)
                    return len(order)
                self.assertEqual(expected, 'ok\n')
                self.assertTrue(path.exists())
                self.assertEqual(order[-1], path.name)
                return 10

            with patch('benchmark.timed', side_effect=timed):
                samples = benchmark.sample(commands, 'ok\n', 3, builds)
            self.assertEqual(samples['c_o2_build'], [5, 7, 12])
            self.assertEqual(samples['c_o3_total'], [16, 18, 20])
            self.assertEqual(samples['aot_total'], [14, 19, 21])

    def test_warmup_is_discarded_and_order_rotates(self):
        with patch("benchmark.timed", side_effect=[99, 99, 1, 2, 3, 4]) as run:
            times = benchmark.sample({"vm": ["jx"], "node": ["node"]}, "ok\n", 2, {})
        self.assertEqual(times, {"vm": [1, 4], "node": [2, 3]})
        self.assertEqual([call.args[0][0] for call in run.call_args_list],
                         ["jx", "node", "jx", "node", "node", "jx"])


class ReleaseTests(unittest.TestCase):
    def test_only_matching_stable_tags(self):
        self.assertEqual(release.release_tag("1.2.3", "v1.2.3"), "v1.2.3")
        for tag in ["v1.2.4", "1.2.3", "v1.2.3-rc1", "v1.2.3/other"]:
            with self.assertRaises(ValueError):
                release.release_tag("1.2.3", tag)
        with self.assertRaises(ValueError):
            release.release_tag("1.2.3-rc1", "v1.2.3-rc1")

    def test_zero_partial_failed_or_ignored_suites_cannot_establish_progress(self):
        summary = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;"
        ok = "test first ... ok\n" + summary
        self.assertEqual(release.passed_tests(ok), {"first"})
        for invalid in ["", summary, ok.replace("1 passed", "2 passed"),
                        ok.replace("0 failed", "1 failed"), ok.replace("0 ignored", "1 ignored"),
                        ok.replace("0 filtered", "1 filtered"), ok.replace("ok.", "FAILED.")]:
            with self.assertRaises(ValueError):
                release.passed_tests(invalid)

    def test_plan_follows_the_first_unfinished_milestone(self):
        roadmap = {"MVP": {"a": "one", "b": "two"}, "AOT": {"c": "three"}}
        status = release.progress(roadmap, {"a"})
        done, plan = status.split("## 下一阶段工作计划")
        self.assertIn("1/2", done)
        self.assertNotIn("two", done)
        self.assertIn("two", plan)
        self.assertNotIn("three", plan)
        self.assertIn("three", release.progress(roadmap, {"a", "b"}))
        self.assertIn("待确认", release.progress(roadmap, {"a", "b", "c"}))
        with self.assertRaises(ValueError):
            release.progress(roadmap, {"other"})

    def test_release_notes_append_the_current_manual(self):
        manual = (release.ROOT / "docs/manual.md").read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary, out = root / "jx", root / "out"
            binary.write_bytes(b"test binary")
            release.package(out, "v1.2.3", binary, {}, "preview\n")
            notes = (out / "notes.md").read_text(encoding="utf-8")
            self.assertIn("# JX v1.2.3 语法说明与操作手册", notes)
            self.assertEqual(notes, "preview\n\n" + manual.replace("# JX ", "# JX v1.2.3 ", 1))

    def test_bundle_is_scoped_and_checksums_cover_all_downloads(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary, out = root / "jx", root / "out"
            binary.write_bytes(b"test binary")
            release.package(out, "v1.2.3", binary, {"runs": 12}, "preview")
            name = "jx-v1.2.3-linux-x86_64-musl"
            self.assertEqual(json.loads((out / "benchmark.json").read_text()), {"runs": 12})
            with tarfile.open(out / f"{name}.tar.gz") as archive:
                self.assertEqual(archive.getnames(), ["jx", "MANUAL.md"])
                self.assertEqual(archive.extractfile("jx").read(), binary.read_bytes())
                self.assertTrue(archive.getmember("jx").mode & 0o111)
                manual = archive.extractfile("MANUAL.md").read().decode("utf-8")
                self.assertTrue(manual.startswith("# JX v1.2.3 语法说明与操作手册\n"))
                self.assertEqual((out / "notes.md").read_text(encoding="utf-8"),
                                 f"preview\n\n{manual}")
            checksums = (out / "SHA256SUMS").read_text().splitlines()
            self.assertEqual(checksums, [
                f"{hashlib.sha256((out / file).read_bytes()).hexdigest()}  {file}"
                for file in (name, name + ".tar.gz", "benchmark.json")
            ])
            with self.assertRaises(FileExistsError):
                release.package(out, "v1.2.3", binary, {}, "duplicate")
