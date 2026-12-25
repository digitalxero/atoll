#!/usr/bin/env python3
"""Package the four clients and qualify independent applications against the candidate."""

import argparse
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile
import zlib
from pathlib import Path, PurePosixPath

import candidate
from candidate import BASE, ROOT, digest, dump, require

GO_MODULE = "gitlab.com/digitalxero/atoll/clients/go"


def names(version):
    match = re.fullmatch(r"(\d+\.\d+\.\d+)-preview\.([1-9]\d*)", version)
    require(match, "preview release required")
    py = f"{match[1]}a{match[2]}"
    return {
        "python": f"atoll_client-{py}-py3-none-any.whl",
        "typescript": f"digitalxero-atoll-{version}.tgz",
        "go": f"atoll-go-{version}.tar.gz",
        "rust": f"atoll-client-{version}.crate",
    }


def verify_archive(artifact):
    # Tar readers can stop after the last member and silently accept a
    # tail from a previous build. Require one complete, bounded gzip member.
    decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
    total = 0
    with artifact.open("rb") as source:
        while data := source.read(65536):
            try:
                total += len(decoder.decompress(data, 128 * 1024**2 + 1 - total))
            except zlib.error as error:
                raise ValueError("invalid gzip stream in " + artifact.name) from error
            require(total <= 128 * 1024**2, "oversized SDK archive")
            require(not decoder.unused_data, "trailing bytes after SDK archive")
    require(decoder.eof, "truncated SDK archive")


def unpack(artifact, workspace):
    verify_archive(artifact)
    with tarfile.open(artifact) as archive:
        candidate.unpack_source(archive, workspace)


def go_sources(artifact, project, meta):
    # A tree-only git archive uses the wall clock. Repack its committed
    # contents with the same fixed modes and timestamp as the server.
    tree = subprocess.check_output(
        ["git", "archive", "--format=tar", meta["commit"] + ":clients/go"], cwd=ROOT
    )
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp) / "source"
        root.mkdir()
        with tarfile.open(fileobj=io.BytesIO(tree)) as archive:
            candidate.unpack_source(archive, root)
        entries = (
            (p.relative_to(root).as_posix(), p.read_bytes())
            for p in sorted(root.rglob("*"))
            if p.is_file()
        )
        output = Path(tmp) / artifact.name
        candidate.write_archive(output, project + "/", entries, meta["epoch"])
        shutil.copyfile(output, artifact)


def wheel_entries(source):
    items = source.infolist()
    names = {item.filename for item in items}
    require(
        len(names) == len(items)
        and {"atoll/__init__.py", "atoll/py.typed"} <= names
        and sum(name.endswith(".dist-info/RECORD") for name in names) == 1
        and sum(i.file_size for i in items) <= 128 * 1024**2,
        "invalid Python client contents",
    )
    for item in items:
        path = PurePosixPath(item.filename)
        require(
            path.parts
            and not path.is_absolute()
            and ".." not in path.parts
            and "\\" not in item.filename
            and item.filename == path.as_posix()
            and not item.is_dir(),
            "invalid wheel path",
        )
    return items


def normalize_wheel(artifact, epoch):
    # pip builds from the runner's working tree. Its umask and the checkout
    # modes otherwise leak into ZIP metadata, including group/world write.
    # Only the ZIP envelope changes. RECORD covers the original file bytes.
    with tempfile.TemporaryDirectory() as tmp:
        output = Path(tmp) / artifact.name
        with zipfile.ZipFile(artifact) as source, zipfile.ZipFile(output, "x") as dest:
            for item in wheel_entries(source):
                entry = zipfile.ZipInfo(item.filename, time.gmtime(epoch)[:6])
                entry.create_system = 3
                entry.external_attr = 0o100644 << 16
                dest.writestr(
                    entry, source.read(item), compress_type=zipfile.ZIP_DEFLATED
                )
        shutil.copyfile(output, artifact)


def verify_wheel(artifact):
    with zipfile.ZipFile(artifact) as z:
        for item in wheel_entries(z):
            require(
                item.external_attr >> 16 == 0o100644, "unexpected wheel permissions"
            )
        require(z.testzip() is None, "invalid wheel CRC")


