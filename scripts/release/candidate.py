#!/usr/bin/env python3
"""Tie the native packages and OCI layer to one tested static executable."""

import argparse
import gzip
import hashlib
import io
import json
import os
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
BASE = ROOT / ".dev/release"
TARGET = "x86_64-unknown-linux-musl"
COMPILER = "docker.io/library/rust:1.93.1-bookworm@sha256:7c4ae649a84014c467d79319bbf17ce2632ae8b8be123ac2fb2ea5be46823f31"
BUILD_INPUTS = [
    "Cargo.lock",
    "Cargo.toml",
    "clippy.toml",
    "LICENSE",
    "clients/rust",
    "crates",
    "web/embedded",
    "web/src/console.html",
    "web/src/console.css",
    "design/marks/reef.svg",
    "design/logos/reef.svg",
]
SUITES = (
    "failover",
    "residency",
    "recovery",
    "pipeline",
    "fanout",
    "links",
    "cli",
    "sql_inserts",
    "credentials",
    "identity",
    "observability",
    "collectors",
    "e2e --drivers --jdbc",
)


def output(*args, cwd=ROOT):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def digest(path):
    with path.open("rb") as src:
        return hashlib.file_digest(src, "sha256").hexdigest()


def require(valid, message):
    if not valid:
        raise ValueError(message)


def unpack_source(archive, directory):
    """Extract ordinary source files only, including on Debian's Python 3.11."""
    require(
        directory.is_dir()
        and not directory.is_symlink()
        and not any(directory.iterdir()),
        "source directory must be new and empty",
    )
    total = 0
    for member in archive:
        path = PurePosixPath(member.name)
        require(
            path.parts
            and not path.is_absolute()
            and ".." not in path.parts
            and (member.isfile() or member.isdir()),
            "invalid source archive member",
        )
        total += member.size
        require(
            0 <= member.size and total <= 128 * 1024**2, "source archive exceeds budget"
        )
        target = directory / path
        if member.isdir():
            target.mkdir(parents=True, exist_ok=True)
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(member) as stream, target.open("xb") as output:
                shutil.copyfileobj(stream, output)


def dump(path, data):
    path.write_text(json.dumps(data, sort_keys=True, indent=2) + "\n")


def version():
    return tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"][
        "version"
    ]


def describe(trial):
    if not trial:
        require(
            not output("git", "status", "--porcelain"),
            "release requires a clean checkout",
        )
    return dict(
        commit=output("git", "rev-parse", "HEAD"),
        epoch=int(output("git", "show", "-s", "--format=%ct", "HEAD")),
        version=version(),
        target=TARGET,
        cargo_lock_sha256=digest(ROOT / "Cargo.lock"),
        trial=trial,
    )


def compile_candidate(base, source):
    # Same compiler container, target paths and source paths on CI and developer machines.
    require(output("rustc", "--version").startswith("rustc 1.93.1 "), "wrong compiler")
    metadata = describe(False)
    require(not source.exists(), "use a new source directory")
    source.mkdir()
    with tempfile.TemporaryFile() as archive:
        subprocess.run(
            ["git", "archive", "--format=tar", metadata["commit"], *BUILD_INPUTS],
            cwd=ROOT,
            stdout=archive,
            check=True,
        )
        archive.seek(0)
        with tarfile.open(fileobj=archive) as source_tar:
            unpack_source(source_tar, source)
    target = Path(os.environ["CARGO_TARGET_DIR"])
    env = {**os.environ, "SOURCE_DATE_EPOCH": str(metadata["epoch"])}
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--bin",
            "atoll",
            "--target",
            TARGET,
        ],
        cwd=source,
        check=True,
        env=env,
    )
    pack(base, target / TARGET / "release/atoll", False)


def documentation():
    yield ROOT / "LICENSE", "LICENSE"
    yield ROOT / "README.md", "README.md"
    yield ROOT / "web/embedded/licenses.txt", "console-licenses.txt"
    yield ROOT / "deploy/Dockerfile", "Dockerfile"
    for directory in ("docs", "deploy/observability"):
        for path in sorted((ROOT / directory).rglob("*")):
            if path.is_file() and path.suffix in (".md", ".json", ".yaml"):
                yield path, path.relative_to(ROOT).as_posix()


