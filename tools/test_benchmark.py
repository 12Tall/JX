"""Independent checks of the benchmark contracts, outside all timed regions."""

from collections import deque
import heapq
from itertools import accumulate, pairwise
import unittest

import benchmark


def signed(word):
    return (word + 2**31) % 2**32 - 2**31


class WorkloadTests(unittest.TestCase):
    def expected(self, file):
        return next(c.expected for c in benchmark.CASES if c.source == 'bench/' + file)

    def test_manifest_and_public_report(self):
        cases = benchmark.CASES
        self.assertEqual(len(cases), 20)
        self.assertEqual(len({c.source for c in cases}), len(cases))
        for c in cases:
            self.assertTrue(c.features and c.expected.endswith('\n'))
            for file in [c.source, c.node or c.source]:
                self.assertTrue((benchmark.EXAMPLES / file).is_file(), file)
        # Render both AOT and non-AOT rows without running a compiler.
        report = dict.fromkeys(['jx', 'node', 'rustc', 'system', 'cpu'], 'test')
        report.update(runs=12, cases=[])
        for c in cases:
            times = {'vm': 2, 'node': 1}
            if c.aot:
                times.update(aot_build=3, aot=1, aot_total=4)
            report['cases'].append({'label': c.label, 'median_ms': times})
        rows = benchmark.markdown(report).splitlines()
        for c in cases:
            row, = (r for r in rows if r.startswith(f'| {c.label} |'))
            self.assertEqual(row.count('—'), 0 if c.aot else 3)
            self.assertEqual(row.count('|'), 8)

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
