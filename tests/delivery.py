"""Run a verified Rust client against three fresh peers. Run from the project root."""

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from benchmark import compare_data
from cluster import BINARY, ROOT, Cluster

sys.path.insert(0, str(ROOT / "scripts/release"))
from candidate import digest
from sdks import unpack


def consumer(package):
    # Only use the signed, verified release SDK. Keep the packaged lockfile
    # and library unmodified. Add an example target in a disposable copy.
    target = ROOT / ".dev/feed-target"
    with tempfile.TemporaryDirectory(prefix="atoll-delivery-") as td:
        unpack(package, Path(td))
        [source] = Path(td).glob("atoll-client-*")
        shutil.copyfile(Path(__file__).with_suffix(".rs"), source / "delivery.rs")
        with (source / "Cargo.toml").open("a") as f:
            f.write(
                '\n[workspace]\n\n[[example]]\nname="delivery"\npath="delivery.rs"\n'
            )
        subprocess.run(
            [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--example",
                "delivery",
                "--manifest-path",
                source / "Cargo.toml",
                "--target-dir",
                target,
            ],
            cwd=ROOT,
            timeout=900,
            check=True,
        )
    return target / "release/examples/delivery"


def buckets(db):
    groups = {}
    for i in range(512):
        name = f"live-{i}"
        info = db.request(
            1, "/v1/placement", {"table": "kv", "values": {"bucket": name}}
        )
        groups.setdefault(info["group"], name)
        if len(groups) == 3:
            return [(name, group) for group, name in groups.items()]
    raise AssertionError("expected three groups")


def measure(args):
    path = consumer(args.client)
    with Cluster(3, server_defaults=args.server_defaults) as db:
        peers = [
            {
                "url": f"https://127.0.0.1:{db.port + (i - 1) * 100 + 11}",
                "ca": str(db.home(i) / "ca.pem"),
                "writer": db.auth(i)["writer"],
                "reader": db.auth(i)["reader"],
            }
            for i in db.ids
        ]
        # Credentials for this run move over stdin and never enter the report.
        setup = {
            "peers": peers,
            "buckets": buckets(db),
            "depth": args.depth,
            "seconds": args.seconds,
        }
        try:
            raw = subprocess.run(
                [path],
                input=json.dumps(setup),
                text=True,
                stdout=subprocess.PIPE,
                timeout=args.seconds + 90,
                check=True,
            )
        except subprocess.SubprocessError:
            db.failure_summary()
            raise
        result = json.loads(raw.stdout)
        assert result["commits"] == result["requests"] * args.depth
        assert result["verified_events"] == result["commits"] * 3
        assert result["seconds"] >= args.seconds
        result.update(
            sha256=digest(BINARY),
            crate_sha256=digest(args.client),
            timing=db.timing(),
            environment="three local processes, loopback TLS, synchronous persistence",
        )
        for i in db.ids:
            db.stop(i, kill=True)
        db.start_all()
        result["verified_after_sigkill"] = compare_data(db, result)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    data = json.dumps(result, indent=2)
    args.out.write_text(data + "\n")
    print(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--server-defaults",
        action="store_true",
        help="Keep the generated node timing settings",
    )
    parser.add_argument(
        "--client",
        required=True,
        type=Path,
        help="Verified atoll-client .crate archive",
    )
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--depth", type=int, default=128)
    parser.add_argument("--seconds", type=int, default=30)
    options = parser.parse_args()
    if not 1 <= options.depth <= 2048 or not 1 <= options.seconds <= 3600:
        parser.error("use a depth of 1..2048 and a duration of 1..3600 seconds")
    measure(options)
