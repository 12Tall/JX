from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import benchmark_calls as calls


class CallBenchmarkTests(unittest.TestCase):
    @patch('benchmark_calls.checked_run')
    def test_alternating_order_keeps_pairs_together_after_warmup(self, run):
        paths = dict(old=Path('old'), new=Path('new'))
        run.side_effect = [99] * (2 * calls.WARMUP_PAIRS) + [4, 3, 6, 7]
        times = calls.measure(paths, b'42\n', 2)
        self.assertEqual(times, dict(old=[4, 7], new=[3, 6]))
        order = [call.args[0][0].name for call in run.call_args_list]
        self.assertEqual(order, ['old', 'new', 'new', 'old'] * 3)

    @patch('benchmark_calls.run')
    def test_invalid_output_aborts_even_during_warmup(self, run):
        for status, stdout, stderr in [(1, b'42\n', b''), (0, b'42', b''), (0, b'42\n', b'error')]:
            run.return_value = subprocess.CompletedProcess([], status, stdout, stderr), 10
            with self.assertRaises(RuntimeError):
                calls.measure(dict(old=Path('old'), new=Path('new')), b'42\n', 1)
