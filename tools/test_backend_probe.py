import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import backend_probe as probe


class ProbeTests(unittest.TestCase):
    def exercise(self, *, reject=None, partial=False, output=b"42\n", elf=True, broken=False,
                 default_reject=None, default_image=b"image", default_output=b"42\n",
                 leftover=None):
        case = SimpleNamespace(source="scalar.jx", expected="42\n")
        calls = []

        def execute(command, cwd, *, isolated=True):
            build = len(command) > 1
            backend = command[-1].name
            calls.append((backend, build, isolated))
            out = b""
            if build:
                flags = {"rust": ["--backend=rust"], "jx": ["--backend=jx"], "default": []}
                self.assertEqual(command[3:-2], flags[backend])
                if broken and backend == "rust":
                    return subprocess.CompletedProcess(command, 1, out, b"rustc failed"), 10
                error = {"jx": reject, "default": default_reject}.get(backend)
                if error is not None:
                    if partial:
                        (cwd / backend).touch()
                    if leftover == (backend, "symlink"):
                        (cwd / backend).symlink_to("missing")
                    if leftover == (backend, "object"):
                        (cwd / "main.o").touch()
                    return subprocess.CompletedProcess(command, 1, out, error), 10
                (cwd / backend).write_bytes(default_image if backend == "default" else b"image")
            else:
                out = {"jx": output, "default": default_output}.get(backend, case.expected.encode())
            return subprocess.CompletedProcess(command, 0, out, b""), 10 if build else 2

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run", execute), \
                patch.object(probe, "check_elf", return_value=elf):
            return probe.probe(Path("/jx"), case, Path(tmp)), calls

    def test_only_reference_build_sees_the_toolchain_and_timings_are_separate(self):
        row, calls = self.exercise()
        self.assertEqual(row["status"], "match")
        self.assertEqual(calls, [("rust", True, False), ("rust", False, True),
                                 ("jx", True, True), ("jx", False, True),
                                 ("default", True, True), ("default", False, True)])
        for name in ("rust", "jx", "default"):
            self.assertEqual((row[name]["build_ns"], row[name]["run_ns"]), (10, 2))

    def test_only_clean_explicit_refusals_count_as_gaps(self):
        refusal = b"unsupported JX backend statement"
        row, _ = self.exercise(reject=refusal, default_reject=refusal)
        self.assertEqual(row["status"], "unsupported")
        for kwargs, status in [({"reject": refusal, "partial": True}, "jx-build-failure"),
                               ({"reject": b"aborted"}, "jx-build-failure"),
                               ({"output": b"41\n"}, "jx-run-failure"),
                               ({"broken": True}, "rust-build-failure"),
                               ({"elf": False}, "jx-elf-failure")]:
            with self.subTest(status=status):
                self.assertEqual(self.exercise(**kwargs)[0]["status"], status)

    def test_default_must_match_explicit_jx_even_when_one_or_both_refuse(self):
        refusal = b"unsupported JX backend statement"
        for kwargs in (dict(reject=refusal), dict(default_reject=refusal),
                       dict(reject=refusal, default_reject=refusal + b" near line 3")):
            with self.subTest(kwargs=kwargs):
                self.assertEqual(self.exercise(**kwargs)[0]["status"], "default-build-mismatch")
        self.assertEqual(self.exercise(default_image=b"other")[0]["status"], "default-image-mismatch")
        self.assertEqual(self.exercise(default_output=b"41\n")[0]["status"], "default-run-failure")

    def test_rejection_with_a_dangling_link_or_object_file_is_a_build_failure(self):
        refusal = b"unsupported JX backend statement"
        for backend in ("jx", "default"):
            for kind in ("symlink", "object"):
                with self.subTest(backend=backend, kind=kind):
                    row, _ = self.exercise(reject=refusal, default_reject=refusal,
                                           leftover=(backend, kind))
                    self.assertEqual(row["status"], f"{backend}-build-failure")

    def test_no_dynamic_or_writable_executable_image(self):
        for header in ("INTERP", "NEEDED", "RWE"):
            with patch.object(subprocess, "run", return_value=SimpleNamespace(
                    stdout=f"LOAD GNU_STACK {header}")):
                self.assertFalse(probe.check_elf("app"))
