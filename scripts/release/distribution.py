#!/usr/bin/env python3
"""Prepare signed artifacts and exercise distribution with isolated keys."""

# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
import argparse
import json
import shutil
import tempfile
from pathlib import Path

import candidate
import image
import packages
import registry
import repositories
import signing
from candidate import BASE, digest, dump, require


def verify_traffic(path, binary_sha256):
    report = json.loads(path.read_text())
    replicas = report["replicas"]
    recovered = report["verified_after_sigkill"]
    require(
        report["sha256"] == binary_sha256
        and report["mode"] == "insert"
        and report["peers"] == len(replicas) == 3
        and {peer["peer"] for peer in replicas} == {1, 2, 3}
        and report["commits"] == report["acknowledged_rows"] > 0
        and report["requests"] * report["transactions_per_request"] == report["commits"]
        and all(
            replica["rows"]
            == replica["rows_written"]
            == replica["commits"]
            == report["commits"]
            for replica in replicas
        )
        and len(recovered) == report["shards"]
        and sum(r["rows"] for r in recovered.values()) == report["commits"]
        and all(
            r["revision"] == r["rows"] and len(bytes.fromhex(r["sha256"])) == 32
            for r in recovered.values()
        ),
        "missing or mismatched crash recovery evidence",
    )


def stage(base, destination, keys, existing, *, release):
    meta = candidate.verify(base, release=release)
    version = meta["version"]
    packages.verify(base, meta)
    oci = image.verify(base, meta)
    packages.build(
        base, destination, signing=(keys.private / signing.GPG_SECRET, keys.password)
    )
    signed = {}
    for kind, name in packages.coordinates(version)[2].items():
        file = destination / name
        # A retry must verify the old nondeterministic signature against the
        # exact unsigned bytes, before reusing any already-published package.
        prior = existing(name)
        if prior is not None:
            file.write_bytes(prior)
        with tempfile.TemporaryDirectory() as tmp:
            validate = (
                repositories.check_deb if kind == "deb" else repositories.check_rpm
            )
            validate(keys, file, base / "packages" / name, Path(tmp))
        signed[name] = digest(file)
    for name in (signing.GPG_PUBLIC, signing.COSIGN_PUBLIC):
        shutil.copyfile(keys.public / name, destination / name)
    for key in (meta["archive"], "checks.json"):
        shutil.copyfile(base / "candidate" / key, destination / key)
    shutil.copyfile(base / "image/image.json", destination / "image.json")
    provenance = json.loads((base / "packages/packages.json").read_text())
    provenance.update(
        signed=signed, openpgp_fingerprint=keys.key, container=oci["manifest_digest"]
    )
    if release:
        import sdks

        traffic = base / "candidate/traffic.json"
        verify_traffic(traffic, meta["binary_sha256"])
        shutil.copyfile(traffic, destination / "traffic.json")
        sdks.copy_verified(base, destination, meta)
        source = base.parent / "security"
        scan = json.loads((source / "report.json").read_text())
        require(
            scan["gate"] == "PASS" and scan["commit"] == meta["commit"],
            "missing security evidence",
        )
        for name in (
            "source.spdx.json",
            "source.cdx.json",
            "go.cdx.json",
            "report.json",
        ):
            shutil.copyfile(source / name, destination / name)
        for name in ("CHANGELOG.md", "changelog.yml"):
            shutil.copyfile(base / "plan" / name, destination / name)
    dump(destination / "provenance.json", provenance)
    sums = destination / "SHA256SUMS"
    sums.write_text(
        "".join(
            f"{digest(file)}  {file.name}\n"
            for file in sorted(destination.iterdir())
            if file != sums
        )
    )
    sig = destination / "SHA256SUMS.asc"
    prior = existing(sig.name)
    if prior is None:
        keys.sign(sums)
    else:
        sig.write_bytes(prior)
        keys.verify(sig, sums)
    return oci["manifest_digest"]


def prepare(base, folder, keys, existing, *, release=False):
    meta = candidate.verify(base, release=release)
    dest = folder / "packages"
    subject = stage(base, dest, keys, existing, release=release)
    repositories.build(folder / "repo", dest, meta["version"], keys, meta["epoch"])
    return subject


def rehearse(base, out):
    require(not out.exists(), "select a fresh rehearsal directory")
    version = candidate.verify(base)["version"]
    with signing.signing_keys(rehearsal=True) as keys:
        subject = prepare(base, out, keys, lambda _: None)
        with (
            registry.local_registry() as repo,
            registry.registry(repo, subject, keys) as client,
        ):
            for _ in range(2):
                client.push(base / "image/oci", "v" + version)
            require(client.resolve("latest") is None, "preview acquired a latest tag")
        with tempfile.TemporaryDirectory() as tmp:
            retry = Path(tmp) / "retry"
            original = out / "packages"
            stage(
                base,
                retry,
                keys,
                lambda name: (original / name).read_bytes(),
                release=False,
            )
            require(
                image.contents(original) == image.contents(retry),
                "signing retry changed an artifact",
            )
        dump(
            out / "verified.json",
            dict(
                subject=subject,
                version=version,
                signed=image.contents(out / "packages"),
            ),
        )
    print(
        "PASS both signed repositories, exact package checks, image signing, tag and retry"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=BASE)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    root = args.base.resolve()
    rehearse(root, args.output.resolve() if args.output else root / "rehearsal")
