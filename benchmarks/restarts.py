"""Check distinct receipts, cursor replay and placement during six rolling crashes.

Uses a verified preview download, a private temporary cluster and ephemeral keys.
All network faults and process kills target only the three child processes.
"""

import argparse
import hashlib
import http.client
import json
import os
import sys
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def run(db, Client, AtollError):
    # The ordinary customer can use any peer. Customer x can use peers 2 and 3.

    public, private = "clear", "x"
    counts = {public: 1600, private: 800}
    eligible = {public: [1, 2, 3], private: [2, 3]}
    data = uuid.uuid4().hex
    start = time.monotonic()

    def spent():
        return round(time.monotonic() - start, 3)

    def transport_failure(e):
        if isinstance(e, AtollError) and e.code not in ("53300", "57P03", "08006"):
            raise e
        if spent() > 180:
            raise RuntimeError("cluster never recovered")

    transient = (AtollError, OSError, http.client.HTTPException)

    def app(i, role="writer"):
        return Client(
            f"https://127.0.0.1:{db.port + 11 + (i - 1) * 100}",
            db.auth(i)[role],
            db.home(i) / "ca.pem",
            timeout=2,
        )

    def writer(i, name):
        out = {}
        clients = {p: app(p) for p in eligible[name]}
        where = eligible[name].index(i)
        retries = 0
        for j in range(counts[name]):
            k = i * 100000 + j
            row = {
                "customer_id": name,
                "id": str(k),
                "status": (data if name == private else "open") + "-" + str(k),
            }
            key = str(uuid.uuid4())
            n = 0
            while True:
                target = eligible[name][(where + n) % len(clients)]
                try:
                    result = clients[target].write(
                        "orders", "insert", [row], request_id=key
                    )
                except transient as problem:
                    transport_failure(problem)
                    n += 1
                    retries += 1
                    time.sleep(0.045)
                    continue
                assert result["id"] == key and result["affected"] == 1
                out[key] = (
                    name,
                    str(k),
                    row["status"],
                    result["group"],
                    result["index"],
                )
                break
            # Pace independent applications so the same workload spans every failure.
            time.sleep(0.026 if name == public else 0.048)
        print(
            f"{spent()} {name} writer {i}: {len(out)} confirmed commits, {retries} retries",
            flush=True,
        )
        return out, retries

    def listen(i, name, cursor):
        client = app(i, "reader")
        out = {}
        count = counts[name] * len(eligible[name])
        latest, resumes = 0, 0
        while len(out) < count:
            if spent() > 155:
                raise RuntimeError(("missing events", i, name, len(out)))
            try:
                with client.changes(
                    "orders", cursor=cursor, filter={"customer_id": name}
                ) as source:
                    for item in source:
                        if spent() > 155:
                            raise RuntimeError("stream stalled")
                        if item["kind"] == "ready":
                            cursor = item["cursor"]
                            continue
                        assert item["kind"] == "change", (i, name, item["kind"])
                        assert (
                            len(item["changes"]) == 1
                            and item["changes"][0]["mode"] == "insert"
                        )
                        assert len(item["changes"][0]["rows"]) == 1
                        row = item["changes"][0]["rows"][0]
                        assert row["customer_id"] == name
                        rid = item["request_id"]
                        assert rid not in out and item["index"] > latest
                        latest = item["index"]
                        out[rid] = (
                            name,
                            str(row["id"]),
                            row["status"],
                            item["group"],
                            item["index"],
                        )
                        cursor = item["cursor"]
                        if len(out) == count:
                            break
            except transient as problem:
                transport_failure(problem)
                resumes += 1
                time.sleep(0.06)
        print(
            f"{spent()} {name} subscriber {i}: {len(out)} events, {resumes} reconnects",
            flush=True,
        )
        return out, resumes

    lanes = [(p, name) for name, sites in eligible.items() for p in sites]
    cursors = {}
    for p, name in lanes:
        with app(p, "reader").changes("orders", filter={"customer_id": name}) as src:
            cursors[p, name] = next(src)["cursor"]
    with ThreadPoolExecutor(max_workers=10) as pool:
        receivers = {(i, j): pool.submit(listen, i, j, cursors[i, j]) for i, j in lanes}
        sends = {(i, j): pool.submit(writer, i, j) for i, j in lanes}
        leadership = []
        for step in range(6):
            # Inject failures while both the readers and the writers are active.
            time.sleep(3.8)
            for future in [*sends.values(), *receivers.values()]:
                if future.done():
                    future.result()
            assert any(not f.done() for f in sends.values()), (
                "load ended before last fault"
            )
            groups = db.request(1, "/v1/status")["groups"]
            leader = next(x["leader"] for x in groups if x["id"] == 1)
            node = leader if step < 3 else step - 2
            assert node in (1, 2, 3)
            db.stop(node, kill=True)
            # A single eligible voter cannot commit restricted traffic during this outage.
            time.sleep(1.1)
            db.start(node)
            db.wait_ready(timeout=25)
            leadership.append(
                {"killed": node, "leader": leader, "elapsed_at_ready_seconds": spent()}
            )
            print(f"{spent()} restarted {node}, leader was {leader}", flush=True)
        confirmed = {}
        retries = 0
        for future in sends.values():
            records, attempts = future.result(timeout=105)
            assert confirmed.keys().isdisjoint(records)
            confirmed.update(records)
            retries += attempts
        deliveries, reconnects = 0, 0
        for (i, name), future in receivers.items():
            records, restarts = future.result(timeout=36)
            assert records == {key: r for key, r in confirmed.items() if r[0] == name}
            deliveries += len(records)
            reconnects += restarts
        assert retries > 0 and reconnects >= 6
    for i in db.ids:
        db.stop(i, kill=True)
    db.start_all()
    for i in db.ids:
        rows = app(i).scan("orders", limit=65000)["rows"]
        projected = {(r["customer_id"], str(r["id"]), r["status"]) for r in rows}
        assert len(rows) == len(projected)
        assert projected == {r[:3] for r in confirmed.values() if i in eligible[r[0]]}
        db.request(i, "/v1/admin/backup", {})
    db.stop_all()
    assert not any(
        data.encode() in f.read_bytes() for f in db.home(1).rglob("*") if f.is_file()
    )
    print(
        f"PASS {len(confirmed)} confirmed inserts, {deliveries} verified events, {retries} same-ID retries, {reconnects} cursor reconnects, full crash and post-restart placement",
        flush=True,
    )
    return {
        "commits": len(confirmed),
        "deliveries": deliveries,
        "retries": retries,
        "reconnects": reconnects,
        "interruptions": leadership,
        "seconds": spent(),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--download",
        type=Path,
        default=ROOT / ".dev/download",
        help="output of task release:verify",
    )
    parser.add_argument("--out", type=Path, default=ROOT / ".dev/restarts.json")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python assertions must be enabled")
    files = args.download / "packages"
    binary = (args.download / "candidate/atoll").resolve(strict=True)
    wheel = next(files.glob("atoll_client-*.whl")).resolve(strict=True)
    # Verify both files against the manifests already authenticated by the
    # release verifier. Import the signed Python package directly from the wheel.
    sha = digest(binary)
    client_sha = digest(wheel)
    assert sha == json.loads((files / "provenance.json").read_text())["binary_sha256"]
    assert (
        client_sha
        == json.loads((files / "clients.json").read_text())["clients"][wheel.name]
    )
    sys.path[:0] = [str(wheel), str(ROOT / "tests")]
    os.environ["ATOLL_BIN"] = str(binary)
    import atoll
    from cluster import BINARY, Cluster

    assert Path(atoll.__file__).resolve().is_relative_to(wheel) and BINARY == binary
    with Cluster(3) as db:
        report = run(db, atoll.Client, atoll.AtollError)
    report.update(sha256=sha, wheel_sha256=client_sha)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
