"""Atoll's native HTTPS interface. Each client is bound to one replica."""

from __future__ import annotations

import http.client
import json
import re
import ssl
from collections.abc import Iterator, Mapping, Sequence
from contextlib import contextmanager
from os import PathLike
from typing import Any, Literal
from urllib.parse import urlencode, urlsplit
from uuid import UUID, uuid4

__all__ = ["AtollError", "Client", "Mode"]

Mode = Literal["insert", "upsert", "update", "delete"]
Row = Mapping[str, Any]
_LIMIT = 64 * 1024 * 1024


class AtollError(Exception):
    """Server error with a SQLSTATE and HTTP status."""

    def __init__(self, code: str, message: str, status: int):
        self.code = code
        self.status = status
        super().__init__(f"{code} {message}")


def _events(response: http.client.HTTPResponse) -> Iterator[dict[str, Any]]:
    while True:
        raw = response.readline(_LIMIT + 1)
        if not raw:
            raise ConnectionError(
                "change stream closed, resume from the last applied cursor"
            )
        if len(raw) > _LIMIT or not raw.endswith(b"\n"):
            raise ValueError("incomplete or oversized event")
        # Atoll always emits one compact JSON data line per event.
        if raw.startswith(b"data:"):
            event = json.loads(raw[5:])
            yield event
            if event["kind"] == "reset":
                return


class Client:
    def __init__(
        self,
        endpoint: str,
        token: str,
        ca_file: str | PathLike[str],
        *,
        timeout: float = 125,
    ):
        url = urlsplit(endpoint)
        if (
            url.scheme != "https"
            or not url.hostname
            or url.port == 0
            or url.username is not None
            or url.query
            or url.fragment
            or url.path not in ("", "/")
            or "\\" in endpoint
            or any(c.isspace() for c in endpoint)
        ):
            raise ValueError("expected an HTTPS origin")
        if not re.fullmatch(r"[0-9a-fA-F]{64}", token):
            raise ValueError("invalid token")
        if timeout <= 0 or not ca_file:
            raise ValueError("positive timeout and cluster CA required")
        self._host, self._port = url.hostname, url.port or 443
        self._tls = ssl.create_default_context(cafile=ca_file)
        self._token = token
        self._timeout = timeout

    @contextmanager
    def _request(
        self, path: str, data: Row | None = None
    ) -> Iterator[http.client.HTTPResponse]:
        headers = {
            "Authorization": "Bearer " + self._token,
            "User-Agent": "atoll-python/0.1.0-preview.1",
        }
        payload = None
        if data is not None:
            headers["Content-Type"] = "application/json"
            payload = json.dumps(data, allow_nan=False, separators=(",", ":")).encode()
        conn = http.client.HTTPSConnection(
            self._host, self._port, timeout=self._timeout, context=self._tls
        )
        try:
            conn.request(
                "GET" if data is None else "POST", "/v1/" + path, payload, headers
            )
            with conn.getresponse() as response:
                if response.status // 100 != 2:
                    try:
                        fault = json.loads(response.read(65536))
                        raise AtollError(
                            fault["code"], fault["message"], response.status
                        )
                    except (ValueError, KeyError, TypeError):
                        raise AtollError(
                            "08006", f"HTTP {response.status}", response.status
                        ) from None
                yield response
        finally:
            conn.close()

    def _json(self, path: str, data: Row | None = None) -> dict[str, Any]:
        with self._request(path, data) as response:
            body = response.read(_LIMIT + 1)
            if len(body) > _LIMIT:
                raise ValueError("result exceeds 64 MiB")
            return json.loads(body)

    def status(self) -> dict[str, Any]:
        return self._json("status")

    def tables(self) -> dict[str, Any]:
        return self._json("tables")

    def sql(self, sql: str, params: Sequence[Any] = ()) -> dict[str, Any]:
        return self._json("sql", {"sql": sql, "params": params})

    def scan(
        self, table: str, filters: Row | None = None, limit: int = 1000
    ) -> dict[str, Any]:
        return self._json(
            "scan", {"table": table, "filter": filters or {}, "limit": limit}
        )

    def write(
        self,
        table: str,
        mode: Mode,
        rows: Sequence[Row],
        *,
        request_id: UUID | str | None = None,
        expect: int | None = None,
    ) -> dict[str, Any]:
        return self._json(
            "write",
            {
                "table": table,
                "mode": mode,
                "rows": rows,
                "request_id": str(uuid4() if request_id is None else request_id),
                "expect": expect,
            },
        )

    def pipeline(self, writes: Sequence[Row]) -> list[dict[str, Any]]:
        """Independent results in submission order. Supply a request_id per write."""
        ids = [str(UUID(str(w["request_id"]))) for w in writes]
        payload = [dict(w, request_id=rid) for w, rid in zip(writes, ids, strict=True)]
        results = self._json("pipeline", {"writes": payload})["results"]
        if [r["id"] for r in results] != ids:
            raise ConnectionError("mismatched pipeline response")
        return results

    def transaction(
        self,
        batches: Sequence[Row],
        *,
        request_id: UUID | str | None = None,
        expect: int | None = None,
    ) -> dict[str, Any]:
        return self._json(
            "transaction",
            {
                "batches": batches,
                "request_id": str(uuid4() if request_id is None else request_id),
                "expect": expect,
            },
        )

    @contextmanager
    def changes(
        self,
        table: str,
        *,
        cursor: str | None = None,
        snapshot: bool = False,
        filter: Row | None = None,
    ) -> Iterator[Iterator[dict[str, Any]]]:
        """Use as a context manager. A reset requires a fresh snapshot."""
        if not re.fullmatch(r"[a-z_][a-z0-9_]{0,62}", table):
            raise ValueError("invalid table")
        if cursor is not None and snapshot:
            raise ValueError("snapshot and cursor are mutually exclusive")
        query = (
            {"cursor": cursor}
            if cursor is not None
            else {"snapshot": str(snapshot).lower()}
        )
        path = "changes/" + table
        body = None
        if filter is not None:
            body = {"filter": filter, "snapshot": snapshot, "cursor": cursor}
        else:
            path += "?" + urlencode(query)
        with self._request(path, body) as response:
            if response.headers.get_content_type() != "text/event-stream":
                raise ConnectionError("expected a change stream")
            yield _events(response)

    def backup(self, groups: Sequence[int] = ()) -> dict[str, Any]:
        return self._json("admin/backup", {"groups": groups})

    def checksums(self, table: str, groups: Sequence[int] = ()) -> dict[str, Any]:
        """Compute row digests for authorized groups at a read barrier."""
        return self._json("admin/checksums", {"table": table, "groups": groups})

    def checkpoint(self) -> dict[str, Any]:
        return self._json("admin/checkpoint", {})

    def transfer(self, group: int, to: int) -> dict[str, Any]:
        return self._json("admin/transfer", {"group": group, "to": to})
