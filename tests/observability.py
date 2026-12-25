"""Decode OTLP exports from a live node and check Prometheus parity/redaction."""

import os
import queue
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from cluster import Cluster, eventually
from opentelemetry.proto.collector.metrics.v1.metrics_service_pb2 import (
    ExportMetricsServiceRequest,
)
from opentelemetry.proto.collector.trace.v1.trace_service_pb2 import (
    ExportTraceServiceRequest,
)

received = queue.SimpleQueue()


class Collector(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        received.put((self.path, self.headers.get_content_type(), data))
        self.send_response(200)
        self.send_header("Content-Type", "application/x-protobuf")
        self.send_header("Content-Length", "0")
        self.end_headers()


def test():
    with ThreadingHTTPServer(("127.0.0.1", 0), Collector) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        env = {
            "OTEL_EXPORTER_OTLP_ENDPOINT": f"http://127.0.0.1:{server.server_port}",
            "OTEL_METRIC_EXPORT_INTERVAL": "500",
            "OTEL_BSP_SCHEDULE_DELAY": "250",
            "NO_PROXY": "127.0.0.1",
        }
        with Cluster(1, env=env) as db:
            marker = "secret-" + uuid.uuid4().hex
            secrets = [marker, *db.auth(1).values()]
            trace_id = os.urandom(16).hex()
            parent = os.urandom(8).hex()
            db.request(
                1,
                "/v1/sql",
                {"sql": "SELECT '" + marker + "'"},
                headers={"traceparent": f"00-{trace_id}-{parent}-01"},
            )
            db.request(
                1,
                "/v1/write",
                {
                    "table": "orders",
                    "mode": "upsert",
                    "rows": [{"customer_id": marker, "id": "47", "status": marker}],
                },
            )
            db.request(1, "/metrics", role=None, expected=401)
            db.request(1, "/v1/tables", role="metrics", expected=403)
            metrics = db.request(1, "/metrics", role="metrics")
            assert b"atoll_request_duration_seconds_bucket{" in metrics
            assert b'provider="private",region="local"' in metrics
            assert b"atoll_requests_total{" in metrics
            assert b"atoll_data_max_ratio{" in metrics
            assert b"atoll_queue_depth{" in metrics
            assert b"atoll_raft_lag{" in metrics
            eventually(lambda: received.qsize() >= 4, timeout=10)
            db.stop_all()
            logs = (db.root / "1.log").read_bytes()
        server.shutdown()
        thread.join()
    spans, names, raw, resources = [], set(), [metrics, logs], []
    while not received.empty():
        path, content_type, data = received.get()
        assert content_type == "application/x-protobuf"
        raw.append(data)
        if path == "/v1/traces":
            for r in ExportTraceServiceRequest.FromString(data).resource_spans:
                resources.append(r.resource)
                spans.extend(span for s in r.scope_spans for span in s.spans)
        elif path == "/v1/metrics":
            for r in ExportMetricsServiceRequest.FromString(data).resource_metrics:
                resources.append(r.resource)
                names.update(
                    metric.name for s in r.scope_metrics for metric in s.metrics
                )
        else:
            raise AssertionError(path)
    assert any(
        s.name == "http.sql"
        and s.trace_id.hex() == trace_id
        and s.parent_span_id.hex() == parent
        for s in spans
    )
    assert any(s.name == "http.write" for s in spans)
    assert {
        "atoll.requests",
        "atoll.request.duration",
        "atoll.rows.written",
        "atoll.raft.lag",
        "atoll.queue.depth",
        "atoll.process.cpu.seconds",
        "atoll.process.memory.bytes",
        "atoll.storage.used.bytes",
        "atoll.connections",
        "atoll.data.max.ratio",
    } <= names, names
    for r in resources:
        tags = {k.key: k.value.string_value for k in r.attributes}
        assert tags["cloud.provider"] == "private" and tags["cloud.region"] == "local"
        assert tags["service.name"] == "atoll" and tags["atoll.node"] == "local"
    assert all(secret.encode() not in data for secret in secrets for data in raw)
    print(
        f"OTLP {len(names)} metrics and {len(spans)} spans verified, with W3C parent, cloud labels, Prometheus and redaction"
    )


if __name__ == "__main__":
    test()
