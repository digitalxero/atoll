"""Concurrent inserts must preserve key, schema and transaction dependencies."""

from concurrent.futures import ThreadPoolExecutor
from uuid import uuid4

import psycopg
from cluster import Cluster


def connect(db, peer):
    env = db.pg_env(peer)
    return psycopg.connect(
        host=env["PGHOST"],
        port=env["PGPORT"],
        dbname=env["PGDATABASE"],
        user=env["PGUSER"],
        password=env["PGPASSWORD"],
        sslmode="verify-full",
        sslrootcert=env["PGSSLROOTCERT"],
        channel_binding="require",
        autocommit=True,
    )


def reject_commit(con, code):
    try:
        con.execute("COMMIT")
    except psycopg.Error as err:
        assert err.sqlstate == code, err
    else:
        raise AssertionError(f"expected commit failure {code}")
    assert con.execute("SELECT 1").fetchone()[0] == 1


def interleave(a, b):
    a.execute("CREATE TABLE shipments (id bigint PRIMARY KEY, label text)")
    for stmt in [
        "INSERT INTO orders (customer_id,id,status) VALUES ('safe',%s,'new')",
        "INSERT INTO shipments VALUES (%s,'new')",
    ]:
        # Stage both rows at the same group revision. Both keys must survive.
        a.execute("BEGIN")
        a.execute(stmt, (1,), prepare=True)
        b.execute(stmt, (2,), prepare=True)
        a.execute("COMMIT")
        a.execute("BEGIN")
        a.execute(stmt, (3,), prepare=True)
        b.execute(stmt, (3,), prepare=True)
        reject_commit(a, "23505")

    # A conflicting key late in a batch must reject the entire batch.
    a.execute("BEGIN")
    a.execute("INSERT INTO shipments VALUES (4, 'four'), (5, 'five')")
    b.execute("INSERT INTO shipments VALUES (5, 'winner')")
    reject_commit(a, "23505")
    assert b.execute("SELECT id,label FROM shipments WHERE id>=4").fetchall() == [
        (5, "winner")
    ]

    # Observations on either side of a write restore the optimistic check.
    for i, before in enumerate((True, False)):
        a.execute("BEGIN")
        if before:
            a.execute("SELECT * FROM shipments").fetchall()
        a.execute("INSERT INTO shipments VALUES (4, 'must roll back')")
        if not before:
            a.execute("SELECT * FROM shipments").fetchall()
        b.execute("INSERT INTO shipments VALUES (%s, 'changed')", (6 + i,))
        reject_commit(a, "40001")
    assert not b.execute("SELECT * FROM shipments WHERE id=4").fetchall()

    # DO NOTHING examines existing rows. An insert into another key cannot
    # discard that dependency, even if all the conflicting rows were skipped.
    for i, before in enumerate((True, False)):
        a.execute("BEGIN")
        skip = "INSERT INTO shipments VALUES (1, 'ignored') ON CONFLICT (id) DO NOTHING"
        if before:
            assert a.execute(skip).rowcount == 0
        a.execute("INSERT INTO shipments VALUES (4, 'must roll back')")
        if not before:
            assert a.execute(skip).rowcount == 0
        b.execute("INSERT INTO shipments VALUES (%s, 'changed')", (8 + i,))
        reject_commit(a, "40001")

    # A new table with the same name and storage types can mean something
    # else. The prepared statement may not write into that new definition.
    a.execute("BEGIN")
    a.execute("INSERT INTO shipments VALUES (4, 'outdated')")
    b.execute("DROP TABLE shipments")
    b.execute("CREATE TABLE shipments (id bigint PRIMARY KEY, recipient text)")
    reject_commit(a, "40001")
    assert not b.execute("SELECT * FROM shipments").fetchall()
    print(
        "PASS disjoint keys, duplicate race, atomic batch, prior and later reads, schema race"
    )


def writer(db, worker):
    with connect(db, worker % 3 + 1) as con:
        for i in range(30):
            k = worker * 1000 + i
            con.execute(
                "INSERT INTO shipments VALUES (%s, 'concurrent')",
                (k,),
                prepare=i % 2 == 0,
            )
            con.execute(
                "INSERT INTO orders (customer_id,id) VALUES ('parallel',%s)",
                (k,),
                prepare=i % 2 != 0,
            )


