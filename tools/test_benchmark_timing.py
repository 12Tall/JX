import statistics
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import benchmark


class BenchmarkTests(unittest.TestCase):
    def test_wrong_output_or_nonzero_exit_stops_the_comparison(self):
        for script in ["print('wrong')", "print(42); exit(1)"]:
            with self.assertRaises(RuntimeError):
                benchmark.timed([sys.executable, "-c", script], "42\n")

    def test_aot_pairs_each_fresh_build_with_its_first_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "answer"
            build = ["jx", "build", "answer.jx", "-o", output]
            # Deliberately make the median of sums differ from the sum of medians.
            times = iter([99, 99, 1, 5, 2, 1, 8, 2])

            def timed(command, expected):
                if command == build:
                    self.assertEqual(expected, "")
                    output.touch(exist_ok=False)
                else:
                    self.assertEqual(command, [output])
                    self.assertEqual(expected, "JX 42\n")
                    self.assertTrue(output.is_file())
                return next(times)

            with patch("benchmark.timed", side_effect=timed):
                result = benchmark.sample({"aot": [output]}, "JX 42\n", 3, {"aot": build})
            self.assertEqual(result["aot_build"], [1, 2, 8])
            self.assertEqual(result["aot"], [5, 1, 2])
            self.assertEqual(result["aot_total"], [6, 3, 10])
            self.assertEqual(statistics.median(result["aot_total"]), 6)

    def test_compiled_runs_rotate_as_pairs_without_reusing_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            outputs = {k: Path(tmp) / k for k in ('aot', 'c_o2', 'c_o3')}
            commands = {k: [v] for k, v in outputs.items()}
            builds = {k: ['build', v] for k, v in outputs.items()}
            order = []

            def timed(command, expected):
                path = command[-1]
                if command[0] == 'build':
                    self.assertEqual(expected, '')
                    path.touch(exist_ok=False)
                    order.append(path.name)
                    return len(order)
                self.assertEqual(expected, 'ok\n')
                self.assertTrue(path.exists())
                self.assertEqual(order[-1], path.name)
                return 10

            with patch('benchmark.timed', side_effect=timed):
                samples = benchmark.sample(commands, 'ok\n', 3, builds)
            self.assertEqual(samples['c_o2_build'], [5, 7, 12])
            self.assertEqual(samples['c_o3_total'], [16, 18, 20])
            self.assertEqual(samples['aot_total'], [14, 19, 21])

    def test_warmup_is_discarded_and_order_rotates(self):
        with patch("benchmark.timed", side_effect=[99, 99, 1, 2, 3, 4]) as run:
            times = benchmark.sample({"vm": ["jx"], "node": ["node"]}, "ok\n", 2, {})
        self.assertEqual(times, {"vm": [1, 4], "node": [2, 3]})
        self.assertEqual([call.args[0][0] for call in run.call_args_list],
                         ["jx", "node", "jx", "node", "node", "jx"])
