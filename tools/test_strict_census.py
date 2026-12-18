"""Strict backend census contracts for captured CLI test output."""
import unittest

import strict_census


RECORDS = (
    "strict-build both-accept sample",
    "strict-probe match sample",
    "strict-build both-reject sample",
    "strict-probe both-reject sample",
)


def cli_log(records):
    return """running 1 test
test sample ... ok

successes:

---- sample stdout ----
{}

successes:
    sample

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
""".format("\n".join(records))


class StrictCensusTests(unittest.TestCase):
    def test_counts_calls_including_repeats_and_builds_without_execution(self):
        log = cli_log(RECORDS + RECORDS[:2] + ("strict-build both-reject sample",))
        passed, counts = strict_census.check(log, required={"sample"})
        self.assertEqual(passed, {"sample"})
        self.assertEqual(counts, {
            "strict-probe": {"match": 2, "both-reject": 1},
            "strict-build": {"both-accept": 2, "both-reject": 2},
        })

    def test_positive_reference_cases_cannot_be_replaced_by_other_tests(self):
        for i in (0, 1):
            records = list(RECORDS)
            records[i] = records[i].replace("sample", "other")
            log = cli_log(records).replace("running 1 test", "running 2 tests\ntest other ... ok")
            log = log.replace("1 passed", "2 passed")
            strict_census.check(log)
            with self.subTest(probe=i), self.assertRaisesRegex(ValueError, "coverage: sample"):
                strict_census.check(log, required={"sample"})

    def test_requires_both_probes_and_each_expected_outcome(self):
        for missing in ("strict-probe", "strict-build", *RECORDS):
            records = [line for line in RECORDS if not line.startswith(missing)]
            with self.subTest(missing=missing), self.assertRaises(ValueError):
                strict_census.check(cli_log(records))

    def test_rejects_extra_one_sided_unknown_or_misplaced_outcomes(self):
        for probe, misplaced in (("strict-probe", "both-accept"), ("strict-build", "match")):
            for outcome in ("rust-only", "jx-only", "unknown", misplaced):
                with self.subTest(probe=probe, outcome=outcome), self.assertRaises(ValueError):
                    strict_census.check(cli_log(RECORDS + (f"{probe} {outcome} sample",)))

    def test_float_extensions_require_exact_rejections_and_vm_matches(self):
        records = []
        for case, probes in strict_census.FLOAT_CASES.items():
            records.append(f"strict-float match {case}")
            records.extend(f"{probe} jx-only {case}" for probe in probes)

        def log(extra):
            cases = list(strict_census.FLOAT_CASES) + [
                "machine::data::float_print_preserves_shortest_decimals_and_deferred_values"
            ]
            passed = "\n".join(f"test {case} ... ok" for case in cases)
            return cli_log(RECORDS + tuple(extra)).replace(
                "running 1 test", f"running 5 tests\n{passed}").replace("1 passed", "5 passed")

        _, counts = strict_census.check(log(records))
        self.assertEqual(counts["strict-build"]["jx-only"], 3)
        self.assertEqual(counts["strict-probe"]["jx-only"], 2)
        self.assertEqual(counts["strict-float"]["match"], 3)
        with self.assertRaises(ValueError):
            strict_census.check(log([]))
        for i, record in enumerate(records):
            for changed in (records + [record], records[:i] + records[i+1:]):
                with self.subTest(record=record), self.assertRaises(ValueError):
                    strict_census.check(log(changed))

    def test_objects_need_separate_vm_matches_even_in_float_cases(self):
        records = []
        cases = {"machine::objects::compound_write_captures_the_original_receiver_and_value_once"}
        for category, group in [("float", strict_census.FLOAT_CASES), ("object", strict_census.OBJECT_CASES)]:
            cases.update(group)
            for case, probes in group.items():
                records.append(f"strict-{category} match {case}")
                records.extend(f"{probe} jx-only {case}" for probe in probes)

        def log(extra):
            passed = "\n".join(f"test {case} ... ok" for case in sorted(cases))
            count = len(cases) + 1
            return cli_log(RECORDS + tuple(extra)).replace(
                "running 1 test", f"running {count} tests\n{passed}").replace("1 passed", f"{count} passed")

        _, counts = strict_census.check(log(records))
        self.assertEqual(counts["strict-object"]["match"], 5)
        self.assertEqual(counts["strict-build"]["jx-only"], 8)
        self.assertEqual(counts["strict-probe"]["jx-only"], 5)
        for i, record in enumerate(records):
            for changed in (records + [record], records[:i] + records[i+1:]):
                with self.subTest(record=record), self.assertRaises(ValueError):
                    strict_census.check(log(changed))

    def test_each_probe_must_name_a_passed_test(self):
        for extra in ("strict-probe match unrelated", "strict-build both-accept unrelated"):
            with self.subTest(extra=extra), self.assertRaises(ValueError):
                strict_census.check(cli_log(RECORDS + (extra,)))

    def test_requires_complete_unfiltered_successful_suite(self):
        log = cli_log(RECORDS)
        failed = log.replace("ok. 1 passed; 0 failed", "FAILED. 1 passed; 1 failed")
        for invalid in [
            log.split("test result:")[0],
            log.replace("1 passed", "2 passed"),
            log.replace("0 filtered", "1 filtered"),
            log.replace("0 ignored", "1 ignored"),
            failed,
            log + log,
            failed + log,
        ]:
            with self.subTest(log=invalid), self.assertRaises(ValueError):
                strict_census.check(invalid)
