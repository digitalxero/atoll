"""Exercise independent PostgreSQL v3 clients. Run against a disposable node."""

import asyncio
import datetime as dt
import decimal
import io
import os
import ssl
import subprocess
import uuid

import asyncpg
import psycopg
from psycopg.types.json import Jsonb


def psql():
    def run(sql, **env):
        return subprocess.run(
            [
                "psql",
                "-X",
                "-A" if sql.startswith("\\") else "-tA",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                sql,
            ],
            capture_output=True,
            text=True,
            timeout=10,
            env={**os.environ, **env},
        )

    tls = run("select 40 + 2", PGCHANNELBINDING="require")
    assert tls.returncode == 0 and tls.stdout.strip() == "42", tls.stderr
    assert run("select 1", PGSSLMODE="disable").returncode != 0
    assert run("select 1", PGPASSWORD="invalid").returncode != 0
    tables = run(r"\dt")
    assert tables.returncode == 0 and "orders" in tables.stdout, tables.stderr
    for command, expected in [
        (r"\d orders", "orders_pkey"),
        (r"\d+ orders", "customer_id"),
        (r"\d+ orders_pkey", "customer_id|text|yes|customer_id"),
        (r"\dt+", "0 bytes"),
        (r"\di+", "orders_pkey"),
        (r"\dn+", "public"),
        (r"\dp orders", "orders"),
        (r"\l", "atoll"),
        (r"\l+", "pg_default"),
        (r"\du", "reader"),
        (r"\du+", "atoll"),
    ]:
        result = run(command)
        assert result.returncode == 0 and expected in result.stdout, (
            command,
            result.stderr,
            result.stdout,
        )
    simple = run("TABLE orders LIMIT 0")
    assert simple.returncode == 0, simple.stderr
    config = run(
        "SET application_name = 'atoll-test'; SELECT current_setting('application_name')"
    )
    assert config.returncode == 0 and "atoll-test" in config.stdout, config.stderr
    # Keep the newer psql catalog paths exercised on older CI clients too.
    key = run("""
        SELECT c.conname, a.attname, pg_catalog.array_length(c.conkey,1), c.connoinherit
        FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_attribute a
          ON a.attrelid = c.conrelid AND a.attnum = c.conkey[1]
        WHERE c.conrelid IN (SELECT pg_catalog.pg_partition_ancestors('orders')
                             UNION ALL VALUES ('orders'::pg_catalog.regclass))
          AND c.contype = 'p'
    """)
    assert key.returncode == 0 and key.stdout.strip() == "orders_pkey|customer_id|2|f", (
        key.stdout,
        key.stderr,
    )
    print(
        "psql verified TLS, SCRAM-PLUS, rejection cases, roles, settings, verbose catalogs and TABLE"
    )


