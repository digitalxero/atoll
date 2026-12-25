#!/usr/bin/env python3
"""Download and check a public preview, independent of CI and GitLab credentials."""

import argparse
import json
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

import candidate
import distribution
import packages
import sdks
from candidate import ROOT, digest, require

PROJECT = "https://gitlab.com/digitalxero/atoll"
API = "https://gitlab.com/api/v4/projects/90730365"
REPO = "registry.gitlab.com/digitalxero/atoll"
SUMS = "SHA256SUMS"
SIGNATURE = SUMS + ".asc"


def fetch(url, target):
    subprocess.run(
        [
            "curl",
            "--disable",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--retry",
            "3",
            "--max-time",
            "120",
            "--max-filesize",
            str(128 * 1024**2),
            "-fsSL",
            url,
            "-o",
            target,
        ],
        check=True,
    )


def parse_manifest(text, version):
    archive = f"atoll-{version}-linux-amd64.tar.gz"
    allowed = {
        archive,
        "atoll.asc",
        "cosign.pub",
        "checks.json",
        "clients.json",
        "image.json",
        "provenance.json",
        "report.json",
        "traffic.json",
        "go.cdx.json",
        "source.spdx.json",
        "source.cdx.json",
        "CHANGELOG.md",
        "changelog.yml",
        *sdks.names(version).values(),
        *packages.coordinates(version)[2].values(),
    }
    seen = {}
    for line in text.splitlines():
        row = re.fullmatch(r"([0-9a-f]{64})  ([a-zA-Z0-9_.-]+)", line)
        require(
            row and row[2] in allowed and row[2] not in seen, "invalid manifest entry"
        )
        seen[row[2]] = row[1]
    require(seen.keys() == allowed, "incomplete release manifest")
    return seen


def verify_manifest(folder, keys, version):
    with tempfile.TemporaryDirectory() as tmp:
        ring = Path(tmp) / "atoll.gpg"
        subprocess.run(
            [
                "gpg",
                "--no-options",
                "--batch",
                "--homedir",
                tmp,
                "--dearmor",
                "-o",
                ring,
                keys / "atoll.asc",
            ],
            check=True,
        )
        status = subprocess.check_output(
            [
                "gpgv",
                "--homedir",
                tmp,
                "--keyring",
                ring,
                "--status-fd",
                "1",
                folder / SIGNATURE,
                folder / SUMS,
            ],
            text=True,
        )
    signature = [
        line for line in status.splitlines() if line.startswith("[GNUPG:] VALIDSIG ")
    ]
    require(len(signature) == 1, "expected exactly one valid signature")
    fingerprint = signature[0].split()[-1]
    files = parse_manifest((folder / SUMS).read_text(), version)
    for key in ["atoll.asc", "cosign.pub"]:
        require(files[key] == digest(keys / key), f"unexpected {key}")
    return files, fingerprint


def verify_receipts(base, files, fingerprint, version, commit):
    folder = base / "packages"

    def read(name):
        return json.loads((folder / name).read_text())

    for name, expected in files.items():
        require(digest(folder / name) == expected, "altered file " + name)
        if name.endswith((".tar.gz", ".tgz", ".crate")):
            sdks.verify_archive(folder / name)
        elif name.endswith(".whl"):
            sdks.verify_wheel(folder / name)
    proof = read("provenance.json")
    checks = read("checks.json")
    meta = checks["subject"]
    scan = read("report.json")
    image = read("image.json")
    archive = f"atoll-{version}-linux-amd64.tar.gz"
    require(
        meta["commit"] == scan["commit"] == commit
        and meta["version"] == version
        and meta["trial"] is False
        and meta["target"] == candidate.TARGET
        and meta["compiler_image"] == candidate.COMPILER
        and meta["archive"] == archive
        and meta["archive_sha256"] == files[archive]
        and all(proof[k] == v for k, v in meta.items())
        and proof["openpgp_fingerprint"] == fingerprint
        and proof["signed"]
        == {name: files[name] for name in packages.coordinates(version)[2].values()}
        and scan["gate"] == "PASS"
        and checks["passed"] == list(candidate.SUITES),
        "release or qualification evidence mismatch",
    )
    require(
        re.fullmatch(r"sha256:[0-9a-f]{64}", image["manifest_digest"])
        and image["manifest_digest"] == proof["container"]
        and image["commit"] == commit
        and image["platform"] == "linux/amd64"
        and image["user"] == "10001:10001"
        and image["version"] == version
        and image["binary_sha256"] == meta["binary_sha256"],
        "unexpected image",
    )
    require(
        read("clients.json")
        == {
            "subject": meta,
            "clients": {name: files[name] for name in sdks.names(version).values()},
        },
        "unqualified clients",
    )
    distribution.verify_traffic(folder / "traffic.json", meta["binary_sha256"])

    dest = base / "candidate"
    dest.mkdir()
    (base / "image").mkdir()
    shutil.copyfile(folder / "image.json", base / "image/image.json")
    candidate.dump(dest / "provenance.json", meta)
    for name in [archive, "checks.json", "traffic.json"]:
        shutil.copyfile(folder / name, dest / name)
    with tempfile.TemporaryDirectory() as tmp:
        with tarfile.open(folder / archive) as bundle:
            candidate.unpack_source(bundle, Path(tmp))
        source = Path(tmp) / archive.removesuffix(".tar.gz")
        require(
            digest(source / "bin/atoll") == meta["binary_sha256"], "binary mismatch"
        )
        shutil.copyfile(source / "bin/atoll", dest / "atoll")
        shutil.copyfile(source / "topology.toml", dest / "topology.toml")
    (dest / "atoll").chmod(0o755)
    return REPO + "@" + image["manifest_digest"]


def download(output, tag):
    require(
        re.fullmatch(r"v\d+\.\d+\.\d+-preview\.[1-9]\d*", tag), "expected preview tag"
    )
    require(not output.exists(), "use a fresh output directory")
    output.parent.mkdir(parents=True, exist_ok=True)
    version = tag[1:]
    commit = candidate.output(
        "git", "rev-parse", "--verify", "refs/tags/" + tag + "^{commit}"
    )
    root = f"{PROJECT}/-/releases/{tag}/downloads/"
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        base = Path(tmp)
        folder = base / "packages"
        folder.mkdir()
        fetch(f"{API}/releases/{tag}", base / "release.json")
        release = json.loads((base / "release.json").read_text())
        require(
            release["commit"]["id"] == commit and release["tag_name"] == tag,
            "release differs from local tag",
        )
        for name in [SUMS, SIGNATURE]:
            fetch(root + name, folder / name)
        files, fingerprint = verify_manifest(folder, ROOT / "deploy/keys", version)
        linked = {a["name"]: a["url"] for a in release["assets"]["links"]}
        expected = {
            name: f"{API}/packages/generic/atoll/{tag}/{name}"
            for name in [*files, SUMS, SIGNATURE]
        }
        require(
            linked == expected and len(release["assets"]["links"]) == len(expected),
            "unexpected release links",
        )
        for name in files:
            fetch(root + name, folder / name)
        image = verify_receipts(base, files, fingerprint, version, commit)
        base.rename(output)
    print(f"PASS {tag} at {commit}, {len(linked)} public assets, OpenPGP {fingerprint}")
    print(f"Verified server SHA-256 {digest(output / 'candidate/atoll')}")
    print(f"Expected signed container {image}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--output", type=Path, default=ROOT / ".dev/download")
    args = parser.parse_args()
    download(args.output.resolve(), args.tag)
