"""Checks for the v0.2.0 comparison, independent of local JX builds."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

from benchmark import CASES, EXAMPLES
import benchmark_regression as regression
from benchmark_scalar import reference


EXPECTED = {Path(c.source).stem: c.expected for c in CASES
            if c.source in ('bench/packets.jx', 'bench/sieve.jx')}
EXPECTED['scalar_control'] = reference()


class RegressionTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which('rustc'), 'rustc unavailable')
    def test_standalone_rust_workloads_match_oracles(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name, expected in EXPECTED.items():
                exe = Path(tmp) / name
                source = EXAMPLES / 'rust' / f'{name}.rs'
                subprocess.run(['rustc', '--edition=2021', '-C', 'opt-level=2', source, '-o', exe],
                               timeout=60, check=True)
                result = subprocess.run([exe], capture_output=True, timeout=10, check=True)
                self.assertEqual(result.stderr, b'')
                self.assertEqual(result.stdout, expected.encode(), name)

    def test_same_inputs_and_separate_build_run_and_memory_samples(self):
        tools = dict(baseline='old', candidate='new', node='node', c='cc', rust='rustc')
        cases = {Path(c.source).stem: c for c in regression.workloads()}
        self.assertEqual(cases.keys(), EXPECTED.keys())
        for name, case in cases.items():
            with self.subTest(name=name), tempfile.TemporaryDirectory() as tmp:
                directory = Path(tmp)
                source = EXAMPLES / 'bench' / f'{name}.jx'
                node = source if name == 'packets' else EXAMPLES / 'node' / f'{name}.js'

                def execute(command, expected):
                    if '-o' in command:
                        self.assertEqual(expected, '')
                        command[-1].touch(exist_ok=False)
                        return 2 if command[0] == 'new' else 1
                    self.assertEqual(expected, EXPECTED[name])
                    return 1 if command[0] in ('new', directory / 'candidate_elf') else 2

                with patch('benchmark.timed', side_effect=execute) as timed, \
                        patch.object(regression, 'peak_rss', side_effect=execute) as rss, \
                        patch.object(regression, 'check_elf', return_value=True):
                    row = regression.measure_case(case, tools, 2, directory)
                commands = [c.args[0] for c in rss.call_args_list]
                self.assertEqual(len(commands), 11)  # Seven runs and four fresh builds.
                self.assertCountEqual(timed.call_args_list, rss.call_args_list * 3)  # Includes warmup.
                self.assertIn(['node', node], commands)
                for compiler, output in [('old', 'baseline_elf'), ('new', 'candidate_elf')]:
                    self.assertIn([compiler, 'run', source], commands)
                    self.assertIn([compiler, 'build', source, '-o', directory / output], commands)
                for tool, suffix in [('c', 'c'), ('rust', 'rs')]:
                    build = next(c for c in commands if c[0] == tools[tool])
                    self.assertIn(EXAMPLES / tool / f'{name}.{suffix}', build)
                self.assertEqual(row['candidate_over_baseline'],
                                 dict(elf=0.5, elf_build=2, elf_total=1, vm=0.5))
                self.assertEqual(row['samples_ms']['candidate_elf_total'], [3, 3])
                self.assertNotIn('node_build', row['median_ms'])
                self.assertNotIn('candidate_elf_total', row['peak_rss_kib'])

    def test_rss_zero_is_missing_and_output_must_still_match(self):
        readings = iter(['123', '0', '123'])

        def run(command, **kwargs):
            Path(command[command.index('-o') + 1]).write_text(next(readings) + '\n')
            return subprocess.CompletedProcess(command, 0, b'42\n', b'')

        with patch.object(subprocess, 'run', side_effect=run):
            self.assertEqual(regression.peak_rss(['example'], '42\n'), 123)
            self.assertIsNone(regression.peak_rss(['example'], '42\n'))
            with self.assertRaises(RuntimeError):
                regression.peak_rss(['example'], 'wrong\n')

    @patch('benchmark_regression.platform.system', return_value='Linux')
    @patch('benchmark_regression.platform.machine', return_value='x86_64')
    @patch('benchmark_regression.shutil.which', return_value='tool')
    @patch('benchmark_regression.subprocess.check_output', return_value='jx 0.2.0\n')
    @patch('benchmark_regression.os.sched_getaffinity', side_effect=[{4, 7}, {4}], create=True)
    @patch('benchmark_regression.os.sched_setaffinity', create=True)
    def test_measurement_failure_restores_cpu_mask(self, bind, *_):
        with patch.object(regression, 'measure_case', side_effect=RuntimeError('wrong output')):
            with self.assertRaisesRegex(RuntimeError, 'wrong output'):
                regression.benchmark(Path(__file__), Path(regression.__file__), 1)
        self.assertEqual(bind.call_args_list, [call(0, {4}), call(0, {4, 7})])

    @patch('benchmark_regression.platform.system', return_value='Linux')
    @patch('benchmark_regression.platform.machine', return_value='x86_64')
    def test_candidate_cannot_be_its_own_baseline(self, *_):
        with self.assertRaisesRegex(ValueError, 'same file'):
            regression.benchmark(Path(__file__), Path(__file__), 1)
