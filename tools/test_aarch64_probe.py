import struct
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import aarch64_probe as probe


def image():
    # A trivial AArch64 exit(0), independent of the JX emitter.
    code = bytes.fromhex("000080d2 a80b80d2 010000d4")
    base, size = 0x400000, 176 + len(code)
    header = struct.pack("<16sHHIQQQI6H", b"\x7fELF\x02\x01\x01", 2, 183, 1,
                         base + 176, 64, 0, 0, 64, 56, 2, 0, 0, 0)
    load = struct.pack("<II6Q", 1, 5, 0, base, base, size, size, 65536)
    stack = struct.pack("<II6Q", 0x6474e551, 6, 0, 0, 0, 0, 0, 16)
    return header + load + stack + code


class Aarch64ProbeTests(unittest.TestCase):
    def test_optional_arena_is_zero_fill_and_separate_from_text(self):
        data = bytearray(image())
        data[176:176] = struct.pack("<II6Q", 1, 6, 0, 0x90000000, 0x90000000, 0, 8 << 20, 65536)
        struct.pack_into("<H", data, 56, 3)
        struct.pack_into("<Q", data, 24, 0x400000 + 232)
        struct.pack_into("<QQ", data, 96, len(data), len(data))
        self.assertEqual(probe.inspect_elf(data)["arena_bytes"], 8 << 20)
        for offset in (180, 184, 192, 208, 216, 224):
            bad = data.copy()
            bad[offset] ^= 1
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                probe.inspect_elf(bad)

    def test_elf_rejects_other_cpus_tables_invalid_loads_and_dynamic_dependencies(self):
        data = image()
        self.assertEqual(probe.inspect_elf(data)["entry"], 0x400000 + 176)
        for offset, value in [(4, 1), (5, 2), (16, 3), (18, 62), (24, 0), (40, 1),
                              (56, 3), (60, 1), (68, 7), (80, 1), (96, 0), (112, 1),
                              (120, 2), (120, 3), (124, 7)]:
            bad = bytearray(data)
            bad[offset] = value
            with self.subTest(offset=offset, value=value), self.assertRaises(ValueError):
                probe.inspect_elf(bad)
        for truncated in (data[:175], data[:-1]):
            with self.assertRaises(ValueError):
                probe.inspect_elf(truncated)

    def exercise(self, broken=None):
        case = next(c for c in probe.CASES if c.name == "remainder")
        jx, qemu = Path("/jx"), Path("/qemu-aarch64")
        calls = []

        def execute(command, cwd):
            calls.append(command)
            status, out, err = 1, case.stdout, case.stderr
            source, app = cwd / "main.jx", cwd / "app"
            if "build" in command:
                self.assertEqual(command, [jx, "build", "main.jx", "--backend=jx",
                                           "--target=aarch64-linux", "-o", "app"])
                app.write_bytes(b"bad" if broken == "elf" else image())
                status, out, err = int(broken == "build"), b"", b""
            elif "run" in command:
                self.assertEqual(command, [jx, "run", "main.jx"])
                self.assertEqual(source.read_text(), case.source)
                if broken == "vm":
                    status = 0
            else:
                self.assertEqual(command, [qemu, app])
                self.assertFalse(source.exists())
                if broken == "exit":
                    status = 0
                if broken == "output":
                    out = b""
                if broken == "location":
                    err = err.replace(b":26:", b":27:")
            return subprocess.CompletedProcess(command, status, out, err), 1

        with tempfile.TemporaryDirectory() as tmp, patch.object(probe, "run", execute):
            row = probe.run_case(jx, qemu, Path(tmp), case)
        self.assertEqual(len(calls), 3)
        return row

    def test_source_removed_and_error_location_and_prior_output_preserved(self):
        row = self.exercise()
        self.assertEqual((row["status"], row["exit_code"], row["stdout"]), ("match", 1, "1\n"))
        self.assertEqual(row["elf"]["sha256"], probe.digest(image()))
        for broken in ("vm", "build", "elf", "exit", "output", "location"):
            with self.subTest(broken=broken), self.assertRaises(ValueError):
                self.exercise(broken)
