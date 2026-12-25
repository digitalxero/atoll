"""Exercise OS processes, network ingress, placement isolation and durable failover."""

import http.client
import socket
import struct
import sys
import uuid

from cluster import ROOT, Cluster, eventually

sys.path.insert(0, str(ROOT / "clients/python"))
from atoll import Client


def networks():
    def provision(spec):
        for i in [1, 2, 3]:
            spec = spec.replace(
                "client_networks = []", f'client_networks = ["127.0.0.{i}/32"]', 1
            )
        return spec

    db = Cluster(customize=provision)
    try:
        for peer in db.ids:
            db.start(peer)
        for i in db.ids:
            eventually(
                lambda i=i: db.request(i, "/v1/status", source=f"127.0.0.{i}")["ready"]
            )
        for i in db.ids:
            other = i % 3 + 1
            try:
                db.request(
                    i,
                    "/v1/status",
                    source=f"127.0.0.{other}",
                    headers={"X-Forwarded-For": f"127.0.0.{i}"},
                )
            except (OSError, http.client.HTTPException):
                pass
            else:
                raise AssertionError("wrong source reached HTTPS")
            for source in (i, other):
                address = ("127.0.0.1", db.port + (i - 1) * 100)
                with socket.create_connection(
                    address, timeout=5, source_address=(f"127.0.0.{source}", 0)
                ) as s:
                    try:
                        s.sendall(struct.pack("!II", 8, 80877103))
                        answer = s.recv(1)
                    except ConnectionResetError:
                        answer = b""
                    assert answer == (b"S" if source == i else b""), answer
        print(
            "All 3 peer network boundaries enforced on PostgreSQL and HTTPS, including with valid credentials"
        )
    finally:
        db.__exit__(None, None, None)


def client(db, i):
    return Client(
        f"https://127.0.0.1:{db.port + 11 + 100 * (i - 1)}",
        db.auth(i)["writer"],
        db.home(i) / "ca.pem",
        timeout=8,
    )


def visible(db, i, customer):
    return client(db, i).scan("orders", {"customer_id": customer})["rows"]


def group(db, i, group_id=1):
    return next(g for g in db.request(i, "/v1/status")["groups"] if g["id"] == group_id)


