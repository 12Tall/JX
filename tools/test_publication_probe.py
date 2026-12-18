"""Synthetic traces for the compiler's no-replace publication protocol."""
import unittest

from publication_probe import check_trace


CLOSE = "close(3) = 0\n"
SOURCE = 'open("main.jx", O_RDONLY|O_CLOEXEC) = 3\n' + CLOSE
CREATE = 'open(".jx-elf-123", O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC, 0755) = 3\n'
SYNC = "fsync(3) = 0\n"
INTERRUPTED = "fsync(3) = -1 EINTR (Interrupted system call) (INJECTED)\n"
FAILED = "fsync(3) = -1 EIO (Input/output error) (INJECTED)\n"
LINK = 'linkat(AT_FDCWD, ".jx-elf-123", AT_FDCWD, "app", 0) = 0\n'
EXISTS = LINK.replace("= 0", "= -1 EEXIST (File exists)")
REMOVE = 'unlink(".jx-elf-123") = 0\n'
PUBLISH = CREATE + SYNC + CLOSE + LINK + REMOVE


class PublicationProbeTests(unittest.TestCase):
    def test_valid_sequences(self):
        for case, trace, count in (
            ("success", SOURCE + PUBLISH, 1),
            ("success", PUBLISH.replace("open(", "openat(AT_FDCWD, "), 1),
            ("success", CREATE + SYNC + CLOSE + 'link(".jx-elf-123", "app") = 0\n'
                        'unlinkat(AT_FDCWD, ".jx-elf-123", 0) = 0\n', 1),
            ("EINTR", SOURCE + CREATE + INTERRUPTED + SYNC + CLOSE + LINK + REMOVE, 2),
            ("EIO", SOURCE + CREATE + FAILED + CLOSE + REMOVE, 1),
            ("existing", SOURCE + CREATE + SYNC + CLOSE + EXISTS + REMOVE, 1),
        ):
            with self.subTest(case=case, trace=trace):
                self.assertEqual(check_trace(case, trace), count)

    def test_sync_and_close_must_use_the_exclusive_temporary_file(self):
        for old, new in (
            (CREATE, ""),
            (CREATE, CREATE.replace("= 3", "= 4")),
            (CREATE, CREATE.replace("O_EXCL|", "")),
            (CREATE, CREATE.replace("123", "124")),
            (SYNC, "fsync(4) = 0\n"),
            (CLOSE, ""),
            (CLOSE, "close(4) = 0\n"),
            (SYNC + CLOSE, CLOSE + SYNC),
            (CLOSE + LINK, LINK + CLOSE),
        ):
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                check_trace("success", SOURCE + PUBLISH.replace(old, new))

    def test_rejects_wrong_order_or_identity_and_incomplete_cleanup(self):
        for case, tail in (
            ("success", LINK + SYNC + CLOSE + REMOVE),
            ("success", SYNC + CLOSE + REMOVE + LINK),
            ("success", SYNC + CLOSE + LINK + REMOVE.replace("123", "124")),
            ("success", SYNC + CLOSE + LINK.replace("app", "other") + REMOVE),
            ("EINTR", INTERRUPTED + CLOSE + LINK + REMOVE),
            ("EINTR", INTERRUPTED + SYNC.replace("3", "4") + CLOSE + LINK + REMOVE),
            ("EIO", FAILED + CLOSE + LINK + REMOVE),
            ("EIO", FAILED + SYNC + CLOSE + REMOVE),
            ("EIO", FAILED + CLOSE),
            ("EIO", FAILED + REMOVE),
            ("EIO", FAILED + CLOSE + REMOVE.replace("= 0", "= -1 EPERM (Operation not permitted)")),
            ("EIO", FAILED.replace(" (INJECTED)", "") + CLOSE + REMOVE),
            ("existing", SYNC + CLOSE + LINK + REMOVE),
            ("existing", SYNC + CLOSE + EXISTS.replace("EEXIST", "EACCES") + REMOVE),
        ):
            with self.subTest(case=case, tail=tail), self.assertRaises(ValueError):
                check_trace(case, SOURCE + CREATE + tail)
