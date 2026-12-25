"""Add delay and asymmetric partitions to real, end-to-end encrypted peer streams on Linux."""

import argparse
import asyncio
import statistics
import time
import uuid
from functools import partial

from cluster import Cluster, eventually
from failover import client, group, visible


class Fabric:
    def __init__(self, db, delay):
        self.db = db
        self.delay = delay
        self.listeners = []
        self.connections = set()
        self.cut = set()
        self.errors = []
        self.bytes = {i: 0 for i in db.ids}

    async def open(self):
        # Bind each peer on its own loopback address. Certificates and
        # advertised endpoints stay on 127.0.0.1. Relays never terminate TLS.
        for i in self.db.ids:
            cfg = self.db.home(i) / "node.toml"
            dest = f"127.0.0.{i + 1}"
            cfg.write_text(
                cfg.read_text()
                .replace('bind = "127.0.0.1"', f'bind = "{dest}"')
                .replace("tick_ms = 40", "tick_ms = 100")
                .replace("request_timeout_ms = 2500", "request_timeout_ms = 4500")
            )
            for offset in (0, 11, 18):
                port = self.db.port + 100 * (i - 1) + offset
                peer = i if offset == 18 else 0
                server = await asyncio.start_server(
                    partial(self.relay, peer, dest, port), "127.0.0.1", port
                )
                self.listeners.append(server)

    def block(self, blocked):
        self.cut = blocked
        for peer, task in list(self.connections):
            if peer in self.cut:
                task.cancel()

    async def pipe(self, reader, writer, peer):
        if not peer:
            while data := await reader.read(65536):
                writer.write(data)
                await writer.drain()
            return
        # Schedule by send time. A delay per read after write would also throttle throughput.
        chunks = asyncio.Queue(maxsize=256)

        async def incoming():
            try:
                while data := await reader.read(65536):
                    await chunks.put((time.monotonic() + self.delay, data))
            except OSError:
                pass
            await chunks.put(None)

        download = asyncio.create_task(incoming())
        try:
            while item := await chunks.get():
                deadline, data = item
                await asyncio.sleep(max(0, deadline - time.monotonic()))
                self.bytes[peer] += len(data)
                writer.write(data)
                await writer.drain()
        finally:
            download.cancel()
            await asyncio.gather(download, return_exceptions=True)

    async def relay(self, peer, dest, port, incoming, upstream):
        ident = (peer, asyncio.current_task())
        self.connections.add(ident)
        streams, tasks = [upstream], []
        try:
            if peer in self.cut:
                return
            outgoing, downstream = await asyncio.open_connection(dest, port)
            streams.append(downstream)
            tasks.extend(
                [
                    asyncio.create_task(self.pipe(incoming, downstream, peer)),
                    asyncio.create_task(self.pipe(outgoing, upstream, peer)),
                ]
            )
            done, _ = await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
            for result in done:
                result.result()
        except OSError:
            pass
        except Exception as e:  # noqa: BLE001 - surface every callback failure to the test
            self.errors.append(e)
        finally:
            for t in tasks:
                t.cancel()
            for stream in streams:
                stream.close()
            await asyncio.gather(*tasks, return_exceptions=True)
            self.connections.discard(ident)

    async def close(self):
        for server in self.listeners:
            server.close()
        await asyncio.gather(*(server.wait_closed() for server in self.listeners))
        remaining = [t for _, t in self.connections]
        for t in remaining:
            t.cancel()
        await asyncio.gather(*remaining, return_exceptions=True)