def check_replication():
    with Cluster() as db:
        secret = "limited-" + uuid.uuid4().hex
        private = {"customer_id": "x", "id": "1", "status": secret}
        saved = client(db, 2).write("orders", "insert", [private])
        assert group(db, 3, saved["group"])["voters"] == [2, 3]
        assert visible(db, 3, "x")[0]["status"] == secret
        assert visible(db, 1, "x") == []
        sizes = (
            "SELECT pg_table_size('orders'), pg_indexes_size('orders'), "
            "pg_total_relation_size('orders'::regclass), pg_database_size(current_database())"
        )
        assert client(db, 1).sql(sizes)["rows"] == [["0", "0", "0", "0"]]
        allowed = client(db, 2).sql(sizes)["rows"]
        assert client(db, 3).sql(sizes)["rows"] == allowed
        data, index, relation, database = map(int, allowed[0])
        assert data > 0 and index > 0 and data + index == relation == database
        for i in db.ids:
            row = {"customer_id": "open", "id": str(i), "status": "accepted"}
            client(db, i).write("orders", "insert", [row])
            assert len(visible(db, i % 3 + 1, "open")) == i
        anonymous = db.request(1, "/v1/status", role=None, expected=401)
        assert anonymous["code"] == "28P01"
        db.request(2, "/v1/status", token=db.auth(1)["admin"], expected=401)
        db.request(
            1,
            "/v1/write",
            {"table": "orders", "mode": "upsert", "rows": [private]},
            expected=403,
        )
        mixed = {
            "table": "orders",
            "mode": "insert",
            "rows": [private, {"customer_id": "poison", "id": 7}],
        }
        assert db.request(2, "/v1/write", mixed, expected=400)["code"] == "0A000"
        assert not visible(db, 1, "poison")
        blocked = client(db, 1)
        assert blocked.sql("SELECT COUNT(*) FROM orders WHERE customer_id=$1", ["x"])[
            "rows"
        ] == [["0"]]
        ranked = "SELECT id FROM (SELECT customer_id,id,row_number() OVER (PARTITION BY customer_id ORDER BY id) AS n FROM orders) q WHERE customer_id=$1 AND n=1"
        assert blocked.sql(ranked, ["x"])["rows"] == []
        assert client(db, 3).sql(ranked, ["x"])["rows"] == [[str(private["id"])]]
        with blocked.changes("orders", snapshot=True) as stream:
            while True:
                event = next(stream)
                assert secret not in str(event)
                if event["kind"] == "ready":
                    break
            client(db, 3).write(
                "orders", "upsert", [{**private, "status": secret + "-2"}]
            )
            client(db, 2).write(
                "orders",
                "update",
                [{"customer_id": "open", "id": 1, "status": "updated"}],
            )
            update = next(stream)
            assert update["changes"][0]["rows"][0]["status"] == "updated"
        # The restricted group's cursor is invalid on the excluded replica.
        cursor = client(db, 2).scan("orders")["cursor"]
        assert (
            db.request(1, "/v1/changes/orders?cursor=" + cursor, expected=400)["code"]
            == "22023"
        )
        print(
            "All peers read and wrote. The restricted row remained outside peer 1 queries and subscriptions"
        )

        leader = eventually(lambda: group(db, 1)["leader"])
        new_leader = next(p for p in db.ids if p != leader)
        db.request(
            leader, "/v1/admin/transfer", {"group": 1, "to": new_leader}, expected=202
        )
        eventually(lambda: all(group(db, i)["leader"] == new_leader for i in db.ids))
        db.stop(new_leader, kill=True)
        remaining = [i for i in db.ids if i != new_leader]
        eventually(lambda: all(group(db, i)["leader"] in remaining for i in remaining))
        row = {"customer_id": "open", "id": "6", "status": "after failure"}
        rid = uuid.uuid4()
        receipt = client(db, remaining[0]).write(
            "orders", "insert", [row], request_id=rid
        )
        assert (
            client(db, remaining[1]).write("orders", "insert", [row], request_id=rid)
            == receipt
        )
        for i in remaining:
            db.request(i, "/v1/admin/checkpoint", {})
        db.start(new_leader)
        db.wait_ready()
        eventually(lambda: len(visible(db, new_leader, "open")) == 4)
        assert (
            client(db, new_leader).write("orders", "insert", [row], request_id=rid)
            == receipt
        )
        assert visible(db, 3, "x")[0]["status"] == secret + "-2"
        print(
            "Leader transfer, SIGKILL, quorum write, log compaction, snapshot catch-up and retry verified"
        )

        db.stop(2, kill=True)
        db.stop(3, kill=True)
        eventually(
            lambda: db.request(1, "/health/ready", role=None, expected=None)[0] == 503
        )
        db.request(1, "/health/live", role=None)
        db.request(1, "/v1/scan", {"table": "orders"}, expected=503)
        db.request(
            1,
            "/v1/write",
            {"table": "orders", "mode": "upsert", "rows": [row]},
            expected=503,
        )
        db.stop(1, kill=True)
        db.start_all()
        for i in db.ids:
            assert len(visible(db, i, "open")) == 4
            db.request(i, "/v1/admin/checkpoint", {})
        assert visible(db, 1, "x") == []
        assert visible(db, 2, "x")[0]["status"] == secret + "-2"
        db.stop_all()
        for i in db.ids:
            assert secret.encode() not in (db.root / f"{i}.log").read_bytes()
            present = any(
                secret.encode() in f.read_bytes() for f in db.home(i).glob("*.redb")
            )
            assert present is (i in (2, 3)), i
        assert not (db.home(1) / f"group-{saved['group']}.redb").exists()
        print(
            "Minority refused traffic. Full restart preserved committed data, membership and on-disk exclusion"
        )


if __name__ == "__main__":
    networks()
    check_replication()
