#!/usr/bin/env python3
"""Build both packages twice and verify their byte-for-byte reproducibility."""

# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

import candidate
from candidate import BASE, ROOT, digest, dump, require
from tools import RELEASES

NFPM = RELEASES["packaging"][0][1]
NAME = "atoll"


def coordinates(version):
    match = re.fullmatch(r"(\d+\.\d+\.\d+)-(preview\.[1-9]\d*)", version)
    require(match, "this publisher accepts numbered previews only")
    base, preview = match.groups()
    revision = "0." + preview
    native = f"{base}-{revision}"
    return (
        base,
        revision,
        {"deb": f"{NAME}_{native}_amd64.deb", "rpm": f"{NAME}-{native}.x86_64.rpm"},
    )


def stage(base, work):
    (work / "bin").mkdir()
    shutil.copyfile(base / "candidate/atoll", work / "bin/atoll")
    docs = work / "doc"
    docs.mkdir()
    for src, name in candidate.documentation():
        dest = docs / ("copyright" if name == "LICENSE" else name)
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)
    shutil.copyfile(base / "candidate/topology.toml", docs / "topology.toml")
    for path in (ROOT / "deploy/linux").iterdir():
        shutil.copyfile(path, work / path.name)
    for path in work.rglob("*"):
        path.chmod(0o755 if path.is_dir() or path.parent == work / "bin" else 0o644)


def build(base, dest, *, signing=None):
    meta = candidate.verify(base)
    version = meta["version"]
    major, revision, files = coordinates(version)
    epoch = meta["epoch"]
    tool = subprocess.run(
        ["nfpm", "--version"], text=True, capture_output=True, check=True
    )
    require(
        re.search(
            r"(?m)^GitVersion:\s+v?" + re.escape(NFPM) + r"$", tool.stdout + tool.stderr
        ),
        f"install nFPM {NFPM} using scripts/release/tools.py",
    )
    dest.mkdir(exist_ok=False, parents=True)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        stage(base, work)
        env = dict(
            os.environ,
            ATOLL_VERSION=major,
            ATOLL_REVISION=revision,
            SOURCE_DATE_EPOCH=str(epoch),
            ATOLL_NFPM_KEY="",
        )
        for field in ("NFPM_PASSPHRASE", "NFPM_DEB_PASSPHRASE", "NFPM_RPM_PASSPHRASE"):
            env.pop(field, None)
        if signing:
            key, password = signing
            env.update(
                ATOLL_NFPM_KEY=str(key.resolve()), NFPM_PASSPHRASE=password.decode()
            )
        for file in work.rglob("*"):
            os.utime(file, (epoch, epoch))
        for fmt, filename in files.items():
            subprocess.run(
                [
                    "nfpm",
                    "package",
                    "--config",
                    ROOT / "nfpm.yaml",
                    "--packager",
                    fmt,
                    "--target",
                    dest / filename,
                ],
                cwd=work,
                env=env,
                check=True,
            )
        return {n: digest(dest / n) for n in files.values()}


def proof(base, meta):
    files = coordinates(meta["version"])[2]
    hashes = {n: digest(base / "packages" / n) for n in files.values()}
    return dict(**meta, nfpm=NFPM, unsigned=hashes)


def verify(base, meta):
    data = json.loads((base / "packages/packages.json").read_text())
    require(data == proof(base, meta), "untested or changed unsigned packages")


def repeat(base):
    meta = candidate.verify(base)
    folder = base / "packages"
    first = build(base, folder)
    with tempfile.TemporaryDirectory() as tmp:
        second = build(base, Path(tmp) / "second")
    require(first == second, "unsigned packages differ between builds")
    dump(folder / "packages.json", proof(base, meta))
    print("Rebuilt and compared both unsigned packages", first)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=BASE)
    repeat(parser.parse_args().base.resolve())
