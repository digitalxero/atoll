"""Independent write outcomes, delivery and replay in a single Raft frame."""

import uuid

from cluster import Cluster
from failover import client


def write(n, *, customer="demo", expect=None):
    return {
        "table": "orders",
        "mode": "insert",
        "request_id": str(uuid.uuid4()),
        "expect": expect,
        "rows": [{"customer_id": customer, "id": str(n), "status": "received"}],
    }


def subscriptions():
    with Cluster() as db:
        a, b, c = (client(db, i) for i in db.ids)
        key = {"customer_id": "x"}
        db.request(1, "/v1/changes/orders", {"filter": key}, expected=403)
        for bad in [{"status": "mutable"}, {"customer_id": None}]:
            db.request(2, "/v1/changes/orders", {"filter": bad}, expected=400)
        b.write("orders", "insert", [{**key, "id": "17"}])
        a.write("orders", "insert", [{"customer_id": "outside", "id": "17"}])
        with b.changes("orders", filter=key, snapshot=True) as feed:
            initial = next(feed)
            assert initial["kind"] == "snapshot" and len(initial["rows"]) == 1
            assert initial["rows"][0]["customer_id"] == "x"
            cursor = next(feed)["cursor"]
            a.write("orders", "insert", [{"customer_id": "outside", "id": "19"}])
            c.sql("update orders set status='packing' where customer_id='x' and id=17")
            c.write("orders", "delete", [{**key, "id": "17"}])
            updates = [next(feed), next(feed)]
            assert updates[0]["changes"][0]["rows"][0]["status"] == "packing"
            assert updates[1]["changes"][0]["mode"] == "delete"
        with c.changes("orders", filter=key, cursor=cursor) as feed:
            assert [next(feed), next(feed)] == updates
            assert next(feed)["kind"] == "ready"
        for altered in [{}, {"customer_id": "outside"}, {**key, "id": "17"}]:
            db.request(
                2,
                "/v1/changes/orders",
                {"filter": altered, "cursor": cursor},
                expected=400,
            )
        db.request(2, "/v1/changes/orders?cursor=" + cursor, expected=400)
        with b.changes("orders", filter={"id": 23}) as feed:
            before = next(feed)["cursor"]
            a.write(
                "orders",
                "insert",
                [{"customer_id": "a", "id": 23}, {"customer_id": "b", "id": 24}],
            )
            event = next(feed)
            rows = event["changes"][0]["rows"]
            assert len(rows) == 1 and rows[0]["id"] == "23"
        with c.changes("orders", filter={"id": "23"}, cursor=before) as feed:
            assert next(feed) == event and next(feed)["kind"] == "ready"
        print(
            "Key-filtered subscriptions verified placement, mixed batches, SQL, deletes, same-scope replay and cursor isolation"
        )


def run():
    with Cluster() as db:
        first = client(db, 1)
        second = client(db, 2)
        third = client(db, 3)
        pipeline = [
            write(1),
            write(1),
            write(2, expect=1),
            write(9, expect=1),
            write(3),
        ]
        with second.changes("orders") as events:
            cursor = next(events)["cursor"]
            reply = db.request(3, "/v1/pipeline", {"writes": pipeline})["results"]
            assert [op["request_id"] for op in pipeline] == [res["id"] for res in reply]
            assert [r.get("index", r.get("code")) for r in reply] == [
                1,
                "23505",
                2,
                "40001",
                3,
            ], reply
            changes = [next(events) for _ in range(3)]
        assert [e["index"] for e in changes] == [1, 2, 3]
        assert db.request(1, "/v1/pipeline", {"writes": pipeline})["results"] == reply
        for peer in [first, second, third]:
            assert len(peer.scan("orders")["rows"]) == 3
        with third.changes("orders", cursor=cursor) as history:
            assert [next(history) for _ in range(3)] == changes
            assert next(history)["kind"] == "ready"
        with second.changes("orders", cursor=changes[0]["cursor"]) as history:
            assert [next(history) for _ in range(2)] == changes[1:]
            assert next(history)["kind"] == "ready"
        db.request(
            1,
            "/v1/pipeline",
            {"writes": [write(4), write(5, customer="x")]},
            expected=403,
        )
        db.request(
            2,
            "/v1/pipeline",
            {"writes": [write(4), write(5, customer="x")]},
            expected=400,
        )
        assert not third.scan("orders", {"id": "4"})["rows"]
        # A filtered scan reads just one placement. Its cursor still needs
        # to cover every group visible to the peer's table-wide feed.
        filtered = third.scan("orders", {"customer_id": "x"})
        assert not filtered["rows"] and len(filtered["revisions"]) == 1
        with second.changes("orders", cursor=filtered["cursor"]) as history:
            assert next(history)["kind"] == "ready"
        hidden = first.scan("orders", {"customer_id": "x"})
        assert not hidden["rows"] and not hidden["revisions"]
        with first.changes("orders", cursor=hidden["cursor"]) as local:
            assert next(local)["kind"] == "ready"
        db.request(1, "/v1/changes/orders?cursor=" + filtered["cursor"], expected=400)
        more = [write(i) for i in range(10, 2058)]
        with second.changes("orders") as events:
            assert next(events)["kind"] == "ready"
            output = db.request(1, "/v1/pipeline", {"writes": more})["results"]
            for r in output:
                assert next(events)["index"] == r["index"]
        for i in db.ids:
            db.request(i, "/v1/admin/checkpoint", {})
        db.stop_all()
        db.start_all()
        assert db.request(2, "/v1/pipeline", {"writes": more})["results"] == output
        assert db.request(3, "/v1/pipeline", {"writes": pipeline})["results"] == reply
        assert third.sql("select count(*) from orders")["rows"] == [["2051"]]
        for _ in range(2):
            more = [write(i) for i in range(2100, 4148)]
            for w in more:
                w["mode"] = "upsert"
            db.request(3, "/v1/pipeline", {"writes": more})
        assert (
            db.request(2, "/v1/changes/orders?cursor=" + cursor, expected=410)["code"]
            == "72000"
        )
        print(
            "Pipelined constraint failures, conditional writes, replay, lag notification and durable retries passed"
        )


if __name__ == "__main__":
    subscriptions()
    run()
