# Observe a peer

Atoll exports metrics and request traces from the database. Each peer reports
its own load and the placement groups it actually hosts. Use dashboards to
decide **which peer** is under pressure before changing capacity.

## Prometheus and Grafana

1. Copy [prometheus.yaml](../deploy/observability/prometheus.yaml) and
   [alerts.yaml](../deploy/observability/alerts.yaml) into a private Prometheus
   configuration directory. Add the peer's `ca.pem` and a `metrics.token`
   file containing just that peer's `metrics` token. Restrict the token to the
   Prometheus account.
2. Edit the scrape target to match the DNS name on the certificate. Each peer
   has its own token. Give each scrape job a unique name and adjust the
   `up{job="atoll"}` alert selector when using multiple jobs. Leave certificate
   verification enabled. The metrics role needs no row access.
3. Run `promtool check config prometheus.yaml`, start Prometheus with
   `--config.file=prometheus.yaml` and check `up{job="atoll"}`.
4. Import [grafana.json](../deploy/observability/grafana.json) in Grafana
   and select the Prometheus data source. The cluster and node selectors
   control all 14 panels.

The `/metrics` endpoint needs a bearer token. `/health/live` and
`/health/ready` return only HTTP status. An unavailable placement makes a
peer unready while the server and unaffected placements can still respond.
Use readiness for routing and liveness for restart checks.

## OpenTelemetry

Set these variables **on Atoll**. With no endpoint, Atoll makes no external
telemetry connection. The Prometheus endpoint still works.

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_METRIC_EXPORT_INTERVAL=10000
export OTEL_SERVICE_NAME=atoll
atoll --home cluster/node-1 serve
```

The exporter uses [OTLP over HTTP with protobuf](https://opentelemetry.io/docs/specs/otlp/).
A general endpoint is a base URL. Signal-specific
`OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` and `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`
are complete URLs. Use `OTEL_METRICS_EXPORTER=none` or
`OTEL_TRACES_EXPORTER=none` to disable one signal. Use `OTEL_SDK_DISABLED=true`
to disable both exports. Leave the local hop on loopback. For remote collection
use a private TLS endpoint or run the Collector beside the peer.

Each resource includes `service.name`, `service.instance.id`,
`service.version`, `cloud.provider`, `cloud.region`, `atoll.node` and
`atoll.cluster`. Placement labels come from the configured topology. They
are operator assertions. Operation names are bounded and contain no SQL,
URL arguments, tokens or row values. HTTP spans accept `traceparent`. Limit
access to telemetry because topology, volume and timing are operational data.

### Route telemetry

Install the [Collector](https://opentelemetry.io/docs/collector/configuration/).
Pass the common file and one profile. Use a secret store to provide account
values to the Collector process, separately from Atoll. Profiles use the
standard distribution except for authenticated cloud providers, which need
`otelcol-contrib`. From the checkout root, for example, run

```sh
otelcol --config deploy/observability/collector.yaml \
  --config deploy/observability/profiles/grafana.yaml
```

| Profile | Collector inputs |
| --- | --- |
| [Grafana Cloud](https://grafana.com/docs/grafana-cloud/send-data/otlp/send-data-otlp/) | `grafana.yaml` uses `GRAFANA_OTLP_ENDPOINT` including `/otlp` and `GRAFANA_OTLP_CREDENTIALS` as the base64 of `instance-id:token`. |
| [Datadog](https://docs.datadoghq.com/opentelemetry/setup/collector_exporter/) | `datadog.yaml` uses `DD_SITE` such as `datadoghq.com` and `DD_API_KEY`. |
| [Splunk Observability Cloud](https://help.splunk.com/en/splunk-observability-cloud/manage-data/splunk-distribution-of-the-opentelemetry-collector/get-started-with-the-splunk-distribution-of-the-opentelemetry-collector/collector-components/exporters/otlphttp-exporter) | `splunk.yaml` takes `SPLUNK_REALM` and `SPLUNK_ACCESS_TOKEN`. |
| [AWS CloudWatch and X-Ray](https://docs.aws.amazon.com/AmazonCloudWatch/latest/monitoring/CloudWatch-OTLPEndpoint.html) | `aws.yaml` takes `AWS_REGION` and an AWS role with permission to ingest OTLP metrics and traces. The example targets the commercial AWS partition. |
| [Google Cloud Observability](https://docs.cloud.google.com/stackdriver/docs/otlp/migrate-collector-to-otlp-exporters) | `gcp.yaml` uses `GOOGLE_CLOUD_PROJECT` for the project and quota, application default credentials and the Telemetry API. |
| [Azure Monitor](https://learn.microsoft.com/en-us/azure/azure-monitor/fundamentals/opentelemetry-protocol-ingestion) | `azure.yaml` uses the default Azure credential chain. Supply the two full ingestion URLs in `AZURE_OTLP_METRICS_ENDPOINT` and `AZURE_OTLP_TRACES_ENDPOINT` for the provisioned data collection rules. |
| Private infrastructure | `otlp.yaml` uses `ATOLL_OTLP_GATEWAY`, the base URL of your compatible gateway. |

Validate with `otelcol validate` or `otelcol-contrib validate` and the same
two configuration arguments. Confirm both signals arrive in your own account.
The automated test validates every profile with a local environment and
decodes both signals after a real Collector relay to a local OTLP receiver.
It does not exercise provider IAM, quotas or regional availability.

## Scaling signals

Prometheus labels are `cluster`, `node`, `provider` and `region`. Request
series include `operation`. OTLP names use dots in place of underscores.
Peer-wide samples refresh once per second. Wait for more than one scrape
before relying on a rate.

| Question | PromQL |
| --- | --- |
| Is a client pool saturating its peer? | `atoll_connections / atoll_connections_limit` |
| Is the busiest placement approaching its data limit? | `max by (cluster, node) (atoll_data_max_ratio)` |
| Are commands backing up? | `max_over_time(atoll_queue_depth[2m])` |
| Is replication falling behind? | `max by (cluster) (atoll_raft_lag)` |
| How many CPU cores are in use? | `rate(atoll_process_cpu_seconds[2m])` |
| How much disk space is left? | `min by (cluster, node) (atoll_storage_free_bytes)` |
| Are clients having to resnapshot? | `rate(atoll_stream_resets[5m])` |
| What is the rate of requests arriving here? | `sum by (cluster, node, operation) (rate(atoll_requests_total[2m]))` |

Use [keda.yaml](../deploy/observability/keda.yaml) as an example for scaling
a **stateless application tier**. Set the cluster UUID, workload, query and
threshold for your application. The sample assumes a private Prometheus
service in Kubernetes. Change the URL and authentication to match your
deployment. The sample threshold is illustrative.

Membership is fixed in this preview. Never clone an existing peer volume,
turn a group of voters into an autoscaling group or remove voters to scale
in. Use disk, CPU and memory signals to plan capacity. High replication lag
calls for checking links, storage latency and quorum first. Rolling work on a
two-voter group interrupts writes to that group.

`atoll_transactions_committed` and `atoll_rows_written` are cumulative
applied counts **per peer**. Summing them over replicas counts the same
commit multiple times. They measure different things when a transaction
updates multiple rows. A change subscription can span several groups. Each
group registration contributes to `atoll_subscriptions`.
