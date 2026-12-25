"""Measure writes through all three entry points and reconcile every replica."""

import argparse
import hashlib
import json
import os
import platform
import struct
import subprocess
from pathlib import Path

from cluster import BINARY, Cluster, eventually


def hex_digest(buckets, writes, insert):
    """Build the complete expected KV snapshot from client acknowledgements."""
    rows = sum(
        (requests if insert else 1) * writes for _, requests in buckets if requests
    )
    hasher = hashlib.sha256(b"atoll-rows-v1\x00" + struct.pack(">IQ", 3, rows))

    def text(value):
        buf = value.encode()
        return struct.pack(">I", len(buf)) + buf

    for name, requests in sorted(buckets, key=lambda p: (len(p[0]), p[0])):
        if not requests:
            continue
        prefix = text(name)
        for batch in range(0 if insert else requests - 1, requests):
            start = batch * writes if insert else 0
            suffix = text(f"atoll-{batch:010}")
            for key in range(start, start + writes):
                hasher.update(prefix + text(str(key)) + suffix)
    return rows, hasher.hexdigest()


def compare_data(cluster, report):
    assert len(report["bucket_requests"]) == report["workers"]
    assert sum(report["bucket_requests"].values()) == report["requests"]
    per_group = {}
    for bucket, count in report["bucket_requests"].items():
        location = cluster.request(
            1, "/v1/placement", {"table": "kv", "values": {"bucket": bucket}}
        )
        assert sorted(location["voters"]) == list(cluster.ids)
        per_group.setdefault(location["group"], []).append((bucket, count))
    size = report["rows_per_transaction"] * report["transactions_per_request"]
    expected = {}
    for group, entries in per_group.items():
        n, digest = hex_digest(entries, size, report["mode"] == "insert")
        expected[group] = {
            "rows": n,
            "sha256": digest,
            "revision": sum(count for _, count in entries)
            * report["transactions_per_request"],
        }
    # An unused shard still needs to be empty. All other keys, values, row
    # counts and logical revisions are derived independently of the server.
    for peer in cluster.ids:
        result = cluster.request(
            peer, "/v1/admin/checksums", {"table": "kv"}, timeout=120
        )
        assert result["algorithm"] == "atoll-rows-v1"
        assert len(result["groups"]) == report["shards"]
        seen = set()
        for actual in result["groups"]:
            group = actual.pop("group")
            assert group not in seen
            seen.add(group)
            reference = expected.get(
                group,
                {"rows": 0, "sha256": hex_digest([], size, False)[1], "revision": 0},
            )
            assert actual == reference, (peer, group, actual, reference)
        assert expected.keys() <= seen
    return expected


def run(args):
    def customize(spec):
        return spec.replace("shards = 3", f"shards = {args.shards}")

    with Cluster(customize=customize, server_defaults=args.server_defaults) as cluster:
        clients = [
            "--home",
            cluster.home(1),
            "bench",
            "--also",
            cluster.home(2),
            "--also",
            cluster.home(3),
        ]
        options = [
            "--workers",
            args.workers,
            "--batch",
            args.batch,
            "--pipeline",
            args.pipeline,
            "--seconds",
            args.seconds,
        ]
        if args.insert:
            options += ["--insert"]
        try:
            proc = subprocess.run(
                [str(BINARY), *map(str, clients + options)],
                stdout=subprocess.PIPE,
                text=True,
                timeout=args.seconds + 120,
                check=True,
            )
        except subprocess.SubprocessError:
            cluster.failure_summary()
            raise
        report = json.loads(proc.stdout)
        report["timing"] = cluster.timing()
        report["sha256"] = hashlib.file_digest(BINARY.open("rb"), "sha256").hexdigest()
        report["hardware"] = {
            "os": platform.system(),
            "machine": platform.machine(),
            "cpus": os.cpu_count(),
        }
        report["environment"] = (
            "three local processes, loopback TLS, synchronous persistence"
        )
        report["shards"] = args.shards
        report["replicas"] = []
        for i in cluster.ids:

            def reconciled(i=i):
                state = cluster.request(i, "/v1/status")
                metrics = state["metrics"]
                if int(metrics["atoll.transactions.committed"]) != report["commits"]:
                    return False
                assert (
                    int(metrics["atoll.rows.written"]) == report["acknowledged_rows"]
                ), metrics
                if args.insert:
                    assert int(metrics["atoll.rows"]) == report["acknowledged_rows"]
                return {
                    "peer": i,
                    "rows": int(metrics["atoll.rows"]),
                    "commits": int(metrics["atoll.transactions.committed"]),
                    "rows_written": int(metrics["atoll.rows.written"]),
                    "leaders": [g["id"] for g in state["groups"] if g["leader"] == i],
                }

            report["replicas"].append(eventually(reconciled, timeout=60))
        # Kill the processes without a clean checkpoint and prove that each
        # voter can reconstruct the final contents after reopening its disk.
        for peer in cluster.ids:
            cluster.stop(peer, kill=True)
        for peer in cluster.ids:
            cluster.start(peer)
        cluster.wait_ready(timeout=120)
        report["verified_after_sigkill"] = compare_data(cluster, report)
    text = json.dumps(report, indent=2)
    if args.out:
        args.out.parent.mkdir(exist_ok=True, parents=True)
        args.out.write_text(text + "\n")
    print(text)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--server-defaults",
        action="store_true",
        help="Keep the generated node timing settings",
    )
    parser.add_argument("--workers", type=int, default=12)
    parser.add_argument("--batch", type=int, default=1024, help="rows per transaction")
    parser.add_argument(
        "--pipeline", type=int, default=1, help="transactions per request"
    )
    parser.add_argument("--shards", type=int, default=3)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--insert", action="store_true")
    parser.add_argument("--out", type=Path)
    run(parser.parse_args())
