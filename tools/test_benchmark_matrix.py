"""Range benchmark contracts independent of the runner's CPU topology."""

from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import benchmark_matrix as matrix
import benchmark_partitions as partitions


class MatrixTests(unittest.TestCase):
    def test_sizes_and_modes_are_distinct_and_affinity_is_restored(self):
        affinity = {3, 8, 10}
        changes = []

        def bind(pid, mask):
            nonlocal affinity
            self.assertEqual(pid, 0)
            changes.append(mask)
            affinity = set(mask)

        def measure(runs, *, size, c_native, c_avx2):
            self.assertEqual(runs, 3)
            self.assertFalse(c_native and c_avx2)
            return (sorted(affinity), size, c_native, c_avx2)

        with patch.object(matrix.os, 'sched_getaffinity', side_effect=lambda _: affinity), \
                patch.object(matrix.os, 'sched_setaffinity', side_effect=bind), \
                patch.object(matrix, 'avx2_available', return_value=True), \
                patch.object(partitions, 'benchmark', side_effect=measure):
            result = matrix.benchmark(3)
        self.assertEqual(result['skipped'], [])
        self.assertEqual(changes, [{3}, {3, 8, 10}, {3, 8, 10}])
        profiles = [(n, False, False) for n in (31, 4097, 65536, 262144)]
        profiles += [(262144, True, False), (262144, False, True)]
        self.assertEqual(result['cases'], [(cpus, *p) for cpus in ([3], [3, 8, 10]) for p in profiles])

    def test_single_cpu_and_unsupported_avx2_are_not_mislabeled(self):
        with patch.object(matrix.os, 'sched_getaffinity', return_value={7}), \
                patch.object(matrix.os, 'sched_setaffinity'), \
                patch.object(matrix, 'avx2_available', return_value=False), \
                patch.object(partitions, 'benchmark') as measure:
            report = matrix.benchmark(1)
        self.assertEqual(len(report['cases']), 5)
        self.assertEqual(len(report['skipped']), 2)
        for call in measure.call_args_list:
            self.assertFalse(call.kwargs['c_avx2'])

    def test_wrong_output_fails_and_restores_original_mask(self):
        with patch.object(matrix.os, 'sched_getaffinity', side_effect=[{4, 7}, {4}]), \
                patch.object(matrix.os, 'sched_setaffinity') as bind, \
                patch.object(matrix, 'avx2_available', return_value=True), \
                patch.object(partitions, 'benchmark', side_effect=RuntimeError('wrong output')):
            with self.assertRaisesRegex(RuntimeError, 'wrong output'):
                matrix.benchmark(1)
        bind.assert_called_with(0, {4, 7})

    def test_only_explicit_unsupported_probe_may_skip(self):
        for code in (0, 1, 77):
            with patch.object(subprocess, 'run', side_effect=[None, subprocess.CompletedProcess([], code)]):
                if code == 1:
                    with self.assertRaises(subprocess.CalledProcessError):
                        matrix.avx2_available()
                else:
                    self.assertEqual(matrix.avx2_available(), code == 0)

    def test_size_boundaries_and_midpoint_on_odd_ranges(self):
        for size in (1, 262145):
            with self.assertRaises(ValueError):
                partitions.benchmark(1, size=size)
        with self.assertRaises(ValueError):
            partitions.benchmark(1, size=4097, c_avx2=True)
        with tempfile.TemporaryDirectory() as tmp:
            for n in (2, 31, 4097):
                source = partitions.sized_source(Path(tmp), n)
                self.assertIn(f'const n = {n}\n', source.read_text())
                self.assertNotEqual(source, partitions.SOURCE)
                # Direct array simulation, not the closed-form reference.
                quarters = [[7 + i] + [0] * (n - 2) + [3 - i] for i in range(4)]
                expected = []
                for batch in range(16):
                    dst = 2 * (batch % 2)
                    for i, delta in enumerate((3, -2)):
                        quarters[dst+i] = [x + delta for x in quarters[dst+i]]
                    row = [quarters[dst][0], quarters[dst+1][-1]]
                    for read in quarters[2-dst:4-dst]:
                        row.extend((sum(read[:n//2]), sum(read)))
                    expected.append(' '.join(map(str, row)))
                self.assertEqual(partitions.expected(n).splitlines(), expected)

    def test_summary_uses_staged_reuse_not_direct_or_sum_of_medians(self):
        case = {'cpus': [1, 2], 'range_size': 31, 'c_isa': 'default',
                'median_ms': {'aot_build': 10, 'aot': 2, 'aot_total': 13,
                              'c_o3_staged_reuse_build': 3, 'c_o3_staged_reuse': 4,
                              'c_o3_staged_reuse_total': 8},
                'aot_over_c': {'c_o3_staged_reuse': 0.5}}
        text = matrix.markdown({'runs': 3, 'skipped': ['skip reason'], 'cases': [case]})
        self.assertIn('| 2 | 31 | default | 10.000 | 2.000 | 13.000 | 3.000 | 4.000 | 8.000 | 0.500× |', text)
        self.assertIn('skip reason', text)
