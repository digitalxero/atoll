"""Test overlapping residency rules, concurrent inserts and leader loss on six peers."""

import subprocess
import sys
import uuid
from concurrent.futures import ThreadPoolExecutor

from cluster import ROOT, Cluster, eventually
from failover import client, group

sys.path.insert(0, str(ROOT / "clients/python"))
from atoll import AtollError


def topology(spec):
    # Peers 1 and 5 share a provider. Peers 4 and 6 are independent data centers.
    spec = spec.replace(
        'name = "rack4"\nprovider = "private"\nregion = "local"',
        'name = "virginia"\nprovider = "aws"\nregion = "us-east-1"',
    ).replace(
        'name = "rack5"\nprovider = "private"\nregion = "local"',
        'name = "london"\nprovider = "private"\nregion = "london-dc"',
    )
    rules = """[[tables.exclude]]
field = "id"
equals = "7"
providers = []
regions = ["london-dc"]
peers = []

[[tables.exclude]]
field = "customer_id"
equals = "y"
providers = []
regions = []
peers = [3]

"""
    return spec.replace('[[tables]]\nname = "kv"', rules + '[[tables]]\nname = "kv"')


def insert(db, peer, row):
    try:
        client(db, peer).write("orders", "insert", [row])
    except AtollError as exc:
        assert exc.code == "23505", exc.code
        return None
    return row["status"]


def validate(db, records):
    for peer in db.ids:
        allowed = {marker for marker, voters, _ in records if peer in voters}
        user = client(db, peer)
        assert {r["status"] for r in user.scan("orders")["rows"]} == allowed
        stdout = subprocess.run(
            [
                "psql",
                "-X",
                "-At",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                "SELECT status FROM orders",
            ],
            env=db.pg_env(peer, reader=True),
            text=True,
            capture_output=True,
            check=True,
            timeout=12,
        ).stdout
        assert set(stdout.splitlines()) == allowed, peer
        with user.changes("orders", snapshot=True) as stream:
            messages = []
            for event in stream:
                if event["kind"] == "ready":
                    break
                messages.append(event)
            else:
                raise AssertionError("no ready event")
        for key, voters, gid in records:
            assert (key in str(messages)) == (peer in voters), (peer, gid)
        sums = db.request(peer, "/v1/admin/checksums", {"table": "orders"})
        assert {g["group"] for g in sums["groups"] if g["rows"]} == {
            gid for _, voters, gid in records if peer in voters
        }


def test():
    scenarios = [
        ("open", 1, [1, 2, 3, 4, 5, 6]),
        ("open", 7, [1, 2, 3, 4, 5]),
        ("y", 1, [1, 2, 4, 5, 6]),
        ("y", 7, [1, 2, 4, 5]),
        ("x", 1, [2, 3, 4, 6]),
        ("x", 7, [2, 3, 4]),
    ]
    with Cluster(6, customize=topology) as db:
        records = []
        for customer, key, voters in scenarios:
            values = {"customer_id": customer, "id": str(key)}
            groups = set()
            for i in db.ids:
                location = db.request(
                    i, "/v1/placement", {"table": "orders", "values": values}
                )
                assert (
                    location["local"] == (i in voters) and location["voters"] == voters
                )
                groups.add(location["group"])
                if i not in voters:
                    db.request(
                        i,
                        "/v1/write",
                        {"table": "orders", "mode": "insert", "rows": [values]},
                        expected=403,
                    )
                    for route in ("checksums", "backup"):
                        request = {"groups": [location["group"]]}
                        if route == "checksums":
                            request["table"] = "orders"
                        db.request(i, "/v1/admin/" + route, request, expected=403)
            assert len(groups) == 1
            with ThreadPoolExecutor(max_workers=len(voters)) as pool:
                attempts = [
                    pool.submit(
                        insert,
                        db,
                        i,
                        {**values, "status": "marker-" + uuid.uuid4().hex},
                    )
                    for i in voters
                ]
                winners = [f.result(timeout=12) for f in attempts]
            successful = [v for v in winners if v]
            assert len(successful) == 1
            records.append((successful[0], voters, groups.pop()))
        validate(db, records)
        print(
            "PASS 6 peers, 6 voter sets, 27 inserts on 6 keys, one winner per key and 21 duplicate errors"
        )
        gid = records[-1][2]
        leader = eventually(lambda: group(db, 2, gid)["leader"])
        db.stop(leader, kill=True)
        survivors = [i for i in (2, 3, 4) if i != leader]
        eventually(
            lambda: all(group(db, i, gid)["leader"] in survivors for i in survivors)
        )
        marker = "updated-" + uuid.uuid4().hex
        payload = [{"customer_id": "x", "id": "7", "status": marker}]
        request = uuid.uuid4()
        reply = client(db, survivors[0]).write(
            "orders", "update", payload, request_id=request
        )
        assert reply["group"] == gid
        assert (
            client(db, survivors[1]).write(
                "orders", "update", payload, request_id=request
            )
            == reply
        )
        for i in survivors:
            db.request(i, "/v1/admin/checkpoint", {})
        db.start(leader)
        db.wait_ready()
        assert (
            client(db, leader).write("orders", "update", payload, request_id=request)
            == reply
        )
        records[-1] = (marker, [2, 3, 4], gid)
        validate(db, records)
        print(
            "PASS restricted leader killed, write and retry on remaining voters, compacted replica catch-up"
        )
        for i in db.ids:
            db.request(i, "/v1/admin/checkpoint", {})
            db.request(i, "/v1/admin/backup", {})
        for i in db.ids:
            db.stop(i, kill=True)
        db.start_all()
        validate(db, records)
        db.stop_all()
        for i in db.ids:
            logs = (db.root / f"{i}.log").read_bytes()
            for key, voters, group_id in records:
                assert key.encode() not in logs
                disk = db.home(i) / f"group-{group_id}.redb"
                assert disk.exists() == (i in voters)
                for path in [
                    db.home(i).glob("*.redb"),
                    db.home(i).glob("backups/*/*.atoll"),
                ]:
                    present = any(key.encode() in file.read_bytes() for file in path)
                    assert present == (i in voters), (i, group_id)
        print(
            "PASS scans, PostgreSQL, snapshot feeds, backups, group files and checksums before/after full SIGKILL"
        )


if __name__ == "__main__":
    test()
