import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import backend_probe as probe


class ProbeTests(unittest.TestCase):
    def exercise(self, *, reject=None, partial=False, output=b"42\n", elf=True, broken=False):
        case = SimpleNamespace(source="scalar.jx", expected="42\n")
        calls = []

        def execute(command, cwd, *, isolated=True):
            build = len(command) > 1
            backend = command[-1].name
            calls.append((backend, build, isolated))
            out = b""
            if build:
                if broken and backend == "rust":
                    return subprocess.CompletedProcess(command, 1, out, b"rustc failed"), 10
                if backend == "jx" and reject is not None:
                    if partial:
                        (cwd / backend).touch()
                    return subprocess.CompletedProcess(command, 1, out, reject), 10
                (cwd / backend).write_bytes(b"image")
            else:
                out = output if backend == "jx" else case.expected.encode()
            return subprocess.CompletedProcess(command, 0, out, b""), 10 if build else 2

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run", execute), \
                patch.object(probe, "check_elf", return_value=elf):
            return probe.probe(Path("/jx"), case, Path(tmp)), calls

    def test_only_reference_build_sees_the_toolchain_and_timings_are_separate(self):
        row, calls = self.exercise()
        self.assertEqual(row["status"], "match")
        self.assertEqual(calls, [("rust", True, False), ("rust", False, True),
                                 ("jx", True, True), ("jx", False, True)])
        for name in ("rust", "jx"):
            self.assertEqual((row[name]["build_ns"], row[name]["run_ns"]), (10, 2))

    def test_only_clean_explicit_refusals_count_as_gaps(self):
        refusal = b"unsupported JX backend statement"
        self.assertEqual(self.exercise(reject=refusal)[0]["status"], "unsupported")
        for kwargs, status in [({"reject": refusal, "partial": True}, "jx-build-failure"),
                               ({"reject": b"aborted"}, "jx-build-failure"),
                               ({"output": b"41\n"}, "jx-run-failure"),
                               ({"broken": True}, "rust-build-failure"),
                               ({"elf": False}, "jx-elf-failure")]:
            with self.subTest(status=status):
                self.assertEqual(self.exercise(**kwargs)[0]["status"], status)

    def test_no_dynamic_or_writable_executable_image(self):
        for header in ("INTERP", "NEEDED", "RWE"):
            with patch.object(subprocess, "run", return_value=SimpleNamespace(
                    stdout=f"LOAD GNU_STACK {header}")):
                self.assertFalse(probe.check_elf("app"))
