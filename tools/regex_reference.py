"""Compare JX matches and replacements with Python re on the shared syntax."""
import argparse
import json
from pathlib import Path
import random
import re
import subprocess
import tempfile


def sample(rng):
    # Repeated bodies consume at least one scalar. Empty-loop capture
    # policies differ between engines and have separate JX contract tests.
    atoms = ["a", "b", "中", "😀", ".", "[a-c]", "[^x]", "[中😀]",
             r"\d", r"\w", r"\s", "(a|ab)", "(ab|a)", "(?:a|aa)", "(b(中)?)"]
    suffixes = ["", "?", "*", "+", "*?", "+?", "{1,3}", "{0,2}?", "{2,}"]
    terms = [rng.choice(atoms) + rng.choice(suffixes) for _ in range(rng.randint(1, 4))]
    pattern = "".join(terms)
    if rng.randrange(4) == 0:
        pattern = "^" + pattern
    if rng.randrange(4) == 0:
        pattern += "$"
    if rng.randrange(3) == 0:
        pattern += "|" + rng.choice(atoms)
    text = "".join(rng.choices("aab中😀x c12", k=rng.randrange(17)))
    return pattern, text


def expected(pattern, text):
    regex = re.compile(pattern, re.ASCII)
    start = last = 0
    matches, parts = [], []
    while match := regex.search(text, start):
        groups = [match[0], *match.groups()]
        spans = [list(pair) if pair[0] >= 0 else None for pair in match.regs]
        matches.append(dict(start=match.start(), end=match.end(), text=match[0],
                            groups=groups, spans=spans))
        parts.extend([text[last:match.start()], "<", groups[-1] or "", ">"])
        last = match.end()
        if match.start() == last == len(text):
            break
        start = last + (match.start() == last)
    parts.append(text[last:])
    return matches, "".join(parts), regex.groups


def run(jx, count):
    rng = random.Random(20261219)
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "check.jx"
        for base in range(0, count, 100):
            source = ['import {findAll, replaceAll} from "std.regex"']
            rows = []
            for _ in range(min(100, count - base)):
                pattern, text = sample(rng)
                hits, replacement, group = expected(pattern, text)
                args = ", ".join(json.dumps(s, ensure_ascii=False) for s in [pattern, text])
                source.append(f'print(JSON.stringify(findAll({args})))')
                source.append(f'print(JSON.stringify(replaceAll({args}, "<${group}>")))')
                rows.append((pattern, text, hits, replacement))
            path.write_text("\n".join(source))
            lines = subprocess.check_output([jx, "run", path], text=True).splitlines()
            for row, hits, repl in zip(rows, lines[::2], lines[1::2], strict=True):
                if (json.loads(hits), json.loads(repl)) != row[2:]:
                    raise ValueError(f"{row!r} vs {hits} {repl}")
    print(f"matched {count} Python re cases including offsets, captures and substitution")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jx", type=Path)
    parser.add_argument("--count", type=int, default=10000)
    args = parser.parse_args()
    run(args.jx, args.count)
