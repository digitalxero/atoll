# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
"""Check nFPM signatures against tested packages and create APT and DNF metadata."""

import gzip
import os
import shutil
import subprocess
import tempfile
from email.utils import formatdate
from pathlib import Path
from xml.etree import ElementTree

import packages
from candidate import digest, output, require
from signing import GPG_PUBLIC

CHANNEL = "atoll-linux-preview/1"
APT = "apt/dists/preview"
INDEX = APT + "/main/binary-amd64"
RPM = "rpm/repodata/repomd.xml"
# Content-addressed metadata and versioned binaries are immutable. Promote
# the two clients' entry points only after all referenced files are readable.
PROMOTE = (
    INDEX + "/Packages",
    INDEX + "/Packages.gz",
    APT + "/InRelease",
    RPM,
    RPM + ".asc",
)


def check_deb(keys, path, tested, tmp):
    members = ["debian-binary", "control.tar.gz", "data.tar.gz"]
    require(
        output("ar", "t", path).splitlines() == members + ["_gpgorigin"],
        "unexpected DEB signature layout",
    )
    require(
        path.read_bytes().startswith(tested.read_bytes()),
        "signing changed the tested DEB",
    )
    signature = tmp / "origin.asc"
    signature.write_bytes(subprocess.check_output(["ar", "p", path, "_gpgorigin"]))
    payload = tmp / "deb-payload"
    with payload.open("wb") as file:
        subprocess.run(["ar", "p", path, *members], stdout=file, check=True)
    keys.verify(signature, payload)


def check_rpm(keys, path, tested, tmp):
    db = tmp / "rpmdb"
    subprocess.run(
        ["rpm", "--dbpath", db, "--import", keys.public / GPG_PUBLIC], check=True
    )
    result = output("rpmkeys", "--dbpath", db, "--checksig", "--verbose", path)
    require(
        "Signature, key ID" in result and keys.key[-8:].lower() + ": OK" in result,
        "missing RPM signature from the release key",
    )
    # Work only on a disposable copy. This compares the complete header,
    # scripts and payload with the artifact that passed the install job.
    copy = tmp / "test.rpm"
    shutil.copyfile(path, copy)
    subprocess.run(["rpm", "--delsign", copy], check=True)
    require(digest(copy) == digest(tested), "signing changed the tested RPM")


def apt_repository(path, deb, epoch, keys):
    root, release, index = path / "apt", path / APT, path / INDEX
    pool = root / "pool/main"
    pool.mkdir(parents=True)
    shutil.copyfile(deb, pool / deb.name)
    (index / "by-hash/SHA256").mkdir(parents=True)
    packages_file = index / "Packages"
    with packages_file.open("xb") as file:
        subprocess.run(
            ["apt-ftparchive", "packages", "pool"], cwd=root, stdout=file, check=True
        )
    require(
        "Filename: pool/main/" + deb.name + "\n" in packages_file.read_text()
        and "SHA256: " + digest(deb) + "\n" in packages_file.read_text(),
        "incorrect APT metadata",
    )
    compressed = index / "Packages.gz"
    compressed.write_bytes(gzip.compress(packages_file.read_bytes(), mtime=epoch))
    metadata = (
        "Origin: DigitalXero\nLabel: Atoll\nSuite: preview\nCodename: preview\n"
        f"Date: {formatdate(epoch, usegmt=True)}\nArchitectures: amd64\nComponents: main\n"
        "Acquire-By-Hash: yes\nSHA256:\n"
    )
    for item in (packages_file, compressed):
        checksum = digest(item)
        shutil.copyfile(item, index / "by-hash/SHA256" / checksum)
        metadata += f" {checksum} {item.stat().st_size} {item.relative_to(release)}\n"
    # InRelease combines the index and signature in one registry update.
    with tempfile.TemporaryDirectory() as tmp:
        manifest = Path(tmp) / "Release"
        manifest.write_text(metadata)
        keys.sign(manifest, inline=release / "InRelease")


def rpm_repository(path, rpm, epoch, keys):
    root = path / "rpm"
    dest = root / "Packages" / rpm.name
    dest.parent.mkdir(parents=True)
    shutil.copyfile(rpm, dest)
    os.utime(dest, (epoch, epoch))
    subprocess.run(
        [
            "createrepo_c",
            "--revision",
            str(epoch),
            "--set-timestamp-to-revision",
            "--unique-md-filenames",
            "--no-database",
            root,
        ],
        check=True,
    )
    index = path / RPM
    entries = ElementTree.parse(index).findall("{*}data")
    require(
        {"primary", "other", "filelists"} <= {e.get("type") for e in entries},
        "missing RPM metadata",
    )
    for entry in entries:
        file = root / entry.find("{*}location").get("href")
        require(
            file.parent == index.parent
            and entry.find("{*}checksum").text == digest(file)
            and file.name.startswith(digest(file) + "-"),
            "incorrect RPM metadata",
        )
    keys.sign(index)


def build(path, signed, version, keys, epoch):
    files = packages.coordinates(version)[2]
    apt_repository(path, signed / files["deb"], epoch, keys)
    rpm_repository(path, signed / files["rpm"], epoch, keys)
    shutil.copyfile(keys.public / GPG_PUBLIC, path / GPG_PUBLIC)


def publish(path, registry, request):
    files = {str(p.relative_to(path)): p for p in path.rglob("*") if p.is_file()}
    require(set(PROMOTE) <= files.keys(), "incomplete repository")
    for name in [*sorted(files.keys() - set(PROMOTE)), *PROMOTE]:
        url = registry + "/" + name
        data = files[name].read_bytes()
        prior = request("GET", url)
        if prior == data:
            continue
        require(
            prior is None or name in PROMOTE,
            "immutable repository file differs: " + name,
        )
        request("PUT", url, data)
        require(request("GET", url) == data, "repository readback failed for " + name)
        print("Uploaded and verified " + name, flush=True)
