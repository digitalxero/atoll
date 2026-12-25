"""Validate each OTLP profile and run real Prometheus and Collector processes.

No cloud accounts are used. Grafana's configurable OTLP endpoint is redirected
to a loopback protobuf receiver with a disposable Authorization header.
"""

import base64
from contextlib import contextmanager
import gzip
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from queue import SimpleQueue
import re
import shutil
import subprocess
import tempfile
from threading import Thread
from urllib.parse import urlencode

from opentelemetry.proto.collector.metrics.v1.metrics_service_pb2 import (
    ExportMetricsServiceRequest,
)
from opentelemetry.proto.collector.trace.v1.trace_service_pb2 import (
    ExportTraceServiceRequest,
)

from cluster import ROOT, Cluster, eventually, reserve

SPEC = ROOT / "deploy/observability"
TEST_AUTH = base64.b64encode(b"sample:unused").decode()


class Sink(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if self.headers.get("Content-Encoding") == "gzip":
            data = gzip.decompress(data)
        self.server.events.put((self.path, self.headers.get("Authorization"), data))
        self.send_response(200)
        self.send_header("Content-Type", "application/x-protobuf")
        self.send_header("Content-Length", "0")
        self.end_headers()


@contextmanager
def service(command, env, directory):
    path = directory / (command[0] + ".log")
    with (
        path.open("wb") as logs,
        subprocess.Popen(command, stdout=logs, stderr=logs, env=env) as proc,
    ):
        try:
            yield
        finally:
            proc.terminate()
            try:
                result = proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            if result != 0:
                raise RuntimeError(path.read_text()[-1200:])


def query(port, promql):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        connection.request("GET", "/api/v1/query?" + urlencode({"query": promql}))
        with connection.getresponse() as response:
            obj = json.load(response)
            assert obj["status"] == "success", obj
            return obj["data"]["result"]
    finally:
        connection.close()


def test_prometheus(env, root, db):
    port = reserve(1)
    path = root / "prometheus.yaml"
    config = (
        (SPEC / path.name)
        .read_text()
        .replace("127.0.0.1:7443", f"127.0.0.1:{db.port + 11}")
        .replace("15s", "1s")
        .replace("5s", "750ms")
    )
    path.write_text(config)
    shutil.copy(SPEC / "alerts.yaml", root)
    shutil.copy(db.home(1) / "ca.pem", root)
    (root / "metrics.token").write_text(db.auth(1)["metrics"])
    subprocess.run(
        ["promtool", "check", "config", path], env=env, check=True, timeout=10
    )
    with service(
        [
            "prometheus",
            f"--config.file={path}",
            f"--storage.tsdb.path={root}/prometheus",
            f"--web.listen-address=127.0.0.1:{port}",
        ],
        env,
        root,
    ):

        def active():
            result = query(port, 'atoll_raft_groups{provider="private",node="local"}')
            return result and float(result[0]["value"][1]) >= 1

        eventually(active)
        # Verify the shipped dashboard and scaling PromQL against a real parser.
        with (SPEC / "grafana.json").open() as f:
            panels = json.load(f)["panels"]
        for panel in panels:
            for target in panel["targets"]:
                expr = (
                    target["expr"]
                    .replace("$__rate_interval", "2m")
                    .replace("$cluster", ".*")
                    .replace("$node", ".*")
                )
                query(port, expr)
        selector = re.search(r"query: '(.+)'", (SPEC / "keda.yaml").read_text()).group(
            1
        )
        cluster = query(port, "atoll_raft_groups")[0]["metric"]["cluster"]
        eventually(
            lambda: query(port, selector.replace("REPLACE_WITH_CLUSTER_UUID", cluster))
        )
        print(
            f"Prometheus authenticated scrape, alert rules, {len(panels)} panels and KEDA query passed"
        )


def run(root, server):
    port = reserve(1)
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "NO_PROXY": "127.0.0.1",
        "AWS_ACCESS_KEY_ID": "sample",
        "AWS_SECRET_ACCESS_KEY": "local",
        "AWS_REGION": "us-east-1",
        "AWS_EC2_METADATA_DISABLED": "true",
        "GOOGLE_CLOUD_PROJECT": "atoll-test",
        "AZURE_OTLP_TRACES_ENDPOINT": "https://example.org/v1/traces",
        "AZURE_OTLP_METRICS_ENDPOINT": "https://example.org/v1/metrics",
        "DD_SITE": "datadoghq.com",
        "DD_API_KEY": "sample",
        "SPLUNK_REALM": "us1",
        "SPLUNK_ACCESS_TOKEN": "sample",
        "GRAFANA_OTLP_CREDENTIALS": TEST_AUTH,
        "ATOLL_OTLP_GATEWAY": "http://127.0.0.1:4331",
        "GRAFANA_OTLP_ENDPOINT": f"http://127.0.0.1:{server.server_port}/otlp",
        "ATOLL_OTLP_BIND": f"127.0.0.1:{port}",
    }
    configs = {}
    for path in sorted((SPEC / "profiles").glob("*.yaml")):
        args = ["--config", SPEC / "collector.yaml", "--config", path]
        exe = "otelcol-contrib" if path.stem in ("aws", "azure", "gcp") else "otelcol"
        subprocess.run([exe, "validate", *args], env=env, check=True, timeout=25)
        configs[path.stem] = args
    print("Collector validated", ", ".join(configs))
    with service(["otelcol", *configs["grafana"]], env, root):
        with Cluster(
            1,
            env={
                "OTEL_EXPORTER_OTLP_ENDPOINT": "http://" + env["ATOLL_OTLP_BIND"],
                "OTEL_METRIC_EXPORT_INTERVAL": "500",
                "OTEL_BSP_SCHEDULE_DELAY": "250",
                "NO_PROXY": "127.0.0.1",
            },
        ) as db:
            db.request(1, "/v1/sql", {"sql": "SELECT 17"})
            test_prometheus(env, root, db)
            seen = set()

            def both_received():
                while not server.events.empty():
                    path, key, payload = server.events.get()
                    assert key == "Basic " + TEST_AUTH
                    if path == "/otlp/v1/metrics":
                        received = ExportMetricsServiceRequest.FromString(payload)
                        names = {
                            m.name
                            for r in received.resource_metrics
                            for s in r.scope_metrics
                            for m in s.metrics
                        }
                        if "atoll.connections" in names:
                            seen.add("metrics")
                    elif path == "/otlp/v1/traces":
                        received = ExportTraceServiceRequest.FromString(payload)
                        if any(
                            span.name == "http.sql"
                            for r in received.resource_spans
                            for s in r.scope_spans
                            for span in s.spans
                        ):
                            seen.add("traces")
                return len(seen) == 2

            eventually(both_received)
        print(
            "Collector gateway relayed real metrics and traces to an authenticated local OTLP endpoint"
        )


if __name__ == "__main__":
    with (
        tempfile.TemporaryDirectory() as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), Sink) as server,
    ):
        server.events = SimpleQueue()
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            run(Path(tmp), server)
        finally:
            server.shutdown()
            thread.join()
