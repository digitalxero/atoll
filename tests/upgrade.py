"""Exercise a rolling transition from a previous Atoll executable.

Run on disposable data only. An arbitrary old version isn't necessarily
compatible. Use this test to decide whether to permit a rolling transition.
"""

import argparse
import uuid
from pathlib import Path

from cluster import Cluster, eventually
from failover import client, group


def run(previous):
    db = Cluster()
    try:
        for peer in db.ids:
            db.start(peer, previous)
        db.wait_ready()
        clients = {peer: client(db, peer) for peer in db.ids}
        marker = uuid.uuid4().hex
        private = {"customer_id": "x", "id": "901", "status": marker}
        clients[2].write("orders", "insert", [private])
        for peer in db.ids:
            db.request(peer, "/v1/admin/checkpoint", {})
        clients[1].write(
            "orders",
            "insert",
            [{"customer_id": "test", "id": "17", "status": "before"}],
        )
        before = clients[2].scan("orders")
        assert len(before["rows"]) == 2
        for peer in db.ids:
            db.stop(peer, kill=True)
            if peer == 1:
                eventually(
                    lambda: group(db, 2)["leader"] == group(db, 3)["leader"] in (2, 3)
                )
                clients[3].write(
                    "orders",
                    "insert",
                    [{"customer_id": "test", "id": "18", "status": "catch-up"}],
                )
                db.request(3, "/v1/admin/checkpoint", {})
                db.request(2, "/v1/admin/checkpoint", {})
            db.start(peer)
            db.wait_ready()
            clients[peer].write(
                "orders",
                "insert",
                [{"customer_id": "test", "id": str(peer), "status": "upgraded"}],
            )
            for i in db.ids:
                scan = clients[i].scan("orders")
                assert len(scan["rows"]) == 2 + peer + (i != 1)
                assert (marker in str(scan["rows"])) == (i != 1)
        with clients[2].changes("orders", cursor=before["cursor"]) as stream:
            assert [next(stream)["kind"] for _ in range(5)] == ["change"] * 4 + [
                "ready"
            ]
        db.stop_all()
        db.start_all()
        assert len(clients[3].scan("orders")["rows"]) == 6
        assert all(
            marker.encode() not in file.read_bytes()
            for file in db.home(1).glob("*.redb")
        )
        print(
            "Old snapshots and logs, mixed peers, offline catch-up, feed resume and final restart passed"
        )
    finally:
        db.__exit__(None, None, None)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--from-bin", type=Path, required=True)
    run(parser.parse_args().from_bin.resolve(strict=True))
