import json
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import windows_probe as probe


def image():
    # Minimal input for the .text, .bss and .reloc directory checks.
    data = bytearray(1536)
    data[:2] = b'MZ'
    struct.pack_into('<I', data, 60, 64)
    struct.pack_into('<4sHH', data, 64, b'PE', 0x8664, 3)
    struct.pack_into('<H', data, 88, 0x20b)
    struct.pack_into('<II', data, 88 + 112 + 40, 0x3000, 12)
    for index, section in enumerate([(b'.text', 32, 0x1000, 512, 512),
                                     (b'.bss', 64, 0x2000, 0, 0),
                                     (b'.reloc', 12, 0x3000, 512, 1024)]):
        struct.pack_into('<8sIIII', data, 328 + 40 * index, *section)
    struct.pack_into('<QQ', data, 520, 0x2000, 0x2040)
    struct.pack_into('<IIHH', data, 1024, 0x1000, 12, 0xa008, 0xa010)
    return data


class WindowsProbeTests(unittest.TestCase):
    def test_rejects_invalid_page_size_type_duplicate_and_address(self):
        self.assertEqual(probe.inspect_pe(image()), 2)
        for offset, value in [(1024, 1), (1028, 8), (1033, 0x30), (1034, 8), (528, 65)]:
            bad = image()
            bad[offset] = value
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                probe.inspect_pe(bad)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.wine = Path(__file__)
        app = image()
        row = dict(sha256=probe.digest(app), dir64=2,
                   expected=dict(status=1, stdout='ok\n', stderr='error\n'))
        self.manifest = dict(cli_sha256='test', cases=dict.fromkeys(sorted(probe.PROGRAMS), row))
        for name in probe.PROGRAMS:
            (self.root / name).write_bytes(app)
        self.save()

    def save(self):
        (self.root / 'manifest.json').write_text(json.dumps(self.manifest), encoding='utf-8')

    def test_variable_frame_cases_are_in_the_native_bundle(self):
        cases = {case.name: case for case in probe.cases()}
        self.assertEqual(len(probe.PROGRAMS), 30)
        self.assertEqual({name + '.exe' for name in cases}, probe.PROGRAMS)
        self.assertIn('a16384:i32', cases['large_frame'].source)
        self.assertEqual(cases['large_frame'].stdout, b'42\n')
        self.assertIn('print(big(1023,', cases['mixed_frames'].source)
        self.assertIn('print(big(1024,', cases['mixed_frames'].source)
        self.assertIn(b'call depth exceeded', cases['mixed_frames'].stderr)

    @patch('windows_probe.subprocess.run')
    def test_verifies_all_hashes_and_case_names_before_running(self, run):
        with self.assertRaisesRegex(ValueError, 'missing C ABI'):
            probe.verify(self.root, self.wine, require_abi=True)
        (self.root / 'wide.exe').write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError, 'file changed'):
            probe.verify(self.root, self.wine)
        (self.root / 'wide.exe').unlink()
        del self.manifest['cases']['wide.exe']
        self.save()
        with self.assertRaisesRegex(ValueError, 'incomplete case set'):
            probe.verify(self.root, self.wine)
        run.assert_not_called()

    @patch('windows_probe.platform.platform', return_value='Linux')
    @patch('windows_probe.subprocess.check_output', return_value='wine-test')
    @patch('builtins.print')
    def test_compares_raw_streams_and_status_and_labels_wine(self, *_):
        def execute(command, stdout, stderr, **kwargs):
            stdout.write(out)
            stderr.write(err)
            return subprocess.CompletedProcess(command, status)

        with patch('windows_probe.subprocess.run', execute):
            status, out, err = 1, b'ok\n', b'error\n'
            report = probe.verify(self.root, self.wine)
            self.assertEqual(report['runner']['mode'], 'wine')
            self.assertEqual(report['counts'], {'match': 30})
            for status, out, err in [(0, b'ok\n', b'error\n'), (1, b'ok\r\n', b'error\n'),
                                     (1, b'ok\n', b'')]:
                with self.assertRaises(ValueError):
                    probe.verify(self.root, self.wine)

    @patch('windows_probe.os.name', 'posix')
    def test_wine_prefix_must_stay_outside_the_repository(self):
        repo = Path(probe.__file__).resolve().parents[1]
        for inside in (repo / 'target' / 'jx-t-02' / 'prefix', repo):
            with self.subTest(prefix=inside), self.assertRaisesRegex(ValueError, 'outside the repository'):
                probe.check_wine_prefix({'WINEPREFIX': str(inside)})
        probe.check_wine_prefix({'WINEPREFIX': str(self.root / 'wine')})
        probe.check_wine_prefix({})

    @patch('windows_probe.subprocess.run')
    def test_wine_run_refuses_a_prefix_inside_the_repository(self, run):
        repo = Path(probe.__file__).resolve().parents[1]
        with patch.dict('windows_probe.os.environ', {'WINEPREFIX': str(repo / 'target' / 'wine')}):
            with self.assertRaisesRegex(ValueError, 'outside the repository'):
                probe.verify(self.root, self.wine)
        run.assert_not_called()

    def test_native_mode_requires_windows(self):
        with self.assertRaisesRegex(ValueError, 'requires Windows x64'):
            probe.verify(self.root)
