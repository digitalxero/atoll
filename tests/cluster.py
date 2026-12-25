"""Disposable real Atoll processes. No global services or fixed ports."""

from __future__ import annotations

import contextlib
import http.client
import json
import os
import random
import socket
import ssl
import subprocess
import tempfile
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("ATOLL_BIN", ROOT / "target/debug/atoll")).resolve()


def reserve(count: int) -> int:
    with contextlib.ExitStack() as stack:
        for _ in range(128):
            base = random.randrange(10000, 29000)
            try:
                for peer in range(count):
                    for delta in (0, 11, 18):
                        sock = stack.enter_context(socket.socket())
                        sock.bind(("127.0.0.1", base + delta + peer * 100))
            except OSError:
                continue
            return base
    raise RuntimeError("could not reserve ports")


def eventually(check, timeout=20):
    deadline = time.monotonic() + timeout
    error = None
    while time.monotonic() < deadline:
        try:
            value = check()
            if value:
                return value
        except (OSError, http.client.HTTPException, AssertionError) as problem:
            error = problem
        time.sleep(0.08)
    raise AssertionError(f"condition timed out after {timeout}s") from error


def cli(*args, check=True):
    return subprocess.run(
        [str(BINARY), *map(str, args)],
        text=True,
        capture_output=True,
        timeout=40,
        check=check,
        env={k: v for k, v in os.environ.items() if k != "ATOLL_HOME"},
    )


class Cluster:
    def __init__(self, count=3, *, env=None, customize=None, server_defaults=False):
        self.count = count
        self.env = env or {}
        self._temp = tempfile.TemporaryDirectory(prefix="atoll-test-")
        self.root = Path(self._temp.name)
        self.data = self.root / "cluster"
        self.port = reserve(count)
        self.ids = range(1, count + 1)
        self.processes = {}
        spec = cli("example", "--port", self.port, "--peers", count).stdout
        path = self.root / "spec.toml"
        path.write_text(customize(spec) if customize else spec)
        cli("init", "--spec", path, "--dir", self.data)
        if server_defaults:
            return
        # Exercise election and availability paths quickly in integration tests.
        for i in self.ids:
            config = self.home(i) / "node.toml"
            config.write_text(
                config.read_text()
                .replace("request_timeout_ms = 10000", "request_timeout_ms = 2500")
                .replace("tick_ms = 100", "tick_ms = 40")
            )

    def timing(self):
        node = tomllib.loads((self.home(1) / "node.toml").read_text())
        return {key: node[key] for key in ("request_timeout_ms", "tick_ms")}

    def failure_summary(self):
        """Only print timing and consensus counters. Never print the client configuration."""
        print("Cluster timing", self.timing(), flush=True)
        for peer in self.ids:
            try:
                status = self.request(peer, "/v1/status", timeout=2)
                fields = (
                    "id",
                    "leader",
                    "term",
                    "elections",
                    "pending",
                    "applied",
                    "committed",
                )
                print(
                    f"Peer {peer}",
                    [{k: group[k] for k in fields} for group in status["groups"]],
                    flush=True,
                )
            except (
                OSError,
                ValueError,
                KeyError,
                AssertionError,
                http.client.HTTPException,
            ) as err:
                print(
                    f"Peer {peer} status unavailable ({type(err).__name__})", flush=True
                )

    def home(self, i):
        return self.data / f"node-{i}"

    def auth(self, i):
        return tomllib.loads((self.home(i) / "client.toml").read_text())

    def pg_env(self, i, reader=False):
        return {
            **os.environ,
            "ATOLL_HOME": str(self.home(i)),
            "PGHOST": "127.0.0.1",
            "PGPORT": str(self.port + 100 * (i - 1)),
            "PGDATABASE": "atoll",
            "PGUSER": "reader" if reader else "atoll",
            "PGSSLMODE": "verify-full",
            "PGSSLROOTCERT": str(self.home(i) / "ca.pem"),
            "PGPASSWORD": self.auth(i)[
                "pg_reader_password" if reader else "pg_password"
            ],
        }

    def start(self, i, binary=BINARY):
        assert i not in self.processes
        with (self.root / f"{i}.log").open("ab") as log:
            self.processes[i] = subprocess.Popen(
                [str(binary), "--home", str(self.home(i)), "serve"],
                stdout=log,
                stderr=subprocess.STDOUT,
                env={
                    **{
                        k: v for k, v in os.environ.items() if not k.startswith("OTEL_")
                    },
                    **self.env,
                },
            )

    def alive(self, i):
        status = self.processes[i].poll()
        if status is not None:
            raise RuntimeError(
                f"node {i} exited with {status}\n"
                + (self.root / f"{i}.log").read_text()[-1500:]
            )

    def stop(self, i, *, kill=False):
        process = self.processes.pop(i)
        process.kill() if kill else process.terminate()
        try:
            code = process.wait(timeout=18)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise
        if code != (-9 if kill else 0):
            raise RuntimeError(
                f"node {i} returned {code}\n"
                + (self.root / f"{i}.log").read_text()[-1500:]
            )

    def start_all(self):
        for i in self.ids:
            self.start(i)
        self.wait_ready()

    def wait_ready(self, timeout=20):
        for i in self.ids:

            def ready(i=i):
                self.alive(i)
                return (
                    self.request(i, "/health/ready", role=None, expected=None)[0] == 200
                )

            eventually(ready, timeout)

    def stop_all(self):
        errors = []
        for i in list(self.processes):
            try:
                self.stop(i)
            except Exception as exc:  # noqa: BLE001 - stop every child before re-raising
                errors.append(exc)
        if errors:
            raise errors[0]

    def request(
        self,
        i,
        path,
        body=None,
        *,
        role="admin",
        expected=200,
        token=None,
        headers=None,
        source=None,
        timeout=7,
    ):
        context = ssl.create_default_context(cafile=self.home(i) / "ca.pem")
        port = self.port + 100 * (i - 1) + 11
        conn = http.client.HTTPSConnection(
            "127.0.0.1",
            port,
            timeout=timeout,
            context=context,
            source_address=(source, 0) if source else None,
        )
        try:
            extra = dict(headers or {})
            if role:
                extra["Authorization"] = "Bearer " + (token or self.auth(i)[role])
            if body is not None:
                extra["Content-Type"] = "application/json"
            conn.request(
                "GET" if body is None else "POST",
                path,
                None if body is None else json.dumps(body),
                extra,
            )
            with conn.getresponse() as response:
                data = response.read()
                decoded = (
                    json.loads(data)
                    if response.headers.get_content_type() == "application/json"
                    else data
                )
                if expected is None:
                    return response.status, decoded
                assert response.status == expected, (path, response.status, decoded)
                return decoded
        finally:
            conn.close()

    def __enter__(self):
        try:
            self.start_all()
        except BaseException:
            self.__exit__(None, None, None)
            raise
        return self

    def __exit__(self, *_args):
        try:
            self.stop_all()
        finally:
            self._temp.cleanup()
