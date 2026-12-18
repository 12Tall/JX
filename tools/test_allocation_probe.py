import unittest

from allocation_probe import verify_trace


PAGE = "mmap(NULL, 4096, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0) = 0x1000\n"
STORE = "mmap(NULL, 8192, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0) = "
ENOMEM = "-1 ENOMEM (Cannot allocate memory) (INJECTED)\n"


class AllocationProbeTests(unittest.TestCase):
    def test_second_mapping_cannot_hide_an_unreleased_store(self):
        trace = STORE + "0x4000\nmunmap(0x4000, 8192) = 0\n"
        verify_trace(PAGE + trace, None, 8192)
        with self.assertRaises(ValueError):
            verify_trace(PAGE + STORE + "0x2000\n" + trace, None, 8192)

    def test_failure_must_match_the_requested_syscall_ordinal(self):
        verify_trace(PAGE + STORE + ENOMEM, ("mmap", 2), None)
        with self.assertRaises(ValueError):
            verify_trace(STORE + ENOMEM, ("mmap", 2), None)

    def test_failed_growth_releases_the_original_store(self):
        failed = PAGE + STORE + "0x2000\nmremap(0x2000, 8192, 16384, MREMAP_MAYMOVE) = " + ENOMEM
        verify_trace(failed + "munmap(0x2000, 8192) = 0\n", ("mremap", 1), 8192)
        for release in ("", "munmap(0x2000, 16384) = 0\n", "munmap(0x4000, 8192) = 0\n"):
            with self.subTest(release=release), self.assertRaises(ValueError):
                verify_trace(failed + release, ("mremap", 1), 8192)
