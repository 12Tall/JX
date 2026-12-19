"""Release contracts. Packaging needs neither benchmark code nor measurements."""
import hashlib
from pathlib import Path
import tarfile
import tempfile
import unittest

import release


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

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.binary = Path(tmp.name) / 'jx'
        self.binary.write_bytes(b'test binary')
        self.out = Path(tmp.name) / 'out'

    def test_release_body_keeps_progress_and_plan_but_not_the_manual(self):
        roadmap = {'基础': {'a': '使用 `jx run main.jx` 运行脚本', 'b': '扩展模块支持'}}
        notes = release.release_notes('v1.2.3', roadmap, {'a'})
        self.assertTrue(notes.startswith('**JX v1.2.3 · Linux x86-64 musl**\n'))
        self.assertIn('**基础**：1/2', notes)
        self.assertIn('扩展模块支持', notes.split('## 下一阶段工作计划')[1])
        for text in ('语法说明', '操作手册', 'manual.md', 'jx run', 'jx build', '--version'):
            self.assertNotIn(text, notes.lower())
        release.package(self.out, 'v1.2.3', self.binary, notes)
        self.assertEqual((self.out / 'notes.md').read_text(encoding='utf-8'), notes)

    def test_bundle_is_scoped_and_checksums_cover_both_downloads(self):
        out, binary = self.out, self.binary
        release.package(out, 'v1.2.3', binary, 'preview')
        name = 'jx-v1.2.3-linux-x86_64-musl'
        self.assertEqual({p.name for p in out.iterdir()}, {name, name + '.tar.gz', 'SHA256SUMS', 'notes.md'})
        with tarfile.open(out / f'{name}.tar.gz') as archive:
            self.assertEqual(archive.getnames(), ['jx', 'jx-lsp', 'MANUAL.md'])
            self.assertTrue(archive.getmember('jx-lsp').issym())
            self.assertEqual(archive.getmember('jx-lsp').linkname, 'jx')
            self.assertEqual(archive.extractfile('jx').read(), binary.read_bytes())
            self.assertEqual(archive.getmember('jx').mode, 0o755)
            self.assertEqual(archive.getmember('MANUAL.md').mode, 0o644)
            manual = archive.extractfile('MANUAL.md').read().decode('utf-8')
            self.assertTrue(manual.startswith('# JX v1.2.3 语法说明与操作手册\n'))
            source = (release.ROOT / 'docs/manual.md').read_text(encoding='utf-8')
            self.assertEqual(manual, source.replace('# JX ', '# JX v1.2.3 ', 1))
            self.assertEqual((out / 'notes.md').read_text(encoding='utf-8'), 'preview')
        self.assertEqual((out / 'SHA256SUMS').read_text().splitlines(), [
            f'{hashlib.sha256((out / file).read_bytes()).hexdigest()}  {file}'
            for file in (name, name + '.tar.gz')
        ])
        with self.assertRaises(FileExistsError):
            release.package(out, 'v1.2.3', binary, 'duplicate')
