"""Cross-check fanout, tenant filtering and replay against independent client receipts."""

import sys
import uuid
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack

from cluster import ROOT, Cluster
from sdks import sdk_env

sys.path.insert(0, str(ROOT / "clients/python"))
from atoll import AtollError, Client


def client(db, peer, role="reader"):
    env = sdk_env(db.home(peer))
    return Client(env["ATOLL_URL"], db.auth(peer)[role], env["ATOLL_CA"], timeout=10)


def send(db, peer, customer, count):
    conn = client(db, peer, "writer")
    writes = [
        {
            "request_id": str(uuid.uuid4()),
            "table": "orders",
            "mode": "insert",
            "rows": [
                {
                    "customer_id": customer,
                    "id": str(peer * count + i),
                    "status": f"{peer}-{i}",
                }
            ],
        }
        for i in range(count)
    ]
    accepted = conn.pipeline(writes)
    assert len(accepted) == count and all(row["affected"] == 1 for row in accepted)
    # A retry routed to another eligible peer must not produce a second event.
    alternate = peer % 3 + 1 if customer == "open" else 5 - peer
    assert client(db, alternate, "writer").pipeline(writes) == accepted
    return {
        w["request_id"]: (w["rows"][0], r["group"], r["index"])
        for w, r in zip(writes, accepted, strict=True)
    }


def receive(events, count):
    delivered = {}
    latest = defaultdict(int)
    for _ in range(count):
        ev = next(events)
        assert ev["kind"] == "change" and ev["cursor"]
        assert len(ev["changes"]) == 1
        change = ev["changes"][0]
        assert change["mode"] == "insert" and len(change["rows"]) == 1
        row = change["rows"][0]
        assert ev["request_id"] not in delivered
        assert ev["index"] > latest[ev["group"]]
        latest[ev["group"]] = ev["index"]
        delivered[ev["request_id"]] = (
            {name: row[name] for name in ("customer_id", "id", "status")},
            ev["group"],
            ev["index"],
        )
    return delivered


def fanout(count=512):
    with Cluster(3) as db:
        try:
            with client(db, 1).changes("orders", filter={"customer_id": "x"}) as events:
                next(events)
        except AtollError as denied:
            assert denied.code == "42501"
        else:
            raise AssertionError("excluded peer served a restricted subscription")
        writers = [(1, "open"), (2, "open"), (3, "open"), (2, "x"), (3, "x")]
        readers = [
            (i, name)
            for i in db.ids
            for name in (None, "open", "x")
            if i > 1 or name != "x"
        ]
        with ExitStack() as streams, ThreadPoolExecutor(max_workers=32) as pool:
            receivers = []
            for peer, name in readers * 2:
                filt = {"customer_id": name} if name else None
                allowed = {"open"} if peer == 1 else {"open", "x"}
                if name:
                    allowed &= {name}
                expected = count * sum(c in allowed for _, c in writers)
                feed = client(db, peer).changes("orders", filter=filt, snapshot=True)
                events = streams.enter_context(feed)
                ready = next(events)
                assert ready["kind"] == "ready"
                receivers.append(
                    (
                        pool.submit(receive, events, expected),
                        allowed,
                        peer,
                        filt,
                        ready["cursor"],
                    )
                )
            senders = [pool.submit(send, db, i, name, count) for i, name in writers]
            receipts = {
                key: item
                for result in senders
                for key, item in result.result(timeout=20).items()
            }
            assert len(receipts) == len(senders) * count
            deliveries = 0
            for result, allowed, peer, filt, cursor in receivers:
                seen = result.result(timeout=20)
                assert seen == {
                    key: item
                    for key, item in receipts.items()
                    if item[0]["customer_id"] in allowed
                }
                deliveries += len(seen)
            print(
                f"PASS {len(senders)} writers, {len(receivers)} subscriptions, {len(receipts)} commits and {deliveries} verified live events",
                flush=True,
            )
        db.stop(2, kill=True)
        db.start(2)
        db.wait_ready()
        for result, allowed, peer, filt, cursor in receivers[: len(readers)]:
            # Peers 2 and 3 have identical visibility, so either can resume.
            endpoint = 5 - peer if peer > 1 else peer
            with client(db, endpoint).changes(
                "orders", filter=filt, cursor=cursor
            ) as events:
                live = result.result()
                assert receive(events, len(live)) == live
                assert next(events)["kind"] == "ready"
        print(
            f"PASS {deliveries // 2} events replayed on matching peers after SIGKILL with no loss, duplication or excluded rows"
        )


if __name__ == "__main__":
    fanout()
