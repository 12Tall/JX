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
OBJECT_CASES = {
    "concise::expression_bodies_keep_vm_dynamic_and_strict_build_checks": ("strict-build", "strict-probe"),
    "control::dynamic_objects_and_structs_share_identity_across_switch_and_destructuring": ("strict-build", "strict-probe"),
    "dynamic_object_literals_share_nested_references_and_allow_new_properties": ("strict-build",),
    "inference::strict_inference_rejects_unresolved_and_conflicting_signatures": ("strict-build", "strict-probe"),
    "module_diamond_shares_dynamic_objects_and_live_bindings": ("strict-build",),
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
    extensions = Counter()
    for line in log.splitlines():
        probe, _, rest = line.partition(" ")
        if probe not in OUTCOMES and probe not in ("strict-float", "strict-object"):
            continue
        outcome, _, case = rest.partition(" ")
        if case not in passed:
            raise ValueError(f"probe has no corresponding passed test: {line}")
        if probe in ("strict-float", "strict-object") or outcome == "jx-only":
            extensions[probe, outcome, case] += 1
        elif outcome not in OUTCOMES[probe]:
            mismatches.append(line)
        else:
            # A single test can compile and run multiple distinct programs.
            counts[probe][outcome] += 1
            if outcome in ("match", "both-accept"):
                accepted[probe].add(case)
    if mismatches:
        raise ValueError("unexpected strict AOT outcomes:\n" + "\n".join(mismatches))
    # Older complete logs predate the float printer or dynamic objects.
    # A case can exercise both kinds, so count each program separately.
    groups = {}
    if extensions or "machine::data::float_print_preserves_shortest_decimals_and_deferred_values" in passed:
        groups["strict-float"] = FLOAT_CASES
    if "machine::objects::compound_write_captures_the_original_receiver_and_value_once" in passed:
        groups["strict-object"] = OBJECT_CASES
    expected = Counter()
    for category, cases in groups.items():
        for case, probes in cases.items():
            expected[category, "match", case] += 1
            for probe in probes:
                expected[probe, "jx-only", case] += 1
    if extensions != expected:
        raise ValueError(f"unexpected extension coverage: extra {extensions - expected}, missing {expected - extensions}")
    for (probe, outcome, _), count in extensions.items():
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