def archive(base, meta, path):
    prefix = "atoll-" + meta["version"] + "-linux-amd64/"
    entries = [
        ("bin/atoll", (base / "atoll").read_bytes()),
        ("data/", None),
        ("topology.toml", (base / "topology.toml").read_bytes()),
    ]
    entries.extend((name, file.read_bytes()) for file, name in documentation())
    write_archive(path, prefix, entries, meta["epoch"])


def write_archive(path, prefix, entries, epoch):
    """Use fixed ownership, file modes and commit time on all builders."""
    with (
        path.open("xb") as raw,
        gzip.GzipFile(
            filename="", fileobj=raw, mode="wb", mtime=epoch, compresslevel=6
        ) as stream,
    ):
        with tarfile.open(fileobj=stream, format=tarfile.USTAR_FORMAT, mode="w") as tar:
            for name, data in entries:
                member = tarfile.TarInfo(prefix + name)
                member.mtime = epoch
                member.mode = 0o755 if name.startswith("bin/") else 0o644
                if data is None:
                    member.type = tarfile.DIRTYPE
                    member.mode = 0o700
                    tar.addfile(member)
                else:
                    member.size = len(data)
                    tar.addfile(member, io.BytesIO(data))


def pack(base, binary, trial):
    import image

    meta = describe(trial)
    folder = base / "candidate"
    folder.mkdir(exist_ok=False, parents=True)
    file = folder / "atoll"
    shutil.copyfile(binary, file)
    file.chmod(0o755)
    image.check_static(file)
    require(
        output(file, "--version") == "atoll " + meta["version"],
        "wrong embedded version",
    )
    (folder / "topology.toml").write_text(output(file, "example") + "\n")
    meta.update(
        compiler_image=COMPILER if not trial else None,
        binary_sha256=digest(file),
        archive=f"atoll-{meta['version']}-linux-amd64.tar.gz",
    )
    path = folder / meta["archive"]
    archive(folder, meta, path)
    meta["archive_sha256"] = digest(path)
    dump(folder / "provenance.json", meta)
    print("Candidate SHA-256:", meta["binary_sha256"])


def verify(base, *, qualified=True, release=False):
    folder = base / "candidate"
    meta = json.loads((folder / "provenance.json").read_text())
    require(
        not release or (meta["trial"] is False and meta["compiler_image"] == COMPILER),
        "trial output cannot be published",
    )
    plan = describe(meta["trial"])
    require(
        all(meta[k] == v for k, v in plan.items()),
        "revision, lockfile or version drift",
    )
    require(meta["binary_sha256"] == digest(folder / "atoll"), "executable changed")
    require(
        meta["archive"] == f"atoll-{version()}-linux-amd64.tar.gz"
        and meta["archive_sha256"] == digest(folder / meta["archive"]),
        "archive changed",
    )
    if qualified:
        receipt = json.loads((folder / "checks.json").read_text())
        require(
            receipt == dict(subject=meta, passed=list(SUITES)),
            "missing or stale qualification receipt",
        )
    return meta


def check(base, python):
    folder = base / "candidate"
    receipt = folder / "checks.json"
    receipt.unlink(missing_ok=True)
    meta = verify(base, qualified=False)
    for suite in SUITES:
        test, *args = suite.split()
        subprocess.run(
            [python, "-u", ROOT / "tests" / (test + ".py"), *args],
            cwd=ROOT,
            env={**os.environ, "ATOLL_BIN": str(folder / "atoll")},
            check=True,
            timeout=240,
        )
    require(
        verify(base, qualified=False) == meta, "candidate changed during qualification"
    )
    dump(receipt, dict(subject=meta, passed=list(SUITES)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=BASE)
    cmd = parser.add_subparsers(dest="command", required=True)
    cmd.add_parser("compile").add_argument("--source", type=Path, default=Path("/work"))
    cmd.add_parser("trial").add_argument("binary", type=Path)
    cmd.add_parser("check").add_argument("--python", default="python3")
    args = parser.parse_args()
    base = args.base.resolve()
    if args.command == "compile":
        compile_candidate(base, args.source.resolve())
    elif args.command == "trial":
        pack(base, args.binary, True)
    else:
        check(base, args.python)