def restricted_inserts(db):
    """Check uniqueness through both eligible peers while the third must see nothing."""
    count = 96
    marker = uuid4().hex
    insert = "INSERT INTO orders(customer_id,id,status) VALUES ('x',%s,%s) RETURNING id,status"

    def compete(worker):
        peer = 2 + worker % 2
        value = f"{marker}-{worker}"
        wins = []
        with connect(db, peer) as con:
            # Approach the same keys from opposite ends, mixing extended and
            # prepared statements. Only the primary-key error is acceptable.
            for n in range(count):
                key = n if peer == 2 else count - n - 1
                try:
                    row = con.execute(
                        insert, (key, value), prepare=(worker + n) % 2 == 0
                    ).fetchone()
                except psycopg.errors.UniqueViolation:
                    continue
                assert row == (key, value)
                wins.append(row)
        return wins

    with ThreadPoolExecutor(max_workers=6) as pool:
        winners = [row for result in pool.map(compete, range(6)) for row in result]
    assert len(winners) == count and set(dict(winners)) == set(range(count))

    def verify():
        for peer in db.ids:
            expected = {} if peer == 1 else dict(winners)
            with connect(db, peer) as con:
                rows = con.execute(
                    "SELECT id,status FROM orders WHERE customer_id=%s",
                    ("x",),
                    prepare=True,
                ).fetchall()
                assert len(rows) == len(expected) and dict(rows) == expected
                with con.cursor().copy("COPY orders TO STDOUT") as stream:
                    exported = b"".join(stream)
                assert exported.count(marker.encode()) == len(expected)
                if peer == 1:
                    # Existing and absent keys must fail identically there.
                    for key in (1, count + 1):
                        try:
                            con.execute(insert, (key, "denied"), prepare=True)
                        except psycopg.errors.InsufficientPrivilege:
                            continue
                        raise AssertionError("excluded peer accepted a restricted row")
            rows = db.request(
                peer,
                "/v1/scan",
                {"table": "orders", "filter": {"customer_id": "x"}, "limit": 1024},
            )["rows"]
            assert len(rows) == len(expected)
            assert {int(row["id"]): row["status"] for row in rows} == expected
            db.request(peer, "/v1/admin/checkpoint", {})
            backup = db.request(peer, "/v1/admin/backup", {})
            directory = db.home(peer) / "backups" / backup["backup"]
            assert (directory / "manifest.json").is_file()
            restricted = directory / "group-2.atoll"
            if peer == 1:
                assert not restricted.exists()
            else:
                assert marker.encode() in restricted.read_bytes()
        assert not (db.home(1) / "group-2.redb").exists()
        assert all(
            marker.encode() not in f.read_bytes()
            for f in db.home(1).rglob("*")
            if f.is_file()
        )

    verify()
    for peer in db.ids:
        db.stop(peer, kill=True)
    db.start_all()
    verify()
    db.stop_all()
    assert all(marker.encode() not in f.read_bytes() for f in db.root.glob("*.log"))
    print(
        f"PASS {count} unique restricted orders from {count * 6} attempts, placement before and after SIGKILL"
    )


def run():
    with Cluster() as db:
        with connect(db, 1) as a, connect(db, 2) as b:
            interleave(a, b)
        with ThreadPoolExecutor(max_workers=6) as pool:
            list(pool.map(lambda w: writer(db, w), range(6)))
        expected = {w * 1000 + i for w in range(6) for i in range(30)}
        db.stop_all()
        db.start_all()
        for peer in db.ids:
            with connect(db, peer) as con:
                for query in [
                    "SELECT id FROM shipments",
                    "SELECT id FROM orders WHERE customer_id='parallel'",
                ]:
                    assert {k for (k,) in con.execute(query).fetchall()} == expected
        print(
            "PASS six concurrent SQL writers on three peers, 360 inserts without retries"
        )
    with Cluster() as db:
        restricted_inserts(db)


if __name__ == "__main__":
    run()
