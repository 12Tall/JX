import json
import tempfile
import unittest
from pathlib import Path

import platform_report as report

SHA = "a" * 40


class PlatformReportTests(unittest.TestCase):
    def summarize(self, probe, target="windows-x64", sha=SHA):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "probe.json"
            path.write_text(json.dumps(probe), encoding="utf-8")
            return report.summarize(target, sha, path)

    def test_windows_cases_by_name_all_pass(self):
        out = self.summarize({"cases": {"hello.exe": {"status": 0}, "abi.exe": {"status": 0}}})
        self.assertEqual(out["format"], "pm-platform-report/v1")
        self.assertEqual((out["target"], out["sha"]), ("windows-x64", SHA))
        self.assertEqual(out["cases"], [{"name": "hello.exe", "status": "passed"},
                                        {"name": "abi.exe", "status": "passed"}])
        self.assertEqual(out["evidence"]["file"], "probe.json")

    def test_listed_cases_keep_mismatches_as_failures(self):
        out = self.summarize({"cases": [{"name": "sum", "status": "match"}, {"name": "loop", "status": "differs"},
                                        {"name": "boot"}]}, target="linux-aarch64")
        self.assertEqual([row["status"] for row in out["cases"]], ["passed", "failed", "passed"])

    def test_rejects_empty_duplicate_and_bad_inputs(self):
        for probe in ({"cases": []}, {"cases": {}}, {}, {"cases": [{"name": "a"}, {"name": "a"}]},
                      {"cases": [{"status": "match"}]}):
            with self.assertRaises(ValueError, msg=probe):
                self.summarize(probe)
        with self.assertRaises(ValueError):
            self.summarize({"cases": {"a": {}}}, sha="HEAD")
        with self.assertRaises(ValueError):
            self.summarize({"cases": {"a": {}}}, target="Windows")


if __name__ == "__main__":
    unittest.main()
