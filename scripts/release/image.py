#!/usr/bin/env python3
# Adapted from digitalxero/rustty-rabbit (MIT). See docs/release.md.
"""Build a deterministic OCI image from a tested static executable."""

import gzip
import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
from datetime import UTC, datetime
from pathlib import Path

from candidate import ROOT, digest, require
from tools import RELEASES

OCI = "application/vnd.oci.image."
SOURCE = "https://gitlab.com/digitalxero/atoll"
DATA = "var/lib/atoll"
USER = 10001


def image_config():
    config = dict(
        User=f"{USER}:{USER}",
        WorkingDir="/" + DATA,
        Env=["PATH=/usr/local/bin"],
        ExposedPorts={"7432/tcp": {}, "7443/tcp": {}, "7450/tcp": {}},
        StopSignal="SIGTERM",
        Entrypoint=["/usr/local/bin/atoll"],
        Cmd=["run", "--dir", "/" + DATA, "--bind", "0.0.0.0"],
    )
    require(
        (ROOT / "deploy/Dockerfile").read_text().splitlines()
        == [
            "FROM scratch",
            "COPY bin/atoll /usr/local/bin/atoll",
            f"COPY --chown={USER}:{USER} --chmod=0700 data/ /{DATA}/",
            "USER " + config["User"],
            "WORKDIR " + config["WorkingDir"],
            "ENV " + config["Env"][0],
            "EXPOSE " + " ".join(config["ExposedPorts"]),
            "STOPSIGNAL " + config["StopSignal"],
            "ENTRYPOINT " + json.dumps(config["Entrypoint"]),
            "CMD " + json.dumps(config["Cmd"]),
        ],
        "unexpected scratch runtime configuration",
    )
    return config


def check_static(path):
    elf = subprocess.check_output(
        ["readelf", "-h", "-l", "-d", "-W", path], text=True, env={"LC_ALL": "C"}
    )
    require(
        "ELF64" in elf
        and "X86-64" in elf
        and "INTERP" not in elf
        and "(NEEDED)" not in elf,
        f"{path.name} must be a static Linux amd64 executable",
    )


def layer(files, epoch, *, directories=None):
    stream = io.BytesIO()
    with tarfile.open(mode="w", fileobj=stream, format=tarfile.USTAR_FORMAT) as archive:
        if directories is None:
            directories = ("usr", "usr/local", "usr/local/bin", "var", "var/lib", DATA)
        for directory in directories:
            member = tarfile.TarInfo(directory)
            member.type = tarfile.DIRTYPE
            member.mtime = epoch
            member.mode = 0o755
            if directory == DATA:
                member.uid = member.gid = USER
                member.mode = 0o700
            archive.addfile(member)
        for name, path in sorted(files.items()):
            member = tarfile.TarInfo(name)
            member.size = path.stat().st_size
            member.mode = 0o755
            member.mtime = epoch
            with path.open("rb") as src:
                archive.addfile(member, src)
    return stream.getvalue()


def encode(doc):
    return json.dumps(doc, separators=(",", ":"), sort_keys=True).encode()


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def layout(out, config, meta, files, epoch, *, title="Atoll", directories=None):
    blobs = out / "blobs/sha256"
    blobs.mkdir(parents=True)

    def blob(kind, data):
        checksum = sha(data)
        (blobs / checksum.split(":")[1]).write_bytes(data)
        return dict(mediaType=OCI + kind, digest=checksum, size=len(data))

    data = layer(files, epoch, directories=directories)
    created = datetime.fromtimestamp(epoch, UTC).isoformat().replace("+00:00", "Z")
    config["Labels"] = {
        "org.opencontainers.image." + k: v
        for k, v in {
            "source": SOURCE,
            "revision": meta["commit"],
            "version": meta["version"],
            "created": created,
            "licenses": "MIT",
            "title": title,
        }.items()
    }
    spec = dict(
        created=created,
        architecture="amd64",
        os="linux",
        config=config,
        rootfs=dict(type="layers", diff_ids=[sha(data)]),
        history=[dict(created=created, created_by=f"COPY static {title} onto scratch")],
    )
    manifest = dict(
        schemaVersion=2,
        mediaType=OCI + "manifest.v1+json",
        config=blob("config.v1+json", encode(spec)),
        layers=[
            blob("layer.v1.tar+gzip", gzip.compress(data, compresslevel=6, mtime=epoch))
        ],
    )
    image = blob("manifest.v1+json", encode(manifest))
    (out / "oci-layout").write_bytes(encode({"imageLayoutVersion": "1.0.0"}))
    (out / "index.json").write_bytes(
        encode(
            dict(schemaVersion=2, mediaType=OCI + "index.v1+json", manifests=[image])
        )
    )
    return image["digest"], spec["rootfs"]["diff_ids"][0]


def inventory(oci, manifest, layer_id):
    report = json.loads(
        subprocess.check_output(
            ["syft", "oci-dir:" + str(oci.resolve()), "-o", "syft-json"],
            env={**os.environ, "SYFT_CHECK_FOR_APP_UPDATE": "false"},
        )
    )
    tool, source = report["descriptor"], report["source"]["metadata"]
    require(
        tool["name"] == "syft" and tool["version"] == RELEASES["inventory"][0][1],
        "expected the pinned inventory tool",
    )
    require(
        source["manifestDigest"] == manifest
        and source["os"] == "linux"
        and source["architecture"] == "amd64"
        and [entry["digest"] for entry in source["layers"]] == [layer_id],
        "wrong inventory subject or layers",
    )
    require(
        report["distro"] == {} and report["artifacts"] == [],
        "unexpected distribution or package in scratch",
    )
    return dict(
        syft=tool["version"],
        layer=layer_id,
        detected_distribution=None,
        detected_packages=[],
    )


def create(base, dest, meta):
    binary = base / "candidate/atoll"
    check_static(binary)
    return layout(
        dest, image_config(), meta, {"usr/local/bin/atoll": binary}, meta["epoch"]
    )


def contents(directory):
    return {
        p.relative_to(directory).as_posix(): digest(p)
        for p in directory.rglob("*")
        if p.is_file()
    }


def verify(base, meta):
    doc = json.loads((base / "image/image.json").read_text())
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        manifest, layer_id = create(base, root, meta)
        require(
            contents(root) == contents(base / "image/oci"),
            "OCI layout differs from the tested executable",
        )
    require(
        doc["commit"] == meta["commit"]
        and doc["version"] == meta["version"]
        and doc["manifest_digest"] == manifest
        and doc["binary_sha256"] == meta["binary_sha256"]
        and doc["inventory"]["layer"] == layer_id,
        "image receipt mismatch",
    )
    return doc


def build(base):
    import candidate

    meta = candidate.verify(base)
    dest = base / "image/oci"
    manifest, layer_id = create(base, dest, meta)
    receipt = dict(
        manifest_digest=manifest,
        commit=meta["commit"],
        version=meta["version"],
        inventory=inventory(dest, manifest, layer_id),
        platform="linux/amd64",
        user="10001:10001",
        binary_sha256=meta["binary_sha256"],
    )
    candidate.dump(base / "image/image.json", receipt)
    verify(base, meta)
    print("Verified a single-layer static OCI image", manifest)


if __name__ == "__main__":
    import argparse

    import candidate

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=candidate.BASE)
    build(parser.parse_args().base.resolve())
