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
STRICT_EXPECTATIONS = {
    "typed_i64_array": (
        b"9223372036854775807\n", dict(LIMIT, code="JX2005", line=2, column=7,
                                      message="JX backend: expected i64, got i32")),
    "interface_conditional": (
        b"1\n", dict(LIMIT, code="JX0000", line=5, column=20,
                     message="JX backend: expected matching struct type; "
                             "distinct declarations cannot share a layout")),
}
INFERRED_ERRORS = {
    "rust-aot": dict(code="JX2005", line=2, column=7, message="strict AOT expected I64, got I32"),
    "jx-aot": dict(code="JX2005", line=2, column=7, message="JX backend: expected i64, got i32"),
}


class SwitchProbeTests(unittest.TestCase):
    def exercise(self, count=4097, defaults=False, *, include_rust=True, reject=None,
                 partial=False, status=1, stdout=b"", broken=None, elf=True,
                 name=None, sidecar=False):
        calls = []
        images = {}
        expected = STRICT_EXPECTATIONS[name][0] if name else b"42\n"

        def execute(command, cwd, *, isolated=True):
            code, out, err = 0, expected, b""
            if name and "run" in command:
                self.assertEqual((cwd / "main.jx").read_text(encoding="utf-8"),
                                 probe.STRICT_CASES[name][0])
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
                    if sidecar:
                        (cwd / "main.o").touch()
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
            if name:
                row = probe.strict_case(Path("/jx"), Path(tmp), name)
            else:
                row = probe.width_case(Path("/jx"), Path(tmp), count, defaults=defaults,
                                       include_rust=include_rust)
        return row, calls

    def test_strict_cases_require_matching_output_or_exact_rejection(self):
        for name, (output, diagnostic) in STRICT_EXPECTATIONS.items():
            with self.subTest(name=name):
                row, calls = self.exercise(name=name)
                self.assertEqual(row, dict(name=name, expected=output.decode(), status="match"))
                self.assertEqual(calls, ["vm", "rust-build", "rust", "jx-build", "jx"])

                rejection = (json.dumps(diagnostic) + "\n").encode()
                row, calls = self.exercise(name=name, reject=rejection)
                self.assertEqual(row, dict(name=name, expected=output.decode(), status="rust-only",
                                           diagnostic=diagnostic))
                self.assertEqual(calls, ["vm", "rust-build", "rust", "jx-build"])

    def inferred_array(self, *, vm=b"2147483647\n", accept=None, wrong=None, **changes):
        calls = []

        def execute(command, cwd, *, isolated=True):
            self.assertEqual((cwd / "main.jx").read_text(),
                             "const xs=[i64(1)]\nxs[0]=-1\nprint(xs[0]>>>1)\n")
            self.assertIn("--diagnostic=json", command)
            if "run" in command:
                calls.append("vm")
                self.assertTrue(isolated)
                return subprocess.CompletedProcess(command, 0, vm, b""), 10
            self.assertIn("build", command)
            mode = "rust-aot" if "--aot=strict" in command else "jx-aot"
            self.assertEqual(isolated, mode == "jx-aot")
            if mode == "jx-aot":
                self.assertIn("--backend=jx", command)
            calls.append(mode)
            if mode == accept:
                (cwd / command[command.index("-o") + 1]).write_bytes(b"image")
                return subprocess.CompletedProcess(command, 0, b"", b""), 10
            data = dict(INFERRED_ERRORS[mode], mode=mode, phase="compile", source="main.jx")
            if mode == wrong:
                data.update(changes)
            err = (json.dumps(data) + "\n").encode()
            return subprocess.CompletedProcess(command, 1, b"", err), 10

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run", execute), \
                patch.object(probe, "check_elf", return_value=True):
            rows = probe.inferred_array(Path("/jx"), Path(tmp))
        self.assertEqual(calls, ["vm", "rust-aot", "jx-aot"])
        return rows

    def test_inferred_array_requires_i32_vm_behavior_and_both_compile_errors(self):
        self.assertEqual(self.inferred_array(), INFERRED_ERRORS)
        with self.assertRaises(ValueError):
            self.inferred_array(vm=b"9223372036854775807\n")
        for mode in INFERRED_ERRORS:
            with self.subTest(accept=mode), self.assertRaises(ValueError):
                self.inferred_array(accept=mode)
            for change in (dict(line=1), dict(column=8), dict(code="JX0000"), dict(message="wrong")):
                with self.subTest(mode=mode, change=change), self.assertRaises(ValueError):
                    self.inferred_array(wrong=mode, **change)

    def test_strict_cases_fail_on_wrong_result_location_or_partial_output(self):
        for name, (_, diagnostic) in STRICT_EXPECTATIONS.items():
            rejection = (json.dumps(diagnostic) + "\n").encode()
            for kwargs in (dict(broken="vm"), dict(broken="rust-build"), dict(broken="rust"),
                           dict(broken="jx"), dict(elf=False), dict(reject=rejection, partial=True),
                           dict(reject=rejection, sidecar=True)):
                with self.subTest(name=name, kwargs=kwargs), self.assertRaises(ValueError):
                    self.exercise(name=name, **kwargs)
            for field in ("code", "line", "column", "message"):
                value = diagnostic[field]
                wrong = value + 1 if isinstance(value, int) else "wrong"
                err = (json.dumps({**diagnostic, field: wrong}) + "\n").encode()
                with self.subTest(name=name, field=field), self.assertRaises(ValueError):
                    self.exercise(name=name, reject=err)

    def test_either_strict_gap_blocks_switch_when_all_widths_match(self):
        for rejected in (None, *STRICT_EXPECTATIONS):
            def compare(jx, cwd, expected, rejection, *, include_rust=True):
                if rejected and (cwd / "main.jx").read_text() == probe.STRICT_CASES[rejected][0]:
                    return dict(status="rust-only", diagnostic=STRICT_EXPECTATIONS[rejected][1])
                return dict(status="match")

            with self.subTest(rejected=rejected), patch.object(probe, "compile_errors"), \
                    patch.object(probe, "runtime_error"), patch.object(probe, "compare_program", compare):
                report = probe.probe(Path(__file__))
                self.assertCountEqual([row["name"] for row in report["strict"]], STRICT_EXPECTATIONS)
                counts = {"match": 1, "rust-only": 1} if rejected else {"match": 2}
                self.assertEqual(report["counts"]["strict"], counts)
                self.assertEqual(probe.exit_code(report), 2 if rejected else 0)

    def test_dual_backend_boundaries_match(self):
        for count, defaults, slots in ((4096, False, 4096), (4097, False, 4097),
                                       (3971, True, 4096), (3972, True, 4097)):
            with self.subTest(count=count):
                row, calls = self.exercise(count, defaults)
                self.assertEqual((row["parameters"], row["defaults"], row["slots"]),
                                 (count, defaults, slots))
                self.assertEqual(row["status"], "match")
                self.assertEqual(
                    calls, ["vm", "rust-build", "rust", "jx-build", "jx"])

    def test_no_rust_boundaries_cross_the_old_64_kib_limit(self):
        for count, defaults, slots in ((16384, False, 16384), (16385, False, 16385),
                                       (15887, True, 16384), (15888, True, 16385)):
            with self.subTest(count=count):
                row, calls = self.exercise(count, defaults, include_rust=False)
                self.assertEqual((row["parameters"], row["defaults"], row["slots"]),
                                 (count, defaults, slots))
                self.assertEqual(row["status"], "match")
                self.assertEqual(calls, ["vm", "jx-build", "jx"])

    def test_accepting_a_wider_call_requires_matching_execution(self):
        self.assertEqual(self.exercise()[0]["status"], "match")
        for kwargs in (dict(broken="jx"), dict(elf=False)):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.exercise(**kwargs)

    def test_clean_jx_rejection_is_rust_only(self):
        row, calls = self.exercise(reject=REJECTION)
        self.assertEqual(row["status"], "rust-only")
        self.assertEqual(row["diagnostic"], LIMIT)
        self.assertEqual(calls, ["vm", "rust-build", "rust", "jx-build"])
        report = {"counts": {"vm_rust_aot_jx_aot": {"rust-only": 1}}}
        self.assertEqual(probe.exit_code(report), 2)

    def test_rejection_without_rust_comparison_is_a_failure(self):
        with self.assertRaises(ValueError):
            self.exercise(16385, include_rust=False, reject=REJECTION)

    def test_invalid_rejection_or_execution_is_a_failure(self):
        for kwargs in (dict(reject=REJECTION, partial=True),
                       dict(reject=REJECTION, status=2),
                       dict(reject=REJECTION, stdout=b"noise"),
                       dict(broken="rust-build"), dict(broken="rust"),
                       dict(broken="vm")):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.exercise(**kwargs)
        for err in (b"aborted", REJECTION * 2):
            with self.subTest(err=err), self.assertRaises(ValueError):
                self.exercise(reject=err)
        for field, value in LIMIT.items():
            wrong = value + 1 if isinstance(value, int) else "wrong"
            err = (json.dumps({**LIMIT, field: wrong}) + "\n").encode()
            with self.subTest(field=field), self.assertRaises(ValueError):
                self.exercise(reject=err)

    def test_matching_counts_exit_zero(self):
        report = {"counts": {"vm_rust_aot_jx_aot": {"match": 4}}}
        self.assertEqual(probe.exit_code(report), 0)

    def test_runtime_diagnostic_requires_prior_output_and_one_correct_location(self):
        data = dict(mode="vm", phase="runtime", source="main.jx", line=1, column=26,
                    code="JX1002", message="remainder by zero")
        stderr = json.dumps(data).encode() + b"\n"
        for stdout, err in [(b"", stderr), (b"1\n", stderr * 2),
                            (b"1\n", stderr.replace(b"26", b"27"))]:
            output = subprocess.CompletedProcess([], 1, stdout, err)
            with self.subTest(err=err), self.assertRaises(ValueError):
                probe.diagnostic(output, "vm", "runtime", "JX1002", 1, (26,), b"1\n")
