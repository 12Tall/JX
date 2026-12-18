import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import switch_probe as probe


LIMIT = dict(mode="jx-aot", phase="compile", code="JX0000", source="main.jx",
             line=2, column=7, message="JX backend: parameter list exceeds frame limits")
REJECTION = (json.dumps(LIMIT) + "\n").encode()


class SwitchProbeTests(unittest.TestCase):
    def exercise(self, count=4097, defaults=False, *, reject=None, partial=False,
                 status=1, stdout=b"", broken=None, elf=True):
        calls = []
        images = {}

        def execute(command, cwd, *, isolated=True):
            code, out, err = 0, b"42\n", b""
            if "build" in command:
                self.assertIn("--diagnostic=json", command)
                backend = "rust" if "--aot=strict" in command else "jx"
                if backend == "jx":
                    self.assertIn("--backend=jx", command)
                phase = backend + "-build"
                exe = cwd / command[command.index("-o") + 1]
                out = b""
                if backend == "jx" and reject is not None:
                    code, out, err = status, stdout, reject
                    if partial:
                        exe.touch()
                elif broken == phase:
                    code, err = 1, b"rustc failed"
                else:
                    exe.write_bytes(b"image")
                    images[exe] = backend
            else:
                phase = "vm" if "run" in command else images[cwd / command[0]]
                if phase == broken:
                    out = b"41\n"
            self.assertEqual(isolated, phase != "rust-build")
            calls.append(phase)
            return subprocess.CompletedProcess(command, code, out, err), 10

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run", execute), \
                patch.object(probe, "check_elf", return_value=elf):
            row = probe.width_case(Path("/jx"), Path(tmp), count, defaults=defaults)
        return row, calls

    def test_default_masks_count_toward_the_call_limit(self):
        for count, defaults, slots in ((4096, False, 4096), (4097, False, 4097),
                                       (3971, True, 4096), (3972, True, 4097)):
            with self.subTest(count=count):
                rejected = slots > 4096
                row, calls = self.exercise(count, defaults, reject=REJECTION if rejected else None)
                self.assertEqual((row["parameters"], row["defaults"], row["slots"]),
                                 (count, defaults, slots))
                self.assertEqual(row["status"], "rust-only" if rejected else "match")
                expected = ["vm", "rust-build", "rust", "jx-build"]
                self.assertCountEqual(calls, expected if rejected else expected + ["jx"])

    def test_accepting_a_wider_call_requires_matching_execution(self):
        self.assertEqual(self.exercise()[0]["status"], "match")
        for kwargs in (dict(broken="jx"), dict(elf=False)):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.exercise(**kwargs)

    def test_only_the_clean_frame_limit_rejection_is_a_gap(self):
        with self.assertRaises(ValueError):
            self.exercise(4096, reject=REJECTION)
        for kwargs in (dict(partial=True), dict(status=2), dict(stdout=b"noise"),
                       dict(broken="rust-build"), dict(broken="rust"), dict(broken="vm")):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.exercise(reject=REJECTION, **kwargs)
        for err in (b"aborted", REJECTION * 2):
            with self.subTest(err=err), self.assertRaises(ValueError):
                self.exercise(reject=err)
        for field, value in LIMIT.items():
            wrong = value + 1 if isinstance(value, int) else "wrong"
            err = (json.dumps({**LIMIT, field: wrong}) + "\n").encode()
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.exercise(reject=err)

    def test_runtime_diagnostic_requires_prior_output_and_one_correct_location(self):
        data = dict(mode="vm", phase="runtime", source="main.jx", line=1, column=26,
                    code="JX1002", message="remainder by zero")
        stderr = json.dumps(data).encode() + b"\n"
        for stdout, err in [(b"", stderr), (b"1\n", stderr * 2),
                            (b"1\n", stderr.replace(b"26", b"27"))]:
            output = subprocess.CompletedProcess([], 1, stdout, err)
            with self.subTest(err=err), self.assertRaises(ValueError):
                probe.diagnostic(output, "vm", "runtime", "JX1002", 1, (26,), b"1\n")
