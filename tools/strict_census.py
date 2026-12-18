"""Check the two overlapping JX_STRICT_PROBE reports from a full CLI run."""

import argparse
from collections import Counter
import json
from pathlib import Path
import tomllib

from release import ROOT, passed_tests


OUTCOMES = {
    "strict-probe": ("match", "both-reject"),
    "strict-build": ("both-accept", "both-reject"),
}
# Each explicitly tested Rust rejection needs one VM/ELF output check
# and exactly the listed JX-only records. Never exempt a whole test by name:
# each of these also compiles other programs.
FLOAT_CASES = {
    "inference::one_body_specializes_by_call_not_first_value": ("strict-build", "strict-probe"),
    "inference::strict_inference_rejects_unresolved_and_conflicting_signatures": ("strict-build", "strict-probe"),
    "strict_aot_checks_all_modules_before_publishing": ("strict-build",),
}
# These small regressions must keep exercising both reference paths.
# The large programs run only under the VM and independent ELF.
REFERENCE_CASES = {
    "machine::data::reused_slots_preserve_loop_values_and_deferred_arguments",
    "machine::data::staged_records_preserve_aliases_and_owned_fields_across_slot_reuse",
    "machine::data::staged_records_keep_the_outer_owner_alive_during_error_cleanup",
    "machine::data::staged_nested_rows_keep_aliases_across_inner_batches",
}


def check(log: str, *, required=()):
    if sum(line.startswith("test result:") for line in log.splitlines()) != 1:
        raise ValueError("expected one complete CLI test run")
    passed = passed_tests(log)
    counts = {probe: Counter() for probe in OUTCOMES}
    accepted = {probe: set() for probe in OUTCOMES}
    mismatches = []
    floats = Counter()
    for line in log.splitlines():
        probe, _, rest = line.partition(" ")
        if probe not in OUTCOMES and probe != "strict-float":
            continue
        outcome, _, case = rest.partition(" ")
        if case not in passed:
            raise ValueError(f"probe has no corresponding passed test: {line}")
        if probe == "strict-float" or outcome == "jx-only":
            floats[probe, outcome, case] += 1
        elif outcome not in OUTCOMES[probe]:
            mismatches.append(line)
        else:
            # A single test can compile and run multiple distinct programs.
            counts[probe][outcome] += 1
            if outcome in ("match", "both-accept"):
                accepted[probe].add(case)
    if mismatches:
        raise ValueError("unexpected strict AOT outcomes:\n" + "\n".join(mismatches))
    # Historical P0 logs predate the independent float printer.
    if floats or "machine::data::float_print_preserves_shortest_decimals_and_deferred_values" in passed:
        expected = Counter()
        for case, probes in FLOAT_CASES.items():
            expected["strict-float", "match", case] += 1
            for probe in probes:
                expected[probe, "jx-only", case] += 1
        if floats != expected:
            raise ValueError(f"unexpected float coverage: extra {floats - expected}, missing {expected - floats}")
        for (probe, outcome, _), count in floats.items():
            counts.setdefault(probe, Counter())[outcome] += count
    for probe, outcomes in OUTCOMES.items():
        for outcome in outcomes:
            if not counts[probe][outcome]:
                raise ValueError(f"missing {probe} {outcome} coverage")
        missing = set(required) - accepted[probe]
        if missing:
            raise ValueError(f"missing {probe} coverage: " + ", ".join(sorted(missing)))
    return passed, counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    args = parser.parse_args()
    try:
        log = args.log.read_text(encoding="utf-8")
        passed, counts = check(log, required=REFERENCE_CASES)
        roadmap = tomllib.loads((ROOT / "docs/roadmap.toml").read_text(encoding="utf-8"))
        storage = roadmap["编译器生命周期与存储分配"]
        missing = storage.keys() - passed
        if missing:
            raise ValueError("missing storage regressions: " + ", ".join(sorted(missing)))
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(json.dumps({"cli": len(passed), "storage": len(storage), **counts}, sort_keys=True))


if __name__ == "__main__":
    main()