def psycopg_checks():
    for version, negotiated in (("3.0", 30000), ("3.2", 30002)):
        for mode in ("direct", "postgres"):
            with psycopg.connect(
                "",
                min_protocol_version=version,
                max_protocol_version=version,
                sslnegotiation=mode,
                channel_binding="require",
                connect_timeout=5,
            ) as conn:
                assert conn.pgconn.full_protocol_version == negotiated
                assert conn.execute("SELECT 42").fetchone() == (42,)
    print(
        "libpq negotiated 3.0 and 3.2 with direct TLS and SSLRequest using SCRAM-PLUS"
    )
    with psycopg.connect("", autocommit=True, connect_timeout=5) as con:
        con.execute("DROP TABLE IF EXISTS pgclient")
        con.execute("""CREATE TABLE pgclient (
            id bigint primary key, code uuid, price numeric, seen timestamptz,
            meta jsonb, raw bytea, active boolean, label text)""")
        for binary in [True, False]:
            arrays = (["a,b", "null", "🍎", None], [-123, 32767, None])
            result = con.execute(
                "SELECT %s::text[], %s::smallint[]", arrays, binary=binary
            ).fetchone()
            assert result == arrays, result
        code = uuid.uuid4()
        price = decimal.Decimal("1234567890.0125")
        now = dt.datetime.now(dt.timezone.utc)
        for binary in [True, False]:
            n = 9007199254740993 + int(binary)
            values = (
                n,
                code,
                price,
                now,
                Jsonb({"region": "日本"}),
                b"\x00\xff",
                False,
                "a,b",
            )
            out = con.execute(
                "INSERT INTO pgclient VALUES(%s,%s,%s,%s,%s,%s,%s,%s) RETURNING *",
                values,
                prepare=True,
                binary=binary,
            ).fetchone()
            assert out == (*values[:4], values[4].obj, *values[5:]), out
        with con.pipeline():
            a = con.execute("SELECT 1::int4")
            b = con.execute("SELECT 2::int4")
        assert (a.fetchone(), b.fetchone()) == ((1,), (2,))
        with con.cursor() as cur:
            with cur.copy("COPY pgclient (id,label) FROM STDIN") as cp:
                cp.write_row((10, "tab\tand\nnewline"))
                cp.write_row((11, None))
            with cur.copy(
                "COPY pgclient (id,label) FROM STDIN WITH (FORMAT CSV, HEADER)"
            ) as cp:
                cp.write(b'id,label\r\n12,"a,b"\r\n13,""\r\n14,"two')
                cp.write(b'""lines\nhere"\r\n')
            with cur.copy(
                "COPY (SELECT id,label FROM pgclient WHERE id<20 ORDER BY id) TO STDOUT WITH (FORMAT CSV, HEADER)"
            ) as cp:
                raw = b"".join(bytes(chunk) for chunk in cp)
            assert (
                raw
                == b'id,label\n10,"tab\tand\nnewline"\n11,\n12,"a,b"\n13,""\n14,"two""lines\nhere"\n'
            ), raw
            with cur.copy(
                "COPY pgclient (id,label) TO STDOUT WITH (FORMAT BINARY)"
            ) as cp:
                blob = b"".join(bytes(chunk) for chunk in cp)
            assert blob.startswith(b"PGCOPY\n\xff\r\n\0") and blob.endswith(b"\xff\xff")
            cur.execute("DELETE FROM pgclient")
            for invalid in (blob[:-1], blob[:-3], blob + b"X"):
                try:
                    with cur.copy(
                        "COPY pgclient (id,label) FROM STDIN WITH (FORMAT BINARY)"
                    ) as cp:
                        cp.write(invalid)
                except psycopg.DataError:
                    pass
                else:
                    raise AssertionError("invalid binary COPY succeeded")
                assert cur.execute("select count(*) from pgclient").fetchone() == (0,)
            with cur.copy(
                "COPY pgclient (id,label) FROM STDIN WITH (FORMAT BINARY)"
            ) as cp:
                for i in range(0, len(blob), 3):
                    cp.write(blob[i : i + 3])
            assert cur.execute("select count(*) from pgclient").fetchone() == (7,)
            try:
                with cur.copy("COPY pgclient (id,label) FROM STDIN") as cp:
                    cp.write(b"22\tfirst\ninvalid\tsecond\n")
            except psycopg.DataError:
                pass
            else:
                raise AssertionError("malformed COPY unexpectedly succeeded")
            assert cur.execute(
                "select count(*) from pgclient where id=22"
            ).fetchone() == (0,)
        for operator, count in [
            ("UNION ALL", 14),
            ("UNION", 7),
            ("EXCEPT", 0),
            ("INTERSECT", 7),
        ]:
            query = "SELECT id FROM pgclient " + operator + " SELECT id FROM pgclient"
            assert len(con.execute(query).fetchall()) == count
        assert con.execute("""SELECT count(*) FROM pgclient a WHERE EXISTS
            (SELECT 1 FROM pgclient b WHERE b.id = a.id)""").fetchone() == (7,)
        with con.transaction():
            con.execute("INSERT INTO pgclient(id) VALUES(15)")
            try:
                with con.transaction():
                    con.execute("INSERT INTO pgclient(id) VALUES(15)")
            except psycopg.errors.UniqueViolation:
                pass
            else:
                raise AssertionError("duplicate was not rejected at execute")
            assert con.execute("select count(*) from pgclient").fetchone() == (8,)
        con.execute("SET statement_timeout = '60ms'")
        try:
            con.execute("select pg_sleep(3)")
        except psycopg.errors.QueryCanceled:
            pass
        else:
            raise AssertionError("timeout missing")
        con.execute("SET statement_timeout = 0")
        con.execute("DROP TABLE pgclient")
    print(
        "psycopg verified prepared types, pipelining, atomic text/CSV/binary COPY, savepoints and timeouts"
    )


async def asyncpg_checks():
    tls = ssl.create_default_context(cafile=os.environ["PGSSLROOTCERT"])
    con = await asyncpg.connect(ssl=tls, timeout=6)
    other = await asyncpg.connect(ssl=tls, timeout=6)
    try:
        await con.execute("DROP TABLE IF EXISTS stream_test")
        await con.execute(
            "CREATE TABLE stream_test (id bigint primary key, label text)"
        )
        result = await con.copy_records_to_table(
            "stream_test",
            records=[(i, f"Row {i}") for i in range(20)],
            columns=["id", "label"],
        )
        assert result == "COPY 20", result
        async with con.transaction():
            labels = [
                r[0]
                async for r in con.cursor(
                    "SELECT label FROM stream_test WHERE id >= $1 ORDER BY id",
                    7,
                    prefetch=4,
                )
            ]
            assert labels == [f"Row {i}" for i in range(7, 20)], labels
        assert await con.fetchval("SELECT max(id) FROM stream_test") == 19
        data = io.BytesIO()
        await con.copy_from_table("stream_test", output=data, format="csv")
        assert len(data.getvalue().splitlines()) == 20
        notified = asyncio.Event()

        def receive(_con, _pid, channel, payload):
            if channel == "demo" and payload == "committed":
                notified.set()

        await con.add_listener("demo", receive)
        async with other.transaction():
            await other.execute("NOTIFY demo, 'committed'")
            assert not notified.is_set()
        await asyncio.wait_for(notified.wait(), 3)
        await con.remove_listener("demo", receive)
        try:
            await con.execute("SELECT pg_sleep(5)", timeout=0.1)
        except asyncio.TimeoutError:
            pass
        else:
            raise AssertionError("cancel request was not sent")
        assert await asyncio.wait_for(con.fetchval("SELECT 1"), 2) == 1
        await con.execute("DROP TABLE stream_test")
    finally:
        await asyncio.gather(con.close(), other.close())
    print(
        "asyncpg verified binary COPY, suspended portals, transaction-scoped notification and CancelRequest"
    )


if __name__ == "__main__":
    psql()
    psycopg_checks()
    asyncio.run(asyncpg_checks())
