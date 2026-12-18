"""Synthetic strace -ff records for the Linux runtime dependency probe."""
import unittest

from runtime_probe import check_trace


EXEC = 'execve("./app", ["./app"], 0x1000 /* 1 var */) = 0\n'
MAP = "mmap(NULL, 4096, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0) = 0x8000\n"
OUTPUT = 'write(1, "42\\n", 3) = 3\nexit(0) = ?\n'
PROGRAM = EXEC + MAP + """\
mremap(0x8000, 4096, 8192, MREMAP_MAYMOVE) = 0x9000
clock_gettime(CLOCK_MONOTONIC, {tv_sec=1, tv_nsec=2}) = 0
sched_getaffinity(0, 1024, [0 1])        = 8
clone(child_stack=0xb000, flags=CLONE_VM|CLONE_THREAD|CLONE_SIGHAND) = 123
futex(0xc000, FUTEX_WAIT, 1, NULL) = -1 EAGAIN (Resource temporarily unavailable)
munmap(0x9000, 8192) = 0
""" + OUTPUT
THREAD = "futex(0xc000, FUTEX_WAKE, 1) = 0\nexit(0) = ?\n"
OPEN = 'openat(AT_FDCWD, "main.jx", O_RDONLY|O_CLOEXEC) = 3\n'
PROTECT = "mprotect(0x8000, 4096, PROT_READ|PROT_EXEC) = 0\n"
UNMAP = "munmap(0x8000, 4096) = 0\n"
JIT = EXEC + OPEN + 'read(3, "print(42)", 9) = 9\n' + MAP + PROTECT + UNMAP + OUTPUT


class RuntimeProbeTests(unittest.TestCase):
    def test_default_run_has_the_same_syscall_contract_as_explicit_jx(self):
        self.assertEqual(check_trace("default-run", [PROGRAM, THREAD]),
                         check_trace("jx-run", [PROGRAM, THREAD]))
        for unexpected in (OPEN, EXEC):
            with self.subTest(call=unexpected), self.assertRaises(ValueError):
                check_trace("default-run", [PROGRAM, unexpected + THREAD])

    def test_collects_threads_and_accepts_a_lost_wait_race(self):
        counts = check_trace("jx-run", [PROGRAM, THREAD])
        self.assertEqual(counts["clone"], 1)
        self.assertEqual(counts["exit"], 2)

    def test_rejects_unexpected_calls_even_in_child_or_on_failure(self):
        for extra in (OPEN, 'open("main.jx", O_RDONLY) = -1 ENOENT (No such file)\n',
                      EXEC, 'write(3, "x", 1) = 1\n', "unparsed trace\n"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                check_trace("jx-run", [PROGRAM, extra + THREAD])

    def test_requires_successful_calls_with_the_right_contract(self):
        for old, new in ((EXEC, ""), (MAP, ""), ("CLOCK_MONOTONIC", "CLOCK_REALTIME"),
                         ("CLONE_THREAD", "CLONE_FILES"), ("= 123", "= -1 EAGAIN"),
                         ("= 0x9000", "= -1 ENOMEM")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_trace("jx-run", [PROGRAM.replace(old, new), THREAD])
        with self.assertRaises(ValueError):
            check_trace("jx-run", [PROGRAM, "exit(0) = ?\n"])
        with self.assertRaises(ValueError):
            check_trace("jx-run", [PROGRAM, THREAD.splitlines()[0]])

    def test_build_requires_source_sync_publication_and_cleanup_without_helpers(self):
        sync = "fsync(4) = 0\n"
        publish = 'linkat(AT_FDCWD, ".tmp", AT_FDCWD, "app", 0) = 0\n'
        cleanup = 'unlink(".tmp") = 0\n'
        build = (EXEC + OPEN + 'read(3, "x", 1) = 1\nwrite(4, "ELF", 3) = 3\n'
                 + sync + publish + cleanup + "exit_group(0) = ?\n")
        for phase in ("jx-build", "default-build"):
            self.assertEqual(check_trace(phase, [build])["linkat"], 1)
            for call in (OPEN, sync, publish, cleanup):
                with self.subTest(phase=phase, call=call), self.assertRaises(ValueError):
                    check_trace(phase, [build.replace(call, "")])
            with self.assertRaises(ValueError):
                check_trace(phase, [build, EXEC])

    def test_host_and_rust_workers_can_consult_cpu_limits_without_clock_syscall(self):
        child = "clone(flags=CLONE_VM|CLONE_THREAD) = 123\n"
        traced = EXEC + 'open("/proc/self/cgroup", O_RDONLY) = 3\n' + child + OUTPUT
        self.assertEqual(check_trace("rust-run", [traced, THREAD])["open"], 1)
        with self.assertRaises(ValueError):
            check_trace("vm", [traced, THREAD])
        vm = traced.replace(EXEC, EXEC + OPEN + 'read(3, "x", 1) = 1\n')
        self.assertEqual(check_trace("vm", [vm, THREAD])["clone"], 1)
        with self.assertRaises(ValueError):
            check_trace("vm", [vm.replace(child, "")])

    def test_jit_reads_source_and_reclaims_the_same_code_mapping(self):
        for call in (OPEN, 'open("main.jx", O_RDONLY) = 3\n'):
            counts = check_trace("jit", [JIT.replace(OPEN, call)])
            self.assertEqual(counts["mprotect"], 1)

    def test_jit_requires_ordered_permissions_and_matching_extents(self):
        for old, new in ((OPEN, ""), (PROTECT, PROTECT.replace("0x8000", "0x9000")),
                         (UNMAP, UNMAP.replace("4096", "8192")), (UNMAP, ""),
                         (PROTECT + UNMAP, UNMAP + PROTECT), (MAP + PROTECT, PROTECT + MAP),
                         (PROTECT, PROTECT.replace("= 0", "= -1 EACCES")),
                         (MAP, MAP.replace("PROT_WRITE", "PROT_WRITE|PROT_EXEC") + MAP)):
            with self.subTest(new=new), self.assertRaises(ValueError):
                check_trace("jit", [JIT.replace(old, new)])
