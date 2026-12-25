"""Recompute all published row digests using the client workload and a verified release."""

import argparse
import hashlib
import json
import math
import statistics
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from benchmark import hex_digest


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def positive(value):
    return math.isfinite(value) and value > 0


def group(bucket, shards):
    # The default examples reserve group 2 for restricted orders. The
    # first KV shard shares group 1. Other shards start at group 3.
    h = 0xCBF29CE484222325
    for byte in bucket.encode():
        h = ((h ^ byte) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    index = h % shards
    return str(index + 2 if index else 1)


def buckets(report, depth, vm):
    if not vm:
        return report["bucket_requests"]
    result = {}
    peers = report["entry_points"]
    require(sorted(p["peer"] for p in peers) == [1, 2, 3], "entry points")
    for peer in peers:
        names = peer["buckets"]
        require(len(names) == 3, "worker count on VM")
        require(result.keys().isdisjoint(names), "repeated bucket")
        require(sum(names.values()) == peer["requests"], "per-peer requests")
        require(peer["commits"] == peer["requests"] * depth, "per-peer receipts")
        require(positive(peer["p95_request_ms"]), "per-peer latency")
        require(10 <= peer["seconds"] <= report["seconds"] + 0.001, "VM duration")
        result.update(names)
    return result


def verify(path, sha, crate, mode, depth, workers, shards, seconds):
    r = json.loads(path.read_text())
    vm = path.stem == "guests"
    live = path.stem in ("live", "live-observed", "live-defaults")
    require(r["sha256"] == sha, "server digest")
    require(r["peers"] == 3 and r["shards"] == shards, "topology")
    require(r["mode"] == mode and r["workers"] == workers, "workload")
    require(r["rows_per_transaction"] == 1, "rows per transaction")
    require(r["transactions_per_request"] == depth, "pipeline depth")
    require(positive(r["seconds"]) and r["seconds"] >= seconds, "duration")
    per_bucket = buckets(r, depth, vm)
    require(len(per_bucket) == workers, "worker count")
    grouped = defaultdict(list)
    for key, count in per_bucket.items():
        require(type(count) is int and count > 0, "invalid request count")
        grouped[group(key, shards)].append((key, count))
    require(len(grouped) == shards, "inactive shard")
    requests = sum(per_bucket.values())
    commits = requests * depth
    require(r["commits"] == commits, "receipt count")
    rate = commits / r["seconds"]
    require(math.isclose(r["transactions_per_second"], rate), "commit rate")
    if not vm:
        require(r["requests"] == requests, "request count")
        require(r["acknowledged_rows"] == commits, "affected rows")
        latency = r["round_milliseconds" if live else "request_milliseconds"]
        values = [latency[p] for p in ("p50", "p95", "p99", "max")]
        require(
            all(map(positive, values)) and values == sorted(values),
            "latency percentiles",
        )
        require(values[-1] <= r["seconds"] * 1000 + 0.001, "maximum request latency")
    if live:
        require(r["crate_sha256"] == crate, "Rust client digest")
        require(r["subscriptions"] == 9 and r["events_per_write"] == 3, "feeds")
        require(r["verified_events"] == 3 * commits, "deliveries")
        require(math.isclose(r["events_per_second"], rate * 3), "delivery rate")
    elif not vm:
        require(math.isclose(r["rows_per_second"], rate), "row rate")
        require(sorted(p["peer"] for p in r["replicas"]) == [1, 2, 3], "voters")
        for voter in r["replicas"]:
            require(voter["commits"] == voter["rows_written"] == commits, "totals")
            rows = commits if mode == "insert" else workers * depth
            require(voter["rows"] == rows, "voter rows")
    expected = {}
    for gid, entries in grouped.items():
        n, value = hex_digest(entries, depth, mode == "insert")
        revision = depth * sum(count for _, count in entries)
        expected[gid] = {"rows": n, "revision": revision, "sha256": value}
    require(r["verified_after_sigkill"] == expected, "per-shard contents")
    print(
        f"{path.name:14} {commits:>12,} commits   {rate:>9,.0f}/s   {shards} digests OK"
    )
    return rate


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--download", type=Path, default=ROOT / ".dev/download")
    args = p.parse_args()
    # Use the output of task release:verify. This audit does not authenticate
    # arbitrary input files or replace signature verification.
    sha = digest(args.download / "candidate/atoll")
    version = json.loads((args.download / "packages/provenance.json").read_text())[
        "version"
    ]
    require(version == "0.1.0-preview.1", "expected the first developer preview")
    crate = digest(args.download / "packages" / f"atoll-client-{version}.crate")
    folder = Path(__file__).with_name("v" + version)

    def check(name, *args):
        try:
            return verify(folder / f"{name}.json", sha, crate, *args)
        except ValueError as err:
            raise ValueError(f"{name}: {err}") from err

    for workload, depth in [("single", 1), ("insert", 1024)]:
        rates = [
            check(workload + n, "insert", depth, 18, 6, 10) for n in ["", "2", "3"]
        ]
        print(f"{workload} median {statistics.median(rates):,.0f} writes/s")
    check("steady", "upsert", 1024, 18, 6, 60)
    for name in ("live-observed", "live-defaults", "live"):
        check(name, "upsert", 1024, 3, 3, 60)
    check("guests", "insert", 1024, 9, 3, 10)
    restarts = json.loads((folder / "restarts.json").read_text())
    wheel = next((args.download / "packages").glob("atoll_client-*.whl"))
    require(restarts["sha256"] == sha, "restart test executable")
    require(restarts["wheel_sha256"] == digest(wheel), "restart test client")
    require(restarts["commits"] == 4800 + 1600, "restart test inserts")
    require(restarts["deliveries"] == 4800 * 3 + 1600 * 2, "restart test deliveries")
    events = restarts["interruptions"]
    require(len(events) == 6, "restart count")
    times = [e["elapsed_at_ready_seconds"] for e in events]
    require(all(map(positive, times)) and sorted(set(times)) == times, "restart order")
    require(
        positive(restarts["seconds"]) and times[-1] < restarts["seconds"],
        "restart duration",
    )
    require(all(e["leader"] in (1, 2, 3) for e in events), "leader identity")
    require(all(e["killed"] == e["leader"] for e in events[:3]), "leader restarts")
    require([e["killed"] for e in events[3:]] == [1, 2, 3], "voter restarts")
    require(restarts["retries"] > 0 and restarts["reconnects"] >= 6, "retries")
    print("restarts.json  6 interruptions, client and server digests and totals OK")


if __name__ == "__main__":
    main()
