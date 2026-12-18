"""Check the sieve probe's independent oracles and measurement boundaries."""
from math import isqrt
from pathlib import Path
import tempfile
import unittest
from unittest.mock import call, patch

from benchmark import EXAMPLES
import vm_probe


class VmProbeTests(unittest.TestCase):
    def test_loop_controls_against_trial_division(self):
        cases = {k: (source, expected) for k, source, expected in vm_probe.workloads()}
        self.assertEqual(cases['full'][0], (EXAMPLES / 'bench/sieve.jx').read_text())
        self.assertEqual(cases['startup'][1], '0 0 0\n')
        numbers = range(2, 65536)
        primes = [n for n in numbers if all(n % d for d in range(2, isqrt(n) + 1))]
        for name, values in [('scan', numbers), ('full', primes)]:
            checksum = 0
            for n in values:
                checksum = (checksum * 31 + n) % 1000003
            self.assertEqual(cases[name][1], f'{len(values)} {sum(values)} {checksum}\n')
        composite = set(numbers) - set(primes)
        words = []
        for start in [0, 32768, 65504]:
            word = sum(1 << bit for bit in range(32) if start + bit in composite)
            words.append(word if word < 2**31 else word - 2**32)
        self.assertEqual(cases['mark'][1], ' '.join(map(str, words)) + '\n')

    def test_bad_inputs_fail_before_sampling(self):
        path = Path(__file__)
        with self.assertRaisesRegex(ValueError, 'positive'):
            vm_probe.probe(path, path, path, 0)
        with self.assertRaisesRegex(ValueError, 'separate'):
            vm_probe.probe(path, path, path, 1)
        for source in ('', 'n n'):
            with self.assertRaisesRegex(ValueError, 'unexpected sieve'):
                vm_probe.replace_once(source, 'n', 'x')

    @patch('vm_probe.subprocess.check_output', return_value='jx 0.2.0\n')
    @patch('vm_probe.os.sched_getaffinity', side_effect=[{2, 3}, {2}], create=True)
    @patch('vm_probe.os.sched_setaffinity', create=True)
    def test_output_mismatch_restores_affinity(self, bind, *_):
        with tempfile.TemporaryDirectory() as tmp:
            paths = [Path(tmp) / str(i) for i in range(3)]
            for path in paths:
                path.touch()
            with patch('benchmark.timed', side_effect=RuntimeError('bad output')):
                with self.assertRaisesRegex(RuntimeError, 'bad output'):
                    vm_probe.probe(*paths, 1)
        self.assertEqual(bind.call_args_list, [call(0, {2}), call(0, {2, 3})])


if __name__ == '__main__':
    unittest.main()
