from io import BytesIO
import json
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, call, patch

import virt_probe as probe


READY = ([1], [], [])


class VirtProbeTests(unittest.TestCase):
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

    def run_cleanup(self, uart=b">22\n11\n!\n>11\n.\n", column=97, dirty=0xffffffff, zero=0):
        board = SimpleNamespace(stdin=BytesIO(), stdout=BytesIO(uart))
        monitor = Mock()
        monitor.words.side_effect = [[1], [3, 0, 1002, 1, column, 1, 40, 0, 0],
                                     [1], [2, 1, 0, 0, 0, 0, 40, 0, 3]]
        monitor.data_words.side_effect = [[40, 0], [dirty, 0xffffffff], [40, zero],
                                          [0xffffffff, 0xffffffff]]
        with patch.object(probe.select, "select", return_value=READY):
            boots = probe.exercise(board, monitor, probe.CASES[1][2][:2])
        self.assertEqual(monitor.command.call_args_list, [call("system_reset")])
        self.assertEqual(board.stdin.getvalue(), b"\0\3")
        self.assertEqual([b["mailbox"]["status"] for b in boots], [3, 2])

    def test_reset_requires_dirty_ram_correct_reinitialization_and_exact_cleanup_order(self):
        self.run_cleanup()
        for fault in [dict(column=1), dict(dirty=0), dict(zero=1),
                      dict(uart=b">11\n22\n!\n"), dict(uart=b">22\n11\n11\n!\n")]:
            with self.subTest(fault=fault), self.assertRaises(ValueError):
                self.run_cleanup(**fault)

    def test_timeout_reports_mailbox_status(self):
        monitor = Mock()
        monitor.words.return_value = [0]
        with patch.object(probe.select, "select", return_value=([], [], [])), \
                self.assertRaisesRegex(TimeoutError, "status=0"):
            probe.expect_uart(Mock(), monitor, b">")
