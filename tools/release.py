"""Prepare a checked Linux release locally or on a read-only Actions runner."""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import tarfile
import tomllib
from io import BytesIO
from pathlib import Path

from benchmark import JX, ROOT, benchmark, markdown


def release_tag(version, tag):
    expected = f"v{version}"
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", expected) or tag not in (None, expected):
        raise ValueError(f"expected a stable tag matching Cargo.toml ({expected}), got {tag!r}")
    return expected


def passed_tests(output):
    # Only accept the complete `--test cli -- --format pretty --color never` run.
    passed = set(re.findall(r"^test (\S+) \.\.\. ok$", output, re.MULTILINE))
    summary = re.findall(
        r"^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
        output, re.MULTILINE,
    )
    if not passed or summary != [str(len(passed))]:
        raise ValueError("missing, incomplete or unsuccessful release CLI test results")
    return passed


def progress(roadmap, passed):
    lines = [
        "## 项目进度", "",
        f"本次 musl 构建通过 {len(passed)} 项 CLI 测试。以下只统计公开验收清单，不代表整个项目的完成比例。", "",
    ]
    seen = set()
    upcoming = []
    for stage, goals in roadmap.items():
        if not isinstance(goals, dict) or not goals or seen.intersection(goals):
            raise ValueError(f"empty stage or duplicate acceptance test: {stage}")
        seen.update(goals)
        done = [title for test, title in goals.items() if test in passed]
        todo = [title for test, title in goals.items() if test not in passed]
        lines.append(f"- **{stage}**：{len(done)}/{len(goals)}")
        lines.extend(f"  - {title}" for title in done)
        if todo and not upcoming:
            upcoming = [f"**{stage}**（候选计划，无排期承诺）", "", *(f"- {title}" for title in todo)]
    if not seen.intersection(passed):
        raise ValueError("no tested milestones in docs/roadmap.toml")
    lines.extend(["", "## 下一阶段工作计划", ""])
    lines.extend(upcoming or ["当前清单已通过验收，下一阶段范围待确认。"])
    return "\n".join(lines) + "\n"


def package(out, tag, binary, report, notes):
    # The working-tree manual follows the source, not the previous stable tag.
    text = (ROOT / "docs/manual.md").read_text(encoding="utf-8")
    if not text.startswith("# JX "):
        raise ValueError("expected a JX manual heading")
    text = f"# JX {tag} {text.removeprefix('# JX ')}"
    manual = text.encode("utf-8")
    notes = f"{notes.rstrip()}\n\n{text}"
    # A fresh directory prevents stale assets from entering a later release.
    out.mkdir()
    name = f"jx-{tag}-linux-x86_64-musl"
    executable = out / name
    shutil.copyfile(binary, executable)
    executable.chmod(0o755)
    archive = out / f"{name}.tar.gz"
    with tarfile.open(archive, "w:gz") as tar, executable.open("rb") as data:
        entry = tarfile.TarInfo("jx")
        entry.size = executable.stat().st_size
        entry.mode = 0o755
        tar.addfile(entry, data)
        entry = tarfile.TarInfo("MANUAL.md")
        entry.size = len(manual)
        entry.mode = 0o644
        tar.addfile(entry, BytesIO(manual))
    samples = out / "benchmark.json"
    samples.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    with (out / "SHA256SUMS").open("w") as checksums:
        for path in (executable, archive, samples):
            with path.open("rb") as file:
                digest = hashlib.file_digest(file, "sha256").hexdigest()
            checksums.write(f"{digest}  {path.name}\n")
    (out / "notes.md").write_text(notes, encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", help="published tag; omit for a local or branch preview")
    parser.add_argument("--cli-results", type=Path, required=True)
    parser.add_argument("--out", type=Path, default=ROOT / "dist")
    args = parser.parse_args()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
    tag = release_tag(version, args.tag)
    passed = passed_tests(args.cli_results.read_text())
    roadmap = tomllib.loads((ROOT / "docs/roadmap.toml").read_text())
    status = progress(roadmap, passed)
    elf = subprocess.check_output(["readelf", "-ld", JX], text=True)
    if "INTERP" in elf or "NEEDED" in elf:
        raise ValueError("expected a static musl executable")
    if subprocess.check_output([JX, "--version"], text=True).strip() != f"jx {version}":
        raise ValueError("executable does not match Cargo.toml")
    report = benchmark()
    notes = (
        f"**JX {tag} · Linux x86-64 musl**\n\n"
        f"下载 `jx-{tag}-linux-x86_64-musl.tar.gz`，校验 SHA256 后解压，执行 `./jx --version`。"
        "运行脚本、标量 JIT 和 `jx build --backend=jx` 无需 Rust；默认构建仍需 rustc 和 musl 目标标准库。"
        "压缩包内附 `MANUAL.md`。\n\n"
        f"{status}\n{markdown(report)}\n原始耗时样本和环境信息见 `benchmark.json`。\n"
    )
    package(args.out, tag, JX, report, notes)


if __name__ == "__main__":
    main()
