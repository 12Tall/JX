"""Measure build coverage of top-level examples without executing their products."""
import argparse
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

from selfhost import ROOT, require, run


def build(command, product):
    result = subprocess.run(command, cwd=ROOT, env={}, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=120)
    if result.returncode == 1 and result.stderr and not product.exists():
        return result.stderr.decode().strip().splitlines()[0]
    require(result.returncode == 0 and product.is_file() and product.stat().st_size,
            f"unexpected compiler result: {command} {result.returncode} {result.stderr[:300]!r}")
    return None


def coverage(seed, jxc, jxb):
    rows = {}
    for source in sorted((ROOT / "examples").glob("*.jx")):
        path = source.relative_to(ROOT)
        with TemporaryDirectory() as tmp:
            out = Path(tmp)
            run(ROOT, [seed, "check", path])
            failures = {}
            error = build([seed, "build", path, "-o", out / "app"], out / "app")
            if error:
                failures["seed"] = error
            for mode, flags in (("jxb", []), ("native", ["--native"])):
                obj = out / ("app.jxe" if flags else "app.jxb")
                error = build([jxc, path, obj, *flags], obj)
                if error:
                    failures[mode] = error
                else:
                    run(ROOT, [jxb, "link", obj, out / mode])
            rows[source.name] = failures
    require(rows, "no top-level examples found")
    return rows


def report(rows):
    print(f"Checked {len(rows)} examples")
    for mode in ("seed", "jxb", "native"):
        print(f"{mode}: {sum(mode not in errors for errors in rows.values())} built")
    gaps = {name: errors for name, errors in rows.items() if errors and "seed" not in errors}
    print(f"Built by the production compiler but missing a self-hosted build: {len(gaps)}")
    for name, errors in gaps.items():
        for error in dict.fromkeys(errors.values()):
            modes = ", ".join(k for k, v in errors.items() if v == error)
            print(f"  {name} ({modes}): {error}")
    print("Outside the production build:", ", ".join(k for k, v in rows.items() if "seed" in v) or "none")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for tool in ("seed", "jxc", "jxb"):
        parser.add_argument("--" + tool, type=Path, required=True)
    args = parser.parse_args()
    report(coverage(*(path.resolve(strict=True) for path in (args.seed, args.jxc, args.jxb))))
