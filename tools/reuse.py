"""Prepare or recover one verified release candidate on a read-only Actions runner."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import time
import tomllib
from urllib.parse import urlencode
import zipfile

from release import release_tag


WORKFLOW = ".github/workflows/ci.yml"
LIMIT = 64 * 1024 * 1024


def check(condition, message):
    if not condition:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def filenames(tag):
    binary = f"jx-{tag}-linux-x86_64-musl"
    return (binary, binary + ".tar.gz", "benchmark.json", "SHA256SUMS", "notes.md")


def validate(files, tag):
    binary, archive, report, checksums, notes = filenames(tag)
    check(set(files) == set(filenames(tag)), "unexpected release files")
    expected = "".join(f"{digest(files[name])}  {name}\n" for name in (binary, archive, report))
    check(files[checksums] == expected.encode(), "release checksum mismatch")
    check(files[notes].startswith(f"**JX {tag} · Linux x86-64 musl**\n".encode()), "wrong notes")
    samples = json.loads(files[report])
    check(samples["jx_sha256"] == digest(files[binary]), "benchmark from another build")
    check(samples["jx"] == f"jx {tag[1:]}", "wrong benchmark version")
    with tarfile.open(fileobj=io.BytesIO(files[archive]), mode="r:gz") as bundle:
        check(bundle.getnames() == ["jx", "MANUAL.md"], "unexpected archive layout")
        program, manual = bundle.getmembers()
        check(program.isfile() and program.mode == 0o755 and manual.isfile(), "bad archive mode")
        check(program.size == len(files[binary]) and manual.size <= LIMIT, "bad archive size")
        check(bundle.extractfile(program).read() == files[binary], "archive binary mismatch")
        check(bundle.extractfile(manual).readline().startswith(f"# JX {tag} ".encode()), "wrong manual")


def identity(repo, sha, tag, run, attempt):
    return dict(repository=repo, sha=sha, tag=tag, workflow=WORKFLOW, run=int(run),
                attempt=int(attempt), target="x86_64-unknown-linux-musl")


def candidate_name(source):
    return f"jx-candidate-{source['run']}-{source['attempt']}"


def seal(folder, source):
    files = {path.name: path.read_bytes() for path in folder.iterdir()}
    validate(files, source["tag"])
    manifest = dict(source=source, hashes={name: digest(data) for name, data in files.items()})
    (folder / "candidate.json").write_text(json.dumps(manifest, sort_keys=True), encoding="utf-8")


def recover(payload, source, artifact_digest, folder):
    check(artifact_digest == "sha256:" + digest(payload), "artifact digest mismatch")
    names = filenames(source["tag"])
    with zipfile.ZipFile(io.BytesIO(payload)) as bundle:
        check(sorted(bundle.namelist()) == sorted((*names, "candidate.json")), "unexpected ZIP members")
        check(sum(item.file_size for item in bundle.infolist()) <= LIMIT, "candidate too large")
        manifest = json.loads(bundle.read("candidate.json"))
        check(manifest["source"] == source, "candidate source mismatch")
        files = {name: bundle.read(name) for name in names}
    check(manifest["hashes"] == {name: digest(data) for name, data in files.items()},
          "candidate contents mismatch")
    validate(files, source["tag"])
    folder.mkdir()
    for name, data in files.items():
        (folder / name).write_bytes(data)


def api(path):
    return subprocess.check_output(["gh", "api", path])


def lookup(repo, sha, tag, branch, folder, fetch=api, retries=0):
    root = f"repos/{repo}/actions"

    def get(path):
        return json.loads(fetch(root + path))

    query = urlencode(dict(event="push", branch=branch, head_sha=sha, per_page=100))
    runs = get(f"/workflows/ci.yml/runs?{query}")["workflow_runs"]
    if not runs:
        return "no matching push"
    run = max(runs, key=lambda item: item["run_number"])
    check(run["repository"]["full_name"] == repo and run["head_repository"]["full_name"] == repo
          and run["path"] == WORKFLOW and run["event"] == "push"
          and run["head_branch"] == branch and run["head_sha"] == sha, "untrusted run")
    source = identity(repo, sha, tag, run["id"], run["run_attempt"])
    run_path = f"/runs/{source['run']}"
    for poll in range(retries + 1):
        jobs = get(f"{run_path}/attempts/{source['attempt']}/jobs?per_page=100")["jobs"]
        verified = [job for job in jobs if job["name"] == "verify"]
        if (verified and verified[0]["conclusion"] is not None) or poll == retries:
            break
        time.sleep(10)
    if len(verified) != 1 or verified[0]["conclusion"] != "success":
        return "verify did not succeed in latest attempt"
    check(verified[0]["head_sha"] == sha, "job SHA mismatch")
    name = candidate_name(source)
    artifacts = get(f"{run_path}/artifacts?name={name}")["artifacts"]
    if not artifacts:
        return "no candidate"
    check(len(artifacts) == 1 and artifacts[0]["name"] == name, "ambiguous artifact")
    artifact = artifacts[0]
    if artifact["expired"]:
        return "candidate expired"
    check(0 < artifact["size_in_bytes"] <= LIMIT, "bad artifact size")
    payload = fetch(f"{root}/artifacts/{int(artifact['id'])}/zip")
    recover(payload, source, artifact["digest"], folder)
    print(f"Verified {name}, artifact {artifact['id']}")
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["seal", "lookup"])
    args = parser.parse_args()
    env = os.environ
    repo, sha = env["GITHUB_REPOSITORY"], env["GITHUB_SHA"]
    branch = env["DEFAULT_BRANCH"]
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    folder = Path("dist")
    check(env["GITHUB_EVENT_NAME"] == "push", "expected a push")
    if args.action == "seal":
        check(env["GITHUB_REF"] == f"refs/heads/{branch}", "expected default branch")
        source = identity(repo, sha, release_tag(version, None), env["GITHUB_RUN_ID"],
                          env["GITHUB_RUN_ATTEMPT"])
        seal(folder, source)
        return
    tag = release_tag(version, env["GITHUB_REF_NAME"])
    check(env["GITHUB_REF"] == f"refs/tags/{tag}", "expected version tag")
    miss = lookup(repo, sha, tag, branch, folder, retries=12)
    print(f"{tag} {sha}: {miss or 'reusing verified candidate'}")
    with open(env["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
        print(f"hit={'false' if miss else 'true'}", file=output)


if __name__ == "__main__":
    main()
