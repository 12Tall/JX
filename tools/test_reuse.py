"""Offline contract for release reuse. No token or runner required."""

import io
import json
import tarfile
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
import zipfile

import release
import reuse


class CandidateTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.folder = root / "out"
        self.dist = root / "dist"
        binary = root / "binary"
        binary.write_bytes(b"sample")
        self.repo, self.sha, self.tag = "org/test", "a" * 40, "v1.2.3"
        release.package(self.dist, self.tag, binary, "**JX v1.2.3 · Linux x86-64 musl**\n")
        self.source = reuse.identity(self.repo, self.sha, self.tag, 35, 2)
        reuse.seal(self.dist, self.source)
        self.run_info = dict(id=35, run_number=11, run_attempt=2, repository=dict(full_name=self.repo),
                             head_repository=dict(full_name=self.repo), path=reuse.WORKFLOW,
                             event="push", head_sha=self.sha, head_branch="main")
        self.jobs = [dict(name="verify", conclusion="success", head_sha=self.sha)]
        self.artifact = dict(id=71, name="jx-candidate-35-2", expired=False)
        self.paths = []
        self.pack()

    def pack(self, extra=None):
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w") as archive:
            for path in self.dist.iterdir():
                archive.write(path, path.name)
            if extra:
                archive.writestr(extra, b"unexpected")
        self.data = out.getvalue()
        self.artifact.update(digest="sha256:" + reuse.digest(self.data), size_in_bytes=len(self.data))

    def fetch(self, path):
        self.paths.append(path)
        base = "/runs/35/"
        if "/workflows/ci.yml/runs?" in path:
            self.assertIn("head_sha=" + self.sha, path)
            return json.dumps(dict(workflow_runs=[self.run_info]))
        if base + "attempts/2/jobs?" in path:
            return json.dumps(dict(jobs=self.jobs))
        if path.endswith(base + "artifacts?name=jx-candidate-35-2"):
            return json.dumps(dict(artifacts=[self.artifact]))
        if path.endswith("/artifacts/71/zip"):
            return self.data
        self.fail(path)

    def lookup(self):
        return reuse.lookup(self.repo, self.sha, self.tag, "main", self.folder, self.fetch)

    def test_exact_build_preserves_every_byte_except_internal_metadata(self):
        self.assertIsNone(self.lookup())
        self.assertEqual(sorted(p.name for p in self.folder.iterdir()), sorted(reuse.filenames(self.tag)))
        for path in self.folder.iterdir():
            self.assertEqual(path.read_bytes(), (self.dist / path.name).read_bytes())

    def test_no_push_or_wrong_attempt_or_failed_job_does_not_download(self):
        self.assertTrue(reuse.lookup(self.repo, self.sha, self.tag, "main", self.folder,
                                     lambda _: b'{"workflow_runs":[]}'))
        for conclusion in (None, "cancelled", "failure", "skipped"):
            self.jobs[0]["conclusion"] = conclusion
            self.assertTrue(self.lookup())
        self.jobs.clear()
        self.assertTrue(self.lookup())
        self.assertFalse(any("/artifacts" in path for path in self.paths))

    def test_expiry_and_absent_artifact_request_full_verification(self):
        self.artifact["expired"] = True
        self.assertTrue(self.lookup())
        self.assertTrue(reuse.lookup(self.repo, self.sha, self.tag, "main", self.folder,
                         lambda path: b'{"artifacts":[]}' if "/artifacts?" in path else self.fetch(path)))
        self.assertFalse(self.folder.exists())

    def test_untrusted_sources_are_not_reused(self):
        for key, value in [("event", "pull_request"), ("head_branch", "elsewhere"),
                           ("path", "another.yml"), ("head_sha", "b" * 40),
                           ("head_repository", {"full_name": "fork/test"})]:
            old = self.run_info[key]
            self.run_info[key] = value
            with self.assertRaisesRegex(ValueError, "untrusted run"):
                self.lookup()
            self.run_info[key] = old

    def test_tampered_download_or_unexpected_members_fail_closed(self):
        self.data += b"tamper"
        with self.assertRaisesRegex(ValueError, "digest"):
            self.lookup()
        self.pack("../escape")
        with self.assertRaisesRegex(ValueError, "members"):
            self.lookup()
        self.assertFalse(self.folder.exists())

    def test_wrong_attempt_or_modified_notes_do_not_publish(self):
        path = self.dist / "candidate.json"
        original = path.read_bytes()
        manifest = json.loads(original)
        manifest["source"]["attempt"] = 1
        path.write_text(json.dumps(manifest))
        self.pack()
        with self.assertRaisesRegex(ValueError, "source"):
            self.lookup()
        path.write_bytes(original)
        (self.dist / "notes.md").write_text("replaced")
        self.pack()
        with self.assertRaisesRegex(ValueError, "contents"):
            self.lookup()
        self.assertFalse(self.folder.exists())

    def test_language_server_must_link_to_the_bundled_program(self):
        files = {p.name: p.read_bytes() for p in self.dist.iterdir() if p.name != "candidate.json"}
        binary, archive, sums, _ = reuse.filenames(self.tag)
        out = io.BytesIO()
        with tarfile.open(fileobj=io.BytesIO(files[archive])) as src, \
                tarfile.open(fileobj=out, mode="w:gz") as dst:
            for entry in src:
                if entry.name == "jx-lsp":
                    entry.linkname = "../other"
                dst.addfile(entry, src.extractfile(entry) if entry.isfile() else None)
        files[archive] = out.getvalue()
        files[sums] = "".join(f"{reuse.digest(files[n])}  {n}\n" for n in (binary, archive)).encode()
        with self.assertRaisesRegex(ValueError, "bad jx-lsp link"):
            reuse.validate(files, self.tag)

    def test_candidate_excludes_reports_and_archive_must_match_the_executable(self):
        files = {p.name: p.read_bytes() for p in self.dist.iterdir() if p.name != "candidate.json"}
        with self.assertRaisesRegex(ValueError, "unexpected release files"):
            reuse.validate({**files, "benchmark.json": b"{}"}, self.tag)
        binary, archive, sums, _ = reuse.filenames(self.tag)
        files[binary] = b"tamper"  # same size: the archive bytes must also match
        with self.assertRaisesRegex(ValueError, "checksum"):
            reuse.validate(files, self.tag)
        files[sums] = "".join(f"{reuse.digest(files[n])}  {n}\n" for n in (binary, archive)).encode()
        with self.assertRaisesRegex(ValueError, "archive binary mismatch"):
            reuse.validate(files, self.tag)