async def run(delay):
    db = Cluster(3)
    fabric = Fabric(db, delay / 1000)
    defer = asyncio.to_thread
    try:
        await fabric.open()
        await defer(db.start_all)

        def normal():
            durations = []
            for i in range(15):
                source = i % 3 + 1
                row = {"customer_id": "open", "id": str(i), "status": "unrestricted"}
                conn = client(db, source)
                t = time.monotonic()
                conn.write("orders", "insert", [row])
                durations.append(1000 * (time.monotonic() - t))
                assert len(visible(db, source % 3 + 1, "open")) == i + 1
            print(
                f"PASS each peer accepted 5 writes with {fabric.delay * 2000:.0f} ms injected Raft RTT, median {statistics.median(durations):.0f} ms per synchronous write",
                flush=True,
            )
            private = {"customer_id": "x", "id": "900", "status": "limited"}
            client(db, 2).write("orders", "insert", [private])
            assert visible(db, 3, "x")[0]["status"] == "limited"
            assert not visible(db, 1, "x")

        await defer(normal)
        assert all(n > 0 for n in fabric.bytes.values())
        # Cut every Raft connection to node 3. Connections initiated by
        # that voter to nodes 1 and 2 can still carry outgoing messages.
        fabric.block({3})
        row = {"customer_id": "open", "id": "414", "status": "accepted"}
        # An unacknowledged proposal might apply after reconnecting. Retry
        # with the same ID and verify the result and row count on both peers.
        attempt = {"customer_id": "x", "id": "1000", "status": "retry"}
        rid = uuid.uuid4()

        def asymmetric():
            eventually(
                lambda: (
                    group(db, 1)["leader"] in (1, 2)
                    and group(db, 3)["leader"] not in (1, 2)
                )
            )
            eventually(
                lambda: (
                    db.request(3, "/health/ready", role=None, expected=None)[0] == 503
                )
            )
            db.request(3, "/health/live", role=None)
            # Reads on a voter without a quorum must fail instead of serving stale data.
            db.request(
                3,
                "/v1/scan",
                {"table": "orders", "filter": {"customer_id": "open"}},
                expected=503,
                timeout=10,
            )
            client(db, 1).write("orders", "insert", [row])
            assert len(visible(db, 2, "open")) == 16
            db.request(
                2,
                "/v1/write",
                {
                    "table": "orders",
                    "mode": "insert",
                    "rows": [attempt],
                    "request_id": str(rid),
                },
                expected=503,
                timeout=10,
            )
            print(
                "PASS one-way partition, healthy majority continued while isolated reads and restricted writes failed",
                flush=True,
            )

        await defer(asymmetric)
        fabric.block(set())
        await defer(db.wait_ready, 45)

        def catch_up():
            assert len(visible(db, 3, "open")) == 16
            receipt = client(db, 2).write("orders", "insert", [attempt], request_id=rid)
            assert (
                client(db, 3).write("orders", "insert", [attempt], request_id=rid)
                == receipt
            )
            assert len(visible(db, 3, "x")) == 2 and not visible(db, 1, "x")

        await defer(catch_up)
        fabric.block({1, 2, 3})

        def offline():
            for i in db.ids:
                eventually(
                    lambda i=i: (
                        db.request(i, "/health/ready", role=None, expected=None)[0]
                        == 503
                    )
                )
                db.request(i, "/health/live", role=None)
            db.request(1, "/v1/scan", {"table": "orders"}, expected=503, timeout=10)
            print(
                "PASS total replication outage left the APIs live without authorizing stale reads",
                flush=True,
            )

        await defer(offline)
        fabric.block(set())
        await defer(db.wait_ready, 45)
        await defer(catch_up)
        for i in db.ids:
            db.alive(i)
        assert not fabric.errors, fabric.errors
        print(
            "PASS automatic reconnection, matching retry receipts, no restricted read, no server restart",
            fabric.bytes,
            flush=True,
        )
    finally:
        fabric.block(set())
        try:
            await defer(db.__exit__, None, None, None)
        finally:
            await fabric.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--one-way-ms", type=int, default=20)
    args = parser.parse_args()
    if args.one_way_ms < 0:
        parser.error("expected a nonnegative delay")
    asyncio.run(run(args.one_way_ms))
