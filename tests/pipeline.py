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
    run()
