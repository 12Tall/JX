import subprocess
import unittest
from unittest.mock import patch

import benchmark_scalar as scalar


class ScalarBenchmarkTests(unittest.TestCase):
    def test_closed_form_matches_iterated_recurrence(self):
        x, total = 1, 0
        for _ in range(32768):
            for _ in range(32):
                x = (3 * x + 1) % 32749
            total += x
        self.assertEqual(scalar.reference(), f'{total}\n')

    def test_invalid_limits_fail_before_builds(self):
        for runs, hot in [(0, 1), (2, 0), (1, scalar.CALLS + 1)]:
            with self.assertRaises(ValueError):
                scalar.benchmark(runs, hot)

    @patch('benchmark.subprocess.run')
    def test_fallback_in_timed_round_invalidates_the_sample(self, run):
        stats = b'jit: compiled=1 calls=32768\n'
        run.side_effect = [subprocess.CompletedProcess([], 0, b'42\n', stderr)
                           for stderr in (stats, b'jit: compiled=0 calls=0\n')]
        with self.assertRaisesRegex(RuntimeError, 'compiled=0'):
            scalar.sample({'jit': ['jx']}, '42\n', 1, {}, stderr_by_name={'jit': stats})
        self.assertEqual(run.call_count, 2)

    @patch('benchmark_scalar.subprocess.run')
    def test_rejects_vm_fallback_and_miscounted_calls(self, run):
        valid = 'jit: compiled=1 calls=32737 cold=31 declined=0 bytes=4096'
        run.return_value = subprocess.CompletedProcess([], 0, '42\n', valid)
        self.assertEqual(scalar.check_jit(['jx'], '42\n', 32), valid)
        for stats in ['jit: compiled=0 calls=0', valid.replace('32737', '32736'),
                      valid.replace('bytes=4096', 'bytes=0'), valid.replace('declined=0', 'declined=1')]:
            run.return_value.stderr = stats
            with self.assertRaises(RuntimeError):
                scalar.check_jit(['jx'], '42\n', 32)
