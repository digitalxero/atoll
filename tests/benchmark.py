"""Measure writes through all three entry points and reconcile every replica."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess

from cluster import BINARY, Cluster, eventually


def run(args):
    def customize(spec):
        return spec.replace("shards = 3", f"shards = {args.shards}")

    with Cluster(customize=customize) as cluster:
        clients = ["--home", cluster.home(1), "bench", "--also", cluster.home(2), "--also", cluster.home(3)]
        options = ["--workers", args.workers, "--batch", args.batch, "--pipeline", args.pipeline,
                   "--seconds", args.seconds]
        if args.insert:
            options += ["--insert"]
        proc = subprocess.run([str(BINARY), *map(str, clients + options)], stdout=subprocess.PIPE,
                              text=True, timeout=args.seconds+120, check=True)
        report = json.loads(proc.stdout)
        report["sha256"] = hashlib.file_digest(BINARY.open("rb"), "sha256").hexdigest()
        report["hardware"] = {"os":platform.system(), "machine":platform.machine(), "cpus":os.cpu_count()}
        report["environment"] = "three local processes, loopback TLS, synchronous persistence"
        report["shards"] = args.shards
        report["replicas"] = []
        for i in cluster.ids:
            def reconciled():
                state = cluster.request(i, "/v1/status")
                metrics = state["metrics"]
                if int(metrics["atoll.transactions.committed"]) != report["commits"]:
                    return False
                assert int(metrics["atoll.rows.written"]) == report["acknowledged_rows"], metrics
                if args.insert:
                    assert int(metrics["atoll.rows"]) == report["acknowledged_rows"]
                return {"peer":i, "rows":int(metrics["atoll.rows"]),
                        "commits":int(metrics["atoll.transactions.committed"]),
                        "rows_written":int(metrics["atoll.rows.written"]),
                        "leaders":[g["id"] for g in state["groups"] if g["leader"] == i]}
            report["replicas"].append(eventually(reconciled, timeout=60))
    text = json.dumps(report, indent=2)
    if args.out:
        args.out.parent.mkdir(exist_ok=True, parents=True)
        args.out.write_text(text+"\n")
    print(text)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--workers", type=int, default=12)
    parser.add_argument("--batch", type=int, default=1024, help="rows per transaction")
    parser.add_argument("--pipeline", type=int, default=1, help="transactions per request")
    parser.add_argument("--shards", type=int, default=3)
    parser.add_argument("--seconds", type=int, default=10)
    parser.add_argument("--insert", action="store_true")
    parser.add_argument("--out", type=Path)
    run(parser.parse_args())
