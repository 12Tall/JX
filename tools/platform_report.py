"""Turn a target probe report into the pm-platform-report/v1 summary that CI uploads.

The Windows, AArch64 and virt probes stop at the first mismatch and only write a report when
every case matched, so each case they list becomes "passed" unless it names another status.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re

FORMAT = "pm-platform-report/v1"
TARGET = re.compile(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
SHA = re.compile(r"^[0-9a-f]{40}$")


def check(condition, message):
    if not condition:
        raise ValueError(message)


def cases(probe):
    rows = probe.get("cases")
    if isinstance(rows, dict):
        names = list(rows)
        statuses = ["passed"] * len(names)
    else:
        check(isinstance(rows, list), "probe report has no cases")
        check(all(isinstance(row, dict) and isinstance(row.get("name"), str) for row in rows),
              "every probe case needs a name")
        names = [row["name"] for row in rows]
        statuses = ["passed" if row.get("status", "match") == "match" else "failed" for row in rows]
    check(names, "probe report has no cases")
    check(all(names) and len(set(names)) == len(names), "probe case names must be unique and non-empty")
    return [dict(name=name, status=status) for name, status in zip(names, statuses)]


def summarize(target, sha, probe_path):
    check(TARGET.fullmatch(target), f"invalid target {target!r}")
    check(SHA.fullmatch(sha or ""), "a 40-digit lowercase commit SHA is required")
    raw = probe_path.read_bytes()
    probe = json.loads(raw)
    check(isinstance(probe, dict), "probe report must be a JSON object")
    return dict(format=FORMAT, target=target, sha=sha, cases=cases(probe),
                evidence=dict(file=probe_path.name, sha256=hashlib.sha256(raw).hexdigest()))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--probe", required=True, type=Path, help="JSON written by a target probe")
    parser.add_argument("--sha", default=os.environ.get("GITHUB_SHA"), help="default: $GITHUB_SHA")
    parser.add_argument("--out", required=True, type=Path, help="new summary file")
    args = parser.parse_args()
    try:
        report = summarize(args.target, args.sha, args.probe)
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError) as error:
        parser.exit(1, f"platform report failed: {error}\n")
    print(args.target, len(report["cases"]), "cases")


if __name__ == "__main__":
    main()
