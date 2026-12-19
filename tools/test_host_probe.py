"""Validate the worker lifecycle checks without depending on ptrace."""
import unittest

from host_probe import STACK, check_poll, check_stacks


def stack(addr, result):
    return [
        ("mmap", f"NULL, {STACK}, PROT_READ|PROT_WRITE, MAP_PRIVATE", addr),
        ("mprotect", f"{addr}, 4096, PROT_NONE", "0"),
        ("clone", f"child_stack={hex(int(addr, 16) + STACK - 64)}, flags=CLONE_THREAD", result),
    ]


def release(addr):
    return ("munmap", f"{addr}, {STACK}", "0")


class HostProbeTests(unittest.TestCase):
    def test_coroutine_poll_tracks_retries_and_cleanup_before_unwind(self):
        setup = [("poll", "NULL, 0, 0", "0"),
                 ("open", '"/proc/self/fd/3", O_RDONLY|O_NONBLOCK', "4"),
                 ("write", '1, "42", 2', "2")]
        poll = "[{fd=4, events=POLLIN}, {fd=-1}], 2, 250"
        error = ("poll", poll, "-1")
        timeout = ("poll", poll, "0")
        close = ("close", "4", "0")
        cleanup = ("write", '1, "finished", 8', "8")
        self.assertEqual(check_poll(setup + [error, timeout, cleanup, close], "EINTR"), 2)
        check_poll(setup + [timeout, cleanup, close], None)
        check_poll(setup + [error, close, cleanup], "EIO")
        for suffix in ([error, cleanup], [error, cleanup, close], [error, error, close, cleanup],
                       [error, close, close, cleanup]):
            with self.assertRaises(ValueError):
                check_poll(setup + suffix, "EIO")

    def test_join_or_failed_admission_reclaims_each_guarded_stack(self):
        for result, count in [("123", 2), ("-1", 1)]:
            calls = stack("0x100000", "122") + stack("0x400000", result)
            check_stacks(calls + [release("0x400000"), release("0x100000")], count)

    def test_rejects_missing_guards_wrong_counts_and_invalid_cleanup(self):
        calls = stack("0x100000", "122") + stack("0x400000", "-1")
        calls += [release("0x400000"), release("0x100000")]
        wrong_stack = calls.copy()
        wrong_stack[2] = ("clone", "child_stack=0x100080, flags=CLONE_THREAD", "122")
        for invalid in (wrong_stack, calls[:1] + calls[2:], calls[:-1], calls + [calls[-1]],
                        calls[:-1] + [release("0x700000")], calls[1:]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                check_stacks(invalid, 1)
        with self.assertRaises(ValueError):
            check_stacks(calls, 2)
