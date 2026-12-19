from io import BytesIO
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

import virt_probe as probe


READY = ([1], [], [])
EMPTY = [1] + [0] * (len(probe.FIELDS) - 1)


class VirtProbeTests(unittest.TestCase):
    def test_all_math_inputs_check_vm_output_and_return_value(self):
        lines = []
        for n in range(256):
            parity = "true false" if n % 2 == 0 else "false true"
            lines.append(f"{min(n, 40)} {max(n, 40)} {parity}\n{min(40, abs(40 - n))}\n")
        vm = SimpleNamespace(returncode=0, stderr=b"", stdout="".join(lines).encode())
        with TemporaryDirectory() as tmp, patch.object(probe, "run", return_value=(vm, 0)):
            steps = probe.math_inputs("jx", Path(tmp), "")
            self.assertEqual([value for value, _, _ in steps], list(range(256)))
            self.assertEqual(steps[41], (41, b"40 41 false true\n.\n", 1))
            for wrong in ["40 41 false true\n2\n", "40 41 true false\n1\n"]:
                lines[41] = wrong
                vm.stdout = "".join(lines).encode()
                with self.assertRaisesRegex(ValueError, "input 41"):
                    probe.math_inputs("jx", Path(tmp), "")

    def test_qmp_handles_asynchronous_reset_and_checks_xp_address_and_length(self):
        replies = [{"QMP": {}}, {"return": {}}, {"event": "RESET"}, {"return": {}},
                   {"return": "40100000: 0x00000002 0x0000002a\r\n"},
                   {"return": "40100004: 0x00000002\r\n"},
                   {"return": "40100000: 0x00000002\r\n"}]
        rx = BytesIO(b"".join(json.dumps(r).encode() + b"\n" for r in replies))
        tx = BytesIO()
        with patch.object(probe.select, "select", return_value=READY):
            monitor = probe.Monitor(tx, rx)
            monitor.command("system_reset")
            self.assertEqual(monitor.words(probe.RESULT, 2), [2, 42])
            for fault in ("address", "length"):
                with self.assertRaisesRegex(ValueError, fault):
                    monitor.words(probe.RESULT, 2)
        self.assertEqual([json.loads(line)["execute"] for line in tx.getvalue().splitlines()],
                         ["qmp_capabilities", "system_reset"] + ["human-monitor-command"] * 3)

    def run_cleanup(self, uart=b">22\n11\n!\n>11\n.\n", column=97, dirty=0xffffffff, zero=0, stale=0):
        board = SimpleNamespace(stdin=BytesIO(), stdout=BytesIO(uart))
        monitor = Mock()
        monitor.words.side_effect = [EMPTY, [3, 0, 1002, 1, column, 1, 40, 0, 0],
                                     [1, 0, stale, 0, 0, 0, 0, 0, 0], [2, 1, 0, 0, 0, 0, 40, 0, 3]]
        monitor.data_words.side_effect = [[40, 0], [dirty, 0xffffffff], [40, zero],
                                          [0xffffffff, 0xffffffff]]
        with patch.object(probe.select, "select", return_value=READY):
            boots = probe.exercise(board, monitor, probe.CASES[1][2][:2])
        self.assertEqual(monitor.command.call_args_list, [call("system_reset")])
        self.assertEqual(board.stdin.getvalue(), b"\0\3")
        self.assertEqual([b["mailbox"]["status"] for b in boots], [3, 2])

    def test_reset_requires_dirty_ram_correct_reinitialization_and_exact_cleanup_order(self):
        self.run_cleanup()
        for fault in [dict(column=1), dict(dirty=0), dict(zero=1), dict(stale=1002),
                      dict(uart=b">11\n22\n!\n"), dict(uart=b">22\n11\n11\n!\n")]:
            with self.subTest(fault=fault), self.assertRaises(ValueError):
                self.run_cleanup(**fault)

    def test_capacity_cases_require_physical_evidence(self):
        def exercise(name, memory):
            board = SimpleNamespace(stdin=BytesIO(), stdout=BytesIO(b">.\n"))

            def words(address, count):
                if address == probe.RESULT:
                    return [2, 512, 0, 0, 0, 0, 40, 0, 2] if board.stdin.tell() else EMPTY
                return memory[address]

            monitor = Mock()
            monitor.data_words.side_effect = [[40, 0], [0xffffffff] * 2]
            monitor.words.side_effect = words
            with patch.object(probe.select, "select", return_value=READY):
                return probe.exercise(board, monitor, [(2, b".\n", 512)], name)[0]

        stack = {probe.STACK_BASE: [0x1200, 0], 0x11fc: [0x94000001]}
        self.assertEqual(exercise("stack", stack)["stack_base_link"], 0x1200)
        stack[0x11fc] = [0]
        with self.assertRaisesRegex(ValueError, "BL instruction"):
            exercise("stack", stack)
        with self.assertRaisesRegex(ValueError, "stack base not reached"):
            exercise("stack", {probe.STACK_BASE: [0, 0]})
        with self.assertRaisesRegex(ValueError, "not cleared"):
            exercise("globals", {probe.LAST_CELL: [257, 1]})
        with self.assertRaisesRegex(ValueError, "wrong last module cell"):
            exercise("globals", {probe.LAST_CELL: [0, 0]})

    def test_timeout_reports_mailbox_status(self):
        monitor = Mock()
        monitor.words.return_value = [0]
        with patch.object(probe.select, "select", return_value=([], [], [])), \
                self.assertRaisesRegex(TimeoutError, "status=0"):
            probe.expect_uart(Mock(), monitor, b">")
