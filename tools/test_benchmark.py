"""Independent checks of the benchmark contracts, outside all timed regions."""

from collections import deque
import heapq
from itertools import accumulate, pairwise
from math import isqrt
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import unittest

import benchmark
import benchmark_partitions


def signed(word):
    return (word + 2**31) % 2**32 - 2**31


def digest(values):
    result = 0
    for value in values:
        result = (result * 31 + value) % 1000003
    return result


class WorkloadTests(unittest.TestCase):
    def expected(self, file):
        return next(c.expected for c in benchmark.CASES if c.source == 'bench/' + file)

    def test_manifest_and_public_report(self):
        cases = benchmark.CASES
        self.assertEqual(len(cases), 41)
        self.assertEqual(sum(c.aot for c in cases), 39)
        self.assertEqual(len({c.source for c in cases}), len(cases))
        for c in cases:
            self.assertTrue(c.features and c.expected.endswith('\n'))
            for file in [c.source, c.node or c.source, c.c_file]:
                self.assertTrue((benchmark.EXAMPLES / file).is_file(), file)
        # Render both AOT and non-AOT rows without running a compiler.
        report = dict.fromkeys(['jx', 'node', 'rustc', 'system', 'cpu'], 'test')
        report.update(runs=12, cc='cc test', c_flags=benchmark.C_FLAGS, cases=[])
        for c in cases:
            times = {'vm': 2, 'node': 1}
            if c.aot:
                times.update(aot_build=3, aot=1, aot_total=4)
            times.update(c_o2_build=4, c_o2=2, c_o2_total=6, c_o3_build=6, c_o3=0.5, c_o3_total=6.5)
            report['cases'].append({'label': c.label, 'median_ms': times,
                                    'aot_over_c': {'c_o2': 0.5, 'c_o3': 2} if c.aot else {}})
        rows = benchmark.markdown(report).splitlines()
        for c in cases:
            row, native = (r for r in rows if r.startswith(f'| {c.label} |'))
            self.assertEqual(row.count('—'), 0 if c.aot else 3)
            self.assertEqual(row.count('|'), 8)
            self.assertEqual(native.count('|'), 11)
            self.assertEqual(native.count('—'), 0 if c.aot else 3)
            if c.aot:
                self.assertIn('0.500× | 6.000 | 0.500 | 6.500 | 2.000×', native)

    def test_c_workloads_match_stdout_under_both_optimizations(self):
        cc = os.environ.get('CC', 'cc')
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'check'
            for case in benchmark.CASES:
                for flags in benchmark.C_FLAGS.values():
                    with self.subTest(case=case.source, flags=flags):
                        subprocess.run([cc, *flags, '-Wall', '-Wextra', '-Werror',
                                        benchmark.EXAMPLES / case.c_file, '-o', binary],
                                       check=True, timeout=60)
                        result = subprocess.run([binary], capture_output=True, check=True, timeout=10)
                        self.assertEqual(result.stderr, b'')
                        self.assertEqual(result.stdout, case.expected.encode())

    def test_mixed_ranges_are_separate_and_all_c_modes_match_the_oracle(self):
        case = benchmark_partitions
        self.assertNotIn('bench/partitions.jx', {c.source for c in benchmark.CASES})
        self.assertEqual(len(case.VARIANTS), 8)
        self.assertEqual(len(case.expected().splitlines()), 16)
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'partitions'
            for name, flags in case.VARIANTS.items():
                with self.subTest(name=name):
                    subprocess.run([os.environ.get('CC', 'cc'), *flags, '-Wall', '-Wextra', '-Werror',
                                    case.C_SOURCE, '-o', binary], check=True, timeout=60)
                    result = subprocess.run([binary], capture_output=True, check=True, timeout=10)
                    self.assertEqual(result.stderr, b'')
                    self.assertEqual(result.stdout, case.expected().encode())

    def test_native_c_comparison_is_opt_in_and_does_not_change_default_flags(self):
        case = benchmark_partitions
        native = case.variants(True)
        self.assertEqual(native.keys(), case.VARIANTS.keys())
        for name, flags in case.variants(False).items():
            self.assertNotIn('-march=native', flags)
            self.assertEqual(native[name], [*flags, '-march=native'])
        for flags in benchmark.C_FLAGS.values():
            self.assertNotIn('-march=native', flags)

    @unittest.skipUnless(platform.machine() == 'x86_64', 'AVX2 comparison is x86-64 only')
    def test_handwritten_avx2_checks_overflow_and_matches_mixed_ranges(self):
        case = benchmark_partitions
        with self.assertRaises(ValueError):
            case.variants(True, True)
        cc = os.environ.get('CC', 'cc')
        warnings = ['-Wall', '-Wextra', '-Werror']
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / 'avx2'
            oracle = Path(__file__).with_name('test_partitions_avx2.c')
            subprocess.run([cc, '-std=c11', '-O3', *warnings, oracle, '-o', binary],
                           timeout=60, check=True)
            result = subprocess.run([binary], timeout=10)
            if result.returncode == 77:
                self.skipTest('CPU does not support AVX2')
            result.check_returncode()
            for name, flags in case.variants(False, True).items():
                with self.subTest(name=name):
                    self.assertEqual(flags, [*case.VARIANTS[name], '-DJX_AVX2=1'])
                    subprocess.run([cc, *flags, *warnings, case.C_SOURCE, '-o', binary],
                                   timeout=60, check=True)
                    result = subprocess.run([binary], capture_output=True, check=True, timeout=10)
                    self.assertEqual(result.stderr, b'')
                    self.assertEqual(result.stdout, case.expected().encode())

    def test_heapsort_by_builtin_sort(self):
        seed = 17
        keys = []
        for _ in range(8192):
            seed = (seed * 25173 + 13849) % 65536
            keys.append(seed % 2047)
        keys.sort()
        self.assertEqual(self.expected('heapsort.jx'),
                         f'{keys[0]} {keys[4096]} {keys[-1]} {digest(keys)}\n')

    def test_graph_by_level_sets(self):
        n = 16384
        frontier = {0}
        distances = {}
        depth = 0
        while frontier:
            distances.update(dict.fromkeys(frontier, depth))
            frontier = {(a*u + b) % n for u in frontier for a, b in [(1, 1), (5, 17), (31, 7)]}
            frontier.difference_update(distances)
            depth += 1
        d = [distances[i] for i in range(n)]
        self.assertEqual(self.expected('bfs.jx'), f'{len(d)} {max(d)} {sum(d)} {digest(d)}\n')

    def test_knapsack_by_exact_weight_states(self):
        states = {0: 0}
        for i in range(128):
            w, v = 1 + (37*i + 9) % 97, 1 + (53*i + 11) % 211
            for weight, value in list(states.items()):
                if weight + w <= 1024:
                    states[weight + w] = max(states.get(weight + w, 0), value + v)
        best = list(accumulate((states.get(i, 0) for i in range(1025)), max))
        self.assertEqual(self.expected('knapsack.jx'),
                         f'{best[64]} {best[512]} {best[1024]} {digest(best)}\n')

    def test_matmul_by_transposed_columns(self):
        def rows(scale, bias, modulus):
            return [[((i*48 + j)*scale + bias) % modulus for j in range(48)] for i in range(48)]
        columns = list(zip(*rows(29, 5, 89)))
        cells = [sum(a*b for a, b in zip(row, col)) for row in rows(17, 3, 97) for col in columns]
        self.assertEqual(self.expected('matmul.jx'),
                         f'{sum(cells[::49])} {sum(cells)} {digest(cells)}\n')

    def test_lower_bound_by_closed_form_rank(self):
        queries = [(7919*i + 23) % 16384 - 1024 for i in range(16384)]
        hits = sum(0 <= q < 2048*7 and q % 7 == 0 for q in queries)
        ranks = [4 * max(0, min(2048, (q + 6) // 7)) for q in queries]
        self.assertEqual(self.expected('bisect.jx'), f'{hits} {sum(ranks)} {digest(ranks)}\n')

    def test_bitset_sieve_by_trial_division(self):
        primes = [n for n in range(2, 65536) if all(n % d for d in range(2, isqrt(n) + 1))]
        self.assertEqual(self.expected('sieve.jx'), f'{len(primes)} {sum(primes)} {digest(primes)}\n')

    def test_audit_by_closed_form_prefix(self):
        # Each complete period contributes the first 52 odd numbers.
        # Difference of prefixes gives any rotated interval without
        # materializing either stage of the JX computation.
        def prefix(length):
            periods, remainder = divmod(length, 61)
            return periods * 52**2 + max(0, remainder - 9)**2

        total = digest = 0
        for start in (0, 11, 22, 33):
            base = prefix(start)
            total += prefix(start + 4096) - base
            for end in range(start + 1, start + 4097):
                digest = (31 * digest + prefix(end) - base) % 1000003
        self.assertEqual(self.expected('audit.jx'), f'{total} {digest}\n')

    def test_waits_by_rotated_square_period(self):
        # Every channel visits the same 257 squared distances in a
        # different rotation. Results are read in D, A, B, C order.
        squares = [((i * 13) % 257 - 128) ** 2 for i in range(257)]
        frames = []
        for channel in (3, 0, 1, 2):
            start = channel * 79 * pow(13, -1, 257) % 257
            frames.extend((squares * 17)[start:start + 4096])
        digest = sum(v * pow(17, i, 1000003)
                     for i, v in enumerate(reversed(frames))) % 1000003
        self.assertEqual(self.expected('waits.jx'), f'{sum(frames)} {digest}\n')

    def test_kernels_by_sensor_residue_table(self):
        # Work in raw residues instead of invoking the three JX helpers.
        # Missing: r < 24. Dead band: |r - 515| < 20.
        table = [0 if r < 24 or 496 <= r <= 534 else min(1000, 3*abs(r-515) + 7)
                 for r in range(1009)]
        values = [table[(37*i + offset) % 1009]
                  for offset in (0, 83) for i in range(8192)]
        mod = 1000003
        digest = sum(v * pow(31, i, mod) for i, v in enumerate(reversed(values))) % mod
        self.assertEqual(self.expected('kernels.jx'),
                         f'{values.count(0)} {values.count(1000)} {sum(values)} {digest}\n')

    def test_deadline_by_periodic_prefixes(self):
        # Period 31 permits a closed-form prefix for every index. Neither
        # timer scheduling nor the number of polls is part of the answer.
        period = [(19*i + 7) % 31 for i in range(31)]
        cycle = sum(period)
        prefixes = [(n // 31) * cycle + sum(period[:n % 31])
                    for n in range(1, 8193)]
        projected = [2*period[i % 31] + 1 for i in range(8192)]
        values = prefixes + projected
        mod = 1000003
        digest = sum(v * pow(31, i, mod) for i, v in enumerate(reversed(values))) % mod
        self.assertEqual(self.expected('deadline.jx'), f'{sum(values)} {digest}\n')

    def test_parallel_by_independent_weighted_rows(self):
        # Compute each row by its mathematical definition, then weight
        # positions directly rather than folding a running hash.
        transforms = (lambda x: sorted((-250, x, 250))[1], lambda x: x**2,
                      lambda x: 13 + 7*x, abs)
        rows = [[f((37*i + 17*k) % 1009 - 504) for i in range(8192)]
                for k, f in enumerate(transforms)]
        total = sum(map(sum, rows))
        mod = 1000003
        digest = sum(x * pow(31, (3-k)*8192 + 8191-i, mod)
                     for k, row in enumerate(rows) for i, x in enumerate(row)) % mod
        self.assertEqual(self.expected('parallel.jx'), f'{total} {digest}\n')

    def test_workers_by_weighted_differences(self):
        # One input contributes to every remaining prefix of its row. Sum
        # the corresponding polynomial weights backwards, without scanning
        # the data in place or creating any threads or handles.
        mod = 1000003
        digest = total = 0
        power = 1
        for k in reversed(range(4)):
            weight = 0
            for i in reversed(range(8192)):
                weight = (weight + power) % mod
                power = power * 31 % mod
                delta = (i * 17 + k * 13) % 97 - 46
                total += delta
                digest = (digest + delta * weight) % mod
        self.assertEqual(self.expected('workers.jx'), f'{total} {digest}\n')

    def test_handoff_by_filtered_delivery_stream(self):
        # Each second packet eventually arrives. Skip cancelled first packets
        # and evaluate the digest as a polynomial over the filtered stream.
        batches, modulus = 8192, 1000003
        stream = [(17*n + 9) % 997 if k == 0 else (29*n + 5) % 991
                  for n in range(batches) for k in range(2) if k or n % 3]
        score = sum(v * pow(37, i, modulus) for i, v in enumerate(reversed(stream)))
        self.assertEqual(self.expected('handoff.jx'),
                         f'{len(stream)} {2*batches-len(stream)} {batches} {score % modulus}\n')

    def test_ownership_by_per_slot_prefix_sums(self):
        # Derive four independent histories, then weight each observation by
        # its position in the digest. No handles or handoffs in the oracle.
        steps, modulus = 16384, 1000003
        histories = [list(accumulate((13*n + 7) % 251 for n in range(i, steps, 4)))
                     for i in range(4)]
        digest = sum(score * pow(17, steps-1-4*k-i, modulus)
                     for i, history in enumerate(histories) for k, score in enumerate(history))
        final = ' '.join(str(history[-1]) for history in histories)
        self.assertEqual(self.expected('ownership.jx'), f'{steps} {final} {digest % modulus}\n')

    def test_resources_by_independent_column_checksums(self):
        # No mutable storage or lease model: weight each column separately.
        batches, modulus = 8192, 1000003
        def column(step, offset, period):
            return sum(((step*i + offset) % period) * pow(37, batches-1-i, modulus)
                       for i in range(batches))
        total = 3 * column(17, 5, 997) + 7 * column(31, 3, 991)
        self.assertEqual(self.expected('resources.jx'), f'{batches} {total % modulus}\n')

    def test_cleanup_by_restored_slot_order(self):
        # With LIFO cleanup the pool must start every batch as [3, 5, 7].
        batches, modulus = 16384, 1000003
        total = sum((7*n + 5 if n % 5 else 7 + n) * pow(31, batches-1-n, modulus)
                    for n in range(batches))
        self.assertEqual(self.expected('cleanup.jx'), f'3 3 5 7 {total % modulus}\n')

    def test_ranges_by_rotated_vectors(self):
        # No shared backing array: rotate an immutable snapshot each turn.
        current = (2, 3, 5, 7, 11, 13, 17, 19)
        totals = []
        for step in range(8192):
            previous = current
            neighbors = previous[1:] + previous[:1]
            current = tuple((3*x + y + step) % 65521 for x, y in zip(previous, neighbors))
            totals.append(sum(current))
        modulus = 1000003
        digest = sum(v * pow(31, i, modulus) for i, v in enumerate(reversed(totals)))
        answer = (current[0], current[-1], previous[0], previous[-1], digest % modulus)
        self.assertEqual(self.expected('ranges.jx'), ' '.join(map(str, answer)) + '\n')

    def test_dispatch_by_capped_demand_prefixes(self):
        # Reconstruct each bin independently, then group actual deliveries by port.
        n, modulus = 16384, 1000003
        remaining, shipped = [0] * n, [0] * n
        for bin_id, capacity in enumerate((12000, 16000, 20000, 24000)):
            times = range(bin_id, n, 4)
            demand = accumulate(1 + i % 9 for i in times)
            totals = [0] + [min(capacity, count) for count in demand]
            for i, (before, after) in zip(times, pairwise(totals)):
                remaining[i], shipped[i] = capacity - after, after - before
        ports, checksum = [], 0
        for east in (True, False):
            times = [i for i in range(n) if (i % 5 < 2) == east]
            totals = list(accumulate(shipped[i] for i in times))
            ports.append(totals[-1])
            for i, total in zip(times, totals):
                checksum += (remaining[i] + total) * pow(31, n - i - 1, modulus)
        self.assertEqual(sum(ports) + sum(remaining[-4:]), 72000)
        result = [*ports, *remaining[-4:], checksum % modulus]
        self.assertEqual(self.expected('dispatch/main.jx'), ' '.join(map(str, result)) + '\n')

    def test_readings_by_separate_meter_prefixes(self):
        n, modulus = 16384, 1000003
        final, checksum = [], 0
        for primary in (True, False):
            times = [i for i in range(n) if (i % 3 == 0) == primary]
            samples = [(17*i + 3) % 101 * (2*(i % 4) + 1) for i in times]
            for count, (i, total) in enumerate(zip(times, accumulate(samples)), 1):
                checksum += (count + total) * pow(31, n - 1 - i, modulus)
            final.extend([len(times), sum(samples)])
        final.append(checksum % modulus)
        self.assertEqual(self.expected('readings.jx'), ' '.join(map(str, final)) + '\n')

    def test_transfers_by_per_bin_prefix_sums(self):
        # Reconstruct each bin independently, rather than updating two
        # references in place. Check the sum for every transfer, not only at exit.
        pairs = [0] * 32768
        final = []
        for slot in range(8):
            balance = 100000
            for i in range(len(pairs)):
                debit = (5*i + 3) % 8
                credit = (5*i + 4 + i % 7) % 8
                if slot in (debit, credit):
                    balance += (1 + i % 13) * (1 if slot == credit else -1)
                    pairs[i] += balance
            final.append(balance)
        modulus = 1000003
        checksum = sum(v * pow(31, i, modulus) for i, v in enumerate(reversed(pairs))) % modulus
        self.assertEqual(sum(final), 800000)
        self.assertEqual(self.expected('loans.jx'),
                         f'{final[0]} {final[3]} {final[7]} {sum(final)} {checksum}\n')

    def test_inference_manifest(self):
        self.assertEqual(benchmark.CASES[14].source, 'bench/inference.jx')
        cases = {c.source: c for c in benchmark.CASES}
        for source in ('fib.jx', 'tail_loop.jx', 'bench/inference.jx'):
            with self.subTest(source=source):
                self.assertTrue(cases[source].aot)
                self.assertIsNone(cases[source].node)
        self.assertTrue((benchmark.EXAMPLES / 'node/inference.js').is_file())

    def test_inference_by_closed_form_and_modular_weights(self):
        scores, labels = [], []
        for n in range(8192):
            depth = n % 17
            weight = depth * (depth + 1) // 2  # No recursive calls in the reference.
            factor, extra, suffix = (1, 0, 'hot') if n % 5 in (0, 1) else (2, 1, 'ok')
            scores.append(n % 97 + factor * weight + extra)
            labels.append(f'job-{suffix}')
        # Expand the rolling checksum as a polynomial rather than updating it in place.
        terms = [score + len(label) for score, label in zip(scores, labels)]
        modulus = 1000003
        digest = sum(term * pow(31, k, modulus) for k, term in enumerate(reversed(terms))) % modulus
        self.assertEqual(self.expected('inference.jx'),
                         f'{sum(scores)} {sum(map(len, labels))} {digest} {labels[-1]}\n')

    def test_inventory_by_cumulative_deficit(self):
        # Track each stock bin independently. Unfilled demand is the largest
        # cumulative deficit so far; it is not backordered on restock.
        units = lost = revenue = digest = 0
        for i in range(8):
            supply = 3 + i
            demand = missed = sold = cents = 0
            for n in range((5 * (i - 3)) % 8, 16384, 8):
                supply += (4 * n + 1) % 13
                demand += 1 + (2 - n) % 12
                missed = max(missed, demand - supply)
                cents += (demand - missed - sold) * (9 + n % 7)
                sold = demand - missed
                digest += (supply + 5 * missed + cents) * pow(31, 16383 - n, 1000003)
            if i == 0:
                first_stock = supply - sold
            units += sold
            lost += missed
            revenue += cents
        self.assertEqual(self.expected('inventory.jx'),
                         f'{units} {lost} {revenue} {first_stock} {digest % 1000003}\n')

    def test_tariffs_manifest(self):
        case = benchmark.CASES[16]
        self.assertEqual(case.source, 'bench/tariffs.jx')
        self.assertEqual(case.node, 'node/tariffs.js')
        self.assertTrue(case.aot)

    def test_tariffs_by_prefix_prices(self):
        usage = [(n * 73 + 19) % 641 for n in range(65536)]
        peaks = [(n * 29 + 7) % (units + 1) for n, units in enumerate(usage)]
        bills = []
        # Build cumulative prices one kWh at a time, independently of the
        # timed programs' tier splits and inherited methods.
        for fee, rates, surcharge, credit in (
            (145, (11, 16, 23), 0, 0),
            (95, (11, 16, 23), 5, 0),
            (125, (9, 14, 21), 8, 4),
        ):
            prices = list(accumulate([rates[0]] * 128 + [rates[1]] * 192 + [rates[2]] * 320,
                                     initial=fee))
            bills.append([prices[u] + surcharge * p - credit * min(u - p, 96)
                          for u, p in zip(usage, peaks)])
        modulus = 1000003
        digest = sum((a + 3 * b + 7 * c) * pow(31, len(usage) - 1 - n, modulus)
                     for n, (a, b, c) in enumerate(zip(*bills))) % modulus
        totals = ' '.join(str(sum(plan)) for plan in bills)
        self.assertEqual(self.expected('tariffs.jx'), f'{totals} {max(bills[2])} {digest}\n')

    def test_meters_manifest(self):
        case = benchmark.CASES[17]
        self.assertEqual(case.source, 'bench/meters.jx')
        self.assertEqual(case.node, 'node/meters.js')
        self.assertTrue(case.aot)

    def test_meters_by_per_receiver_prefix_sums(self):
        rounds, modulus = 65536, 1000003
        streams = [[], [], []]
        for n in range(rounds):
            streams[(n + n % 5) % 3].append((n, 1 + (17*n + 11) % 97, 1 + (29*n + 7) % 89))
        totals, digest = [], 0
        # Compute each receiver's prefix sums independently, then weight each
        # pair by its original round to recover the rolling checksum.
        for start, convert, stream in zip(
            (3, 5, 7), (lambda x: x, lambda x: 3*x, lambda x: (x % 7)**2), streams
        ):
            states = list(accumulate((convert(x) for _, a, b in stream for x in (a, b)),
                                     initial=start))
            totals.append(states[-1])
            digest += sum((first + 3*second) * pow(31, rounds - 1 - n, modulus)
                          for (n, _, _), first, second in zip(stream, states[1::2], states[2::2]))
        probe = (3 + 11) + 3*(5 + 3*13) + 7*(7 + 3**2)
        output = ' '.join(map(str, (probe, *totals, digest % modulus)))
        self.assertEqual(self.expected('meters.jx'), output + '\n')

    def test_assembly_manifest(self):
        case = benchmark.CASES[18]
        self.assertEqual(case.source, 'bench/assembly.jx')
        self.assertEqual(case.node, 'node/assembly.js')
        self.assertTrue(case.aot)

    def test_assembly_by_matching_part_tokens(self):
        ticks, modulus = 16384, 1000003
        rows = []
        unfilled = digest = 0
        # Replay each line separately. Bounded queues hold interchangeable
        # parts; fill orders one kit at a time rather than clamping counts.
        for offset, capacity, seed in ((1, 19, 3), (0, 19, 3), (3, 23, 7), (2, 26, 5)):
            frames = deque([None] * seed, maxlen=capacity)
            covers = deque([None] * (seed + 2), maxlen=capacity + 4)
            total = 0
            for n in range(offset, ticks, 4):
                frames.extend([None] * ((13*n + 5) % 17))
                covers.extend([None] * ((7*n + 3) % 19))
                demand = 1 + (11*n + 1) % 15
                before = total
                for _ in range(demand):
                    if frames and covers:
                        frames.pop()
                        covers.pop()
                        total += 1
                    else:
                        unfilled += 1
                digest += (total + 3*(total - before)) * pow(31, ticks - 1 - n, modulus)
            rows.append(f'{total} {len(frames)} {len(covers)}')
        rows.append(f'{unfilled} {digest % modulus}')
        self.assertEqual(self.expected('assembly.jx'), '\n'.join(rows) + '\n')

    def test_fleet_manifest(self):
        case = benchmark.CASES[19]
        self.assertEqual(case.source, 'bench/fleet.jx')
        self.assertEqual(case.node, 'node/fleet.js')
        self.assertTrue(case.aot)

    def test_fleet_by_per_van_distance_prefixes(self):
        rounds, modulus = 20480, 1000003
        streams = [[] for _ in range(6)]
        for n in range(rounds):
            streams[(5*n + 2*(n % 11)) % 6].append(
                (n, 12 + (37*n + 9) % 72, 5 + (17*n + 3) % 40, 1 if n % 4 == 0 else 2 + n % 3)
            )

        rows = []
        cents = digest = 0
        # Work one van at a time with flat rates. The distance prefix crosses
        # an inspection boundary at each multiple, without mutable odometers.
        for stream, (interval, per_km, per_stop) in zip(streams, (
            (340, 22, 0), (390, 22, -18), (340, 27, -6),
            (420, 22, 0), (450, 27, -6), (340, 22, -18),
        )):
            distances = list(accumulate((km for _, km, _, _ in stream), initial=0))
            inspections = [km // interval for km in distances]
            crates = sum(load for _, _, load, _ in stream)
            stops_total = sum(stops for _, _, _, stops in stream)
            cents += (per_km * distances[-1] + 3 * crates + per_stop * stops_total
                      + 750 * inspections[-1])
            rows.append(f'{distances[-1]} {crates}')
            if len(rows) == 1:
                depot_remainder = distances[-1] % interval
            # Expand the rolling checksum with weights from the original dispatch order.
            for (n, km, load, stops), distance, (before, after) in zip(
                stream, distances[1:], pairwise(inspections)
            ):
                bill = per_km * km + 3 * load + per_stop * stops + 750 * (after - before)
                digest += (bill + distance) * pow(31, rounds - 1 - n, modulus)
        rows.append(f'{cents} {depot_remainder} {digest % modulus}')
        self.assertEqual(self.expected('fleet.jx'), '\n'.join(rows) + '\n')

    def test_ascii_manifest(self):
        case = benchmark.CASES[20]
        self.assertEqual(case.source, 'bench/ascii.jx')
        self.assertEqual(case.node, 'node/ascii.js')
        self.assertTrue(case.aot)

    def test_ascii_by_canonical_fields_and_absolute_differences(self):
        rounds, modulus = 8192, 1000003
        # Generate only valid records from the fixture rule, directly in canonical
        # form. No mixed-case strings or positional channel decoding are needed.
        rows = [('x-temp' if n % 3 == 0 else 'x-flow', (5*n + 3) % 8,
                 (37*n + 11) % 1009 - 504, (53*n + 23) % 997 - 498)
                for n in range(rounds) if n % 17]
        spans = [sum(abs(a - b) for _, c, a, b in rows if c % 2 == parity)
                 for parity in (0, 1)]
        readings = [value for _, _, a, b in rows for value in (a, b)]
        field_ids = {'x-temp': 116, 'x-flow': 102}
        digest = sum((17 * field_ids[field] + c + abs(a - b)) * pow(31, k, modulus)
                     for k, (field, c, a, b) in enumerate(reversed(rows))) % modulus
        field, c, _, _ = rows[-1]
        last = f'{field}:{"ABCDEFGH"[c]}'
        summary = (len(rows), rounds - len(rows), min(readings), max(readings), *spans, digest)
        self.assertEqual(self.expected('ascii.jx'), last + ' ' + ' '.join(map(str, summary)) + '\n')

    def test_packets_unsigned_reference(self):
        mask = 2**32 - 1
        word = 0x13579BDF
        count = balance = digest = 0
        for _ in range(65536):
            word ^= (word * 8192) & mask
            word ^= word // 131072
            word ^= (word * 32) & mask
            kind, payload = word // 2**30, word % 65536
            if kind == 0:
                continue
            if kind == 1:
                payload = payload // 256 * 256 + 15
            elif kind == 2:
                payload = payload // 16 * 16 + 15
            else:
                payload //= 8
            count += 1
            balance += (payload // 256 + 128) % 256 - 128
            digest = ((digest * 32 & mask) + digest // 2**27) ^ payload
        self.assertEqual(self.expected('packets.jx'),
                         f'{count} {balance} {signed(digest)} {signed(word)}\n')

    def test_labels_from_original_fields(self):
        names = ['杭州', 'München', '東京', 'Αθήνα']
        lengths = [0] * len(names)
        total = hits = 0
        for n in range(8192):
            slot = (1 - n) % 4
            city, code, tail = names[slot], str(n % 97), str(n)[0]
            lengths[slot] += len(code)
            hits += tail == '3'
            total += len(city) + len(code) + len(str(n)) + 2
        counts = ' '.join(map(str, lengths))
        self.assertEqual(self.expected('labels.jx'),
                         f'🏷 {city}-{code}-{tail} {total} {hits} {counts}\n')

    def test_telemetry_in_integer_eighths(self):
        ids = [i for i in range(20000) if i % 7]
        units = sum(((i * 37) % 1009 - 504) * (2 if i % 5 else 4) + i % 9 for i in ids)
        positive = str(units > 0).lower()
        self.assertEqual(self.expected('telemetry.jx'),
                         f'北站 true {len(ids)} {20000 - len(ids)} {units / 8} {positive} {ids[-1]}\n')

    def test_stencil_as_two_separable_passes(self):
        # The 3x3 kernel is the outer product of [1, 2, 1] with itself.
        def blur(lines):
            return [[row[i - 1] + 2 * row[i] + row[(i + 1) % len(row)]
                     for i in range(len(row))] for row in lines]

        grid = [[(31*x + 47*y + x*y) % 256 for x in range(24)] for y in range(24)]
        digest = 0
        for k in range(12):
            columns = blur(zip(*blur(grid)))
            grid = [[(v + 8) // 16 for v in row] for row in zip(*columns)]
            digest += sum(map(sum, grid)) * 17**k
        self.assertEqual(self.expected('stencil.jx'),
                         f'{digest % 1000003} {grid[0][0]} {grid[5][7]} {grid[-1][-1]} 0\n')

    def test_tree_by_heap_indices(self):
        # Aggregate bottom up, without object references or recursion.
        values = [i % 97 for i in range(4096)]

        def score():
            totals = values.copy()
            for i in range(2047, 0, -1):
                totals[i] += 3 * totals[2*i] + 5 * totals[2*i+1]
            return totals[1] % 1000003

        before = score()
        for i in range(0, 2048, 3):
            values[2048 + i] += i % 31
        self.assertEqual(self.expected('tree.jx'), f'2048 {before} {score()} true\n')

    def test_routes_by_adjacent_points(self):
        weights = [1, 9, 3, 4, 1, 2, 3, 4]
        scores, terms = [], []
        express = 0
        for r in range(512):
            points = [(0, 0)] + [((248*r + 31*i + i*i) % 97, (377*r + 47*i) % 89)
                                 for i in range(8)]
            scores.append(sum(w * (abs(x-a) + abs(y-b))
                              for w, ((a, b), (x, y)) in zip(weights, pairwise(points))))
            express += sum((points[i+1][0] + i) % 13 for i in (1, 3, 7))
            terms.append(scores[-1] + express)
        digest = sum(v * pow(37, k, 1000003) for k, v in enumerate(reversed(terms))) % 1000003
        self.assertEqual(self.expected('routes.jx'), f'{sum(scores)} {max(scores)} {express} {digest}\n')

    def test_schedule_by_priority_queue(self):
        # Independent of the linear search and class defaults in the timed programs.
        workers = [(0, i) for i in range(4)]
        late = backlog = 0
        log = []
        for n in range(16384):
            available, worker = heapq.heappop(workers)
            wait = max(0, available - n * 3)
            urgent = n % 11 == 0 or n % 13 == 0
            late += urgent and wait > 5
            backlog += wait
            cost = 6 + n % 7 if n % 11 == 0 else 3 + (17 * n) % 23
            end = n * 3 + wait + cost + (0 if urgent else n % 3)
            log.append(4 * end + worker)
            heapq.heappush(workers, (end, worker))
        digest = sum(v * pow(31, k, 1000003) for k, v in enumerate(reversed(log))) % 1000003
        times = ' '.join(str(t) for t, i in sorted(workers, key=lambda pair: pair[1]))
        self.assertEqual(self.expected('schedule.jx'), f'{late} {backlog} {digest} {times}\n')

    def test_orders_from_basket_totals(self):
        reads = quoted = gross = discount = freight = weight = 0
        due = {}
        for i in range(1, 10001):
            lines = 3 + i % 8 if i % 11 else 10
            units = [1 + (31*i + 17*j) % 9 for j in range(lines)]
            price = sum(u * (125 + (17*i + 73*j) % 1700) for j, u in enumerate(units))
            rebate = sum(units) * (0, 7, 13, 19, 19)[i % 5]
            net = price - rebate
            quoted += net
            reads += lines
            if i % 13:
                mass = sum(u * (2 + (13*i + 7*j) % 19) for j, u in enumerate(units))
                fee = 0 if net >= 55000 else (160, 210, 275, 340)[i % 4] + 12 * (mass // 32)
                gross += price
                discount += rebate
                freight += fee
                weight += mass
                reads += lines
                due[i] = net + fee
        checksum = sum((i + due[i]) * pow(31, k, 1000003)
                       for k, i in enumerate(reversed(due))) % 1000003
        self.assertEqual(self.expected('orders/main.jx'),
                         f'created 10000 shipped {len(due)} cancelled {10000-len(due)} line_reads {reads}\n'
                         f'quoted_net_cents {quoted}\n'
                         f'shipped_gross_cents {gross} discount_cents {discount} freight_cents {freight}\n'
                         f'shipped_weight_10g {weight} payable_cents {sum(due.values())} '
                         f'peak_cents {max(due.values())} checksum {checksum}\n')