def check(base, sdk, meta, work, artifact, *, build):
    src = ROOT / "clients" / sdk
    env = {
        **os.environ,
        "SOURCE_DATE_EPOCH": str(meta["epoch"]),
        "ATOLL_BIN": str(base / "candidate/atoll"),
        "GOWORK": "off",
    }
    env.pop("NODE_PATH", None)
    env.pop("PYTHONPATH", None)

    def run(*args, cwd=work):
        subprocess.run(args, env=env, cwd=cwd, check=True, timeout=900)

    def live(*args):
        run(sys.executable, ROOT / "tests/installed.py", *args)

    if sdk == "go":
        project = "atoll-go-" + meta["version"]
        if build:
            go_sources(artifact, project, meta)
        unpack(artifact, work)
        shutil.copyfile(work / project / "client_test.go", work / "client_test.go")
        run("go", "mod", "init", "example.com/consumer")
        run("go", "mod", "edit", f"-replace={GO_MODULE}=./{project}")
        run("go", "mod", "tidy")
        live("go", "test", "-race", "-count=1", "-v", ".")
    elif sdk == "python":
        if build:
            run(
                sys.executable,
                "-m",
                "pip",
                "wheel",
                "--no-deps",
                "--wheel-dir",
                artifact.parent,
                src,
            )
            normalize_wheel(artifact, meta["epoch"])
        verify_wheel(artifact)
        run(
            sys.executable,
            "-m",
            "pip",
            "--isolated",
            "install",
            "--no-index",
            "--no-deps",
            "--target",
            work,
            artifact,
        )
        shutil.copyfile(src / "test_client.py", work / "test_client.py")
        require((work / "atoll/py.typed").exists(), "missing Python type information")
        live(sys.executable, "-S", "-m", "unittest", "-v", "test_client")
    elif sdk == "typescript":
        if build:
            run("npm", "pack", "--pack-destination", artifact.parent, cwd=src)
        verify_archive(artifact)
        (work / "package.json").write_text(
            '{"name":"consumer","type":"module","private":true}'
        )
        run(
            "npm",
            "install",
            "--ignore-scripts",
            "--no-fund",
            "--no-audit",
            "--offline",
            artifact,
        )
        shutil.copyfile(src / "tests/live.test.mjs", work / "live.test.mjs")
        (work / "consumer.ts").write_text(
            'import { Client } from "@digitalxero/atoll";\n'
            'export function watch(db: Client) { return db.changes("orders", {snapshot:true}) }\n'
        )
        run(
            src / "node_modules/.bin/tsc",
            "--strict",
            "--module",
            "nodenext",
            "--noEmit",
            "consumer.ts",
        )
        live("node", "--test", "live.test.mjs")
    elif sdk == "rust":
        target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
        env["CARGO_TARGET_DIR"] = str(target)
        if build:
            # Cargo 1.93 can retain the tail of a longer previous crate
            # under package/tmp-crate when rebuilding a preview in place.
            with tempfile.TemporaryDirectory() as pristine:
                run(
                    "cargo",
                    "package",
                    "--locked",
                    "--no-verify",
                    "--target-dir",
                    pristine,
                    "-p",
                    "atoll-client",
                    cwd=ROOT,
                )
                shutil.copyfile(Path(pristine) / "package" / artifact.name, artifact)
        unpack(artifact, work)
        crate = artifact.stem
        git = json.loads((work / crate / ".cargo_vcs_info.json").read_text())["git"]
        require(
            git.get("sha1") == meta["commit"] and not git.get("dirty"),
            "wrong crate revision",
        )
        shutil.copyfile(work / crate / "Cargo.lock", work / "Cargo.lock")
        (work / "src").mkdir()
        shutil.copyfile(ROOT / "tests/consumer.rs", work / "src/main.rs")
        (work / "Cargo.toml").write_text(
            '[package]\nname="atoll-consumer"\nversion="0.0.1"\nedition="2024"\n'
            '[dependencies]\nfutures="0.3"\nserde_json="1"\n'
            'tokio={version="1",features=["rt-multi-thread","macros"]}\n'
            f'atoll-client={{path="{crate}",version="={meta["version"]}"}}\n'
        )
        run("cargo", "build")
        live(target / "debug/atoll-consumer")


def qualify(base, sdk, *, downloaded=None):
    meta = candidate.verify(base)
    name = names(meta["version"])[sdk]
    path = base / "sdks" / sdk
    if downloaded is None:
        path.mkdir(parents=True, exist_ok=True)
        (path / "checks.json").unlink(missing_ok=True)
    artifact = (downloaded or path) / name
    before = digest(artifact) if downloaded else None
    with tempfile.TemporaryDirectory() as tmp:
        check(base, sdk, meta, Path(tmp), artifact, build=downloaded is None)
    checksum = digest(artifact)
    require(candidate.verify(base) == meta, "candidate changed")
    if downloaded:
        require(before == checksum, "download changed")
    else:
        dump(path / "checks.json", dict(subject=meta, name=name, sha256=checksum))
    print(f"PASS {name} {checksum}")


def copy_verified(base, destination, meta):
    evidence = {}
    for sdk, name in names(meta["version"]).items():
        folder = base / "sdks" / sdk
        proof = json.loads((folder / "checks.json").read_text())
        checksum = digest(folder / name)
        require(
            proof == dict(subject=meta, name=name, sha256=checksum),
            f"unqualified {sdk} package",
        )
        if sdk == "python":
            verify_wheel(folder / name)
        else:
            verify_archive(folder / name)
        shutil.copyfile(folder / name, destination / name)
        evidence[name] = checksum
    dump(destination / "clients.json", dict(subject=meta, clients=evidence))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", type=Path, default=BASE)
    parser.add_argument("--downloaded", type=Path)
    parser.add_argument(
        "clients", nargs="+", choices=["python", "go", "typescript", "rust"]
    )
    args = parser.parse_args()
    for lang in args.clients:
        qualify(
            args.base.resolve(),
            lang,
            downloaded=args.downloaded.resolve() if args.downloaded else None,
        )
