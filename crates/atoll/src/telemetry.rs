//! Low-cardinality instruments shared by PostgreSQL and the native service.
//! SQL, data, bearer tokens, tenant IDs and raw URL paths are never attributes.
use crate::{config::Node, engine::Database};
use anyhow::Result;
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Gauge, Histogram, MeterProvider},
    propagation::{Extractor, TextMapPropagator},
    trace::{Span as _, SpanKind, Status, Tracer, TracerProvider},
};
use opentelemetry_otlp::{Protocol, WithExportConfig};
use opentelemetry_sdk::{
    Resource,
    metrics::SdkMeterProvider,
    propagation::TraceContextPropagator,
    trace::{SdkTracer, SdkTracerProvider, Span},
};
use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

const BOUNDS: [f64; 11] = [
    0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 1.0, 5.0,
];
const OPERATIONS: [&str; 12] = [
    "http.read",
    "http.write",
    "http.changes",
    "http.sql",
    "http.admin",
    "http.auth",
    "postgres.read",
    "postgres.write",
    "postgres.transaction",
    "postgres.copy",
    "postgres.auth",
    "postgres.other",
];
const INSTRUMENTS: [&str; 24] = [
    "atoll.connections",
    "atoll.connections.limit",
    "atoll.inflight",
    "atoll.subscriptions",
    "atoll.queue.depth",
    "atoll.pending",
    "atoll.rows",
    "atoll.data.bytes",
    "atoll.data.limit.bytes",
    "atoll.data.max.ratio",
    "atoll.rows.written",
    "atoll.transactions.committed",
    "atoll.raft.log.bytes",
    "atoll.raft.leaders",
    "atoll.raft.elections",
    "atoll.raft.lag",
    "atoll.raft.groups",
    "atoll.raft.unavailable",
    "atoll.process.memory.bytes",
    "atoll.process.cpu.seconds",
    "atoll.storage.free.bytes",
    "atoll.storage.used.bytes",
    "atoll.uptime.seconds",
    "atoll.stream.resets",
];
#[derive(Default)]
struct Counts {
    total: AtomicU64,
    errors: AtomicU64,
    nanos: AtomicU64,
    buckets: [AtomicU64; BOUNDS.len()],
}
struct Export {
    metrics: SdkMeterProvider,
    traces: SdkTracerProvider,
    tracer: SdkTracer,
    requests: Counter<u64>,
    duration: Histogram<f64>,
    gauges: BTreeMap<&'static str, Gauge<f64>>,
}
struct Headers<'a>(&'a axum::http::HeaderMap);
impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.to_str().ok()
    }
    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(|k| k.as_str()).collect()
    }
}
pub struct Telemetry {
    start: Instant,
    export: Option<Export>,
    counts: BTreeMap<&'static str, Counts>,
    active: AtomicU64,
    connections: AtomicU64,
    resets: AtomicU64,
}

pub struct Connection(Arc<Telemetry>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Relaxed);
    }
}
pub struct Measurement {
    stats: Arc<Telemetry>,
    operation: &'static str,
    start: Instant,
    span: Option<Span>,
    success: bool,
}
impl Measurement {
    pub fn finish(mut self, success: bool) {
        self.success = success;
    }
}
impl Drop for Measurement {
    fn drop(&mut self) {
        let elapsed = self.start.elapsed();
        let seconds = elapsed.as_secs_f64();
        self.stats.active.fetch_sub(1, Relaxed);
        let counts = &self.stats.counts[self.operation];
        counts.total.fetch_add(1, Relaxed);
        if !self.success {
            counts.errors.fetch_add(1, Relaxed);
        }
        counts.nanos.fetch_add(elapsed.as_nanos() as u64, Relaxed);
        if let Some(i) = BOUNDS.iter().position(|bound| seconds <= *bound) {
            counts.buckets[i].fetch_add(1, Relaxed);
        }
        if let Some(export) = &self.stats.export {
            let tags = [
                KeyValue::new("db.operation.name", self.operation),
                KeyValue::new("error", !self.success),
            ];
            export.requests.add(1, &tags);
            export.duration.record(seconds, &tags);
        }
        if let Some(span) = self.span.as_mut() {
            if !self.success {
                span.set_status(Status::error("request failed"));
            }
            span.end();
        }
    }
}
impl Export {
    fn new(node: &Node) -> Result<Option<Self>> {
        let enabled = |name: &str| env::var(name).is_ok_and(|v| !v.trim().is_empty());
        let general = enabled("OTEL_EXPORTER_OTLP_ENDPOINT");
        let metrics_on = (general || enabled("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT"))
            && env::var("OTEL_METRICS_EXPORTER").as_deref() != Ok("none");
        let traces_on = (general || enabled("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"))
            && env::var("OTEL_TRACES_EXPORTER").as_deref() != Ok("none");
        if (!metrics_on && !traces_on) || env::var("OTEL_SDK_DISABLED").as_deref() == Ok("true") {
            return Ok(None);
        }
        let peer = node.me();
        let resource = Resource::builder()
            .with_service_name("atoll")
            .with_attributes([
                KeyValue::new("service.version", env!("CARGO_PKG_VERSION")),
                KeyValue::new(
                    "service.instance.id",
                    format!("{}/{}", node.cluster, peer.name),
                ),
                KeyValue::new("atoll.node", peer.name.clone()),
                KeyValue::new("atoll.cluster", node.cluster.to_string()),
                KeyValue::new("cloud.provider", peer.provider.clone()),
                KeyValue::new("cloud.region", peer.region.clone()),
            ])
            .build();
        let mut metrics = SdkMeterProvider::builder().with_resource(resource.clone());
        if metrics_on {
            metrics = metrics.with_periodic_exporter(
                opentelemetry_otlp::MetricExporter::builder()
                    .with_http()
                    .with_protocol(Protocol::HttpBinary)
                    .build()?,
            );
        }
        let metrics = metrics.build();
        let mut traces = SdkTracerProvider::builder().with_resource(resource);
        if traces_on {
            traces = traces.with_batch_exporter(
                opentelemetry_otlp::SpanExporter::builder()
                    .with_http()
                    .with_protocol(Protocol::HttpBinary)
                    .build()?,
            );
        }
        let traces = traces.build();
        let tracer = traces.tracer("atoll");
        let meter = metrics.meter("atoll");
        let requests = meter.u64_counter("atoll.requests").build();
        let duration = meter
            .f64_histogram("atoll.request.duration")
            .with_unit("s")
            .with_boundaries(BOUNDS.to_vec())
            .build();
        let gauges = INSTRUMENTS
            .into_iter()
            .map(|name| (name, meter.f64_gauge(name).build()))
            .collect();
        Ok(Some(Self {
            metrics,
            traces,
            tracer,
            requests,
            duration,
            gauges,
        }))
    }
}
impl Telemetry {
    /// OTLP HTTP exporters own blocking runtimes. Create and close off Tokio workers.
    pub fn new(node: &Node) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            start: Instant::now(),
            export: Export::new(node)?,
            counts: OPERATIONS
                .into_iter()
                .map(|op| (op, Counts::default()))
                .collect(),
            active: AtomicU64::default(),
            connections: AtomicU64::default(),
            resets: AtomicU64::default(),
        }))
    }
    pub fn shutdown(&self) -> Result<()> {
        if let Some(export) = &self.export {
            let metrics = export.metrics.shutdown();
            let traces = export.traces.shutdown();
            metrics?;
            traces?;
        }
        Ok(())
    }
    pub fn accept(self: &Arc<Self>) -> Connection {
        self.connections.fetch_add(1, Relaxed);
        Connection(self.clone())
    }
    pub fn exporting(&self) -> bool {
        self.export.is_some()
    }
    pub fn reset_stream(&self) {
        self.resets.fetch_add(1, Relaxed);
    }
    pub fn begin(
        self: &Arc<Self>,
        name: &'static str,
        headers: Option<&axum::http::HeaderMap>,
    ) -> Measurement {
        let operation = if self.counts.contains_key(name) {
            name
        } else {
            "postgres.other"
        };
        let span = self.export.as_ref().map(|export| {
            let context = headers
                .map(|h| TraceContextPropagator::new().extract(&Headers(h)))
                .unwrap_or_default();
            export
                .tracer
                .span_builder(operation)
                .with_kind(SpanKind::Server)
                .with_attributes([
                    KeyValue::new("db.system.name", "atoll"),
                    KeyValue::new("db.operation.name", operation),
                ])
                .start_with_context(&export.tracer, &context)
        });
        self.active.fetch_add(1, Relaxed);
        Measurement {
            stats: self.clone(),
            operation,
            start: Instant::now(),
            span,
            success: false,
        }
    }
    pub fn samples(&self, db: &Database) -> BTreeMap<&'static str, f64> {
        let groups = db.status();
        let sum = |f: fn(&crate::engine::Status) -> u64| groups.iter().map(f).sum::<u64>() as f64;
        let mut values = BTreeMap::from([
            ("atoll.connections", self.connections.load(Relaxed) as f64),
            ("atoll.connections.limit", db.node.max_connections as f64),
            ("atoll.inflight", self.active.load(Relaxed) as f64),
            ("atoll.subscriptions", sum(|r| r.subscriptions as u64)),
            ("atoll.queue.depth", sum(|r| r.queue as u64)),
            ("atoll.pending", sum(|r| r.pending as u64)),
            ("atoll.rows", sum(|r| r.rows as u64)),
            ("atoll.data.bytes", sum(|r| r.data_bytes as u64)),
            ("atoll.data.limit.bytes", sum(|r| r.data_limit as u64)),
            (
                "atoll.data.max.ratio",
                groups
                    .iter()
                    .map(|r| r.data_bytes as f64 / r.data_limit.max(1) as f64)
                    .fold(0.0, f64::max),
            ),
            ("atoll.rows.written", sum(|r| r.rows_written)),
            ("atoll.transactions.committed", sum(|r| r.transactions)),
            ("atoll.raft.log.bytes", sum(|r| r.log_bytes)),
            (
                "atoll.raft.leaders",
                groups
                    .iter()
                    .filter(|r| r.leader == Some(db.node.node))
                    .count() as f64,
            ),
            ("atoll.raft.elections", sum(|r| r.elections)),
            (
                "atoll.raft.lag",
                groups
                    .iter()
                    .flat_map(|r| r.replication_lag.values())
                    .copied()
                    .max()
                    .unwrap_or(0) as f64,
            ),
            ("atoll.raft.groups", groups.len() as f64),
            (
                "atoll.raft.unavailable",
                sum(|r| u64::from(r.leader.is_none())),
            ),
            ("atoll.uptime.seconds", self.start.elapsed().as_secs_f64()),
            ("atoll.stream.resets", self.resets.load(Relaxed) as f64),
        ]);
        let stored = groups
            .iter()
            .filter_map(|r| {
                db.node
                    .home
                    .join(format!("group-{}.redb", r.id))
                    .metadata()
                    .ok()
            })
            .map(|m| m.len())
            .sum::<u64>();
        values.insert("atoll.storage.used.bytes", stored as f64);
        #[cfg(unix)]
        {
            use rustix::time::{ClockId, clock_gettime};
            let usage = clock_gettime(ClockId::ProcessCPUTime);
            values.insert(
                "atoll.process.cpu.seconds",
                usage.tv_sec as f64 + f64::from(usage.tv_nsec as i32) * 1e-9,
            );
            if let Ok(stats) = rustix::fs::statvfs(&db.node.home) {
                values.insert(
                    "atoll.storage.free.bytes",
                    stats.f_bavail as f64 * stats.f_frsize as f64,
                );
            }
        }
        #[cfg(target_os = "linux")]
        if let Ok(status) = std::fs::read_to_string("/proc/self/status")
            && let Some(memory) = status.lines().find_map(|s| {
                s.strip_prefix("VmRSS:")?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
        {
            values.insert("atoll.process.memory.bytes", (memory * 1024) as f64);
        }
        values
    }
    pub async fn publish(
        self: Arc<Self>,
        db: Arc<Database>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {_=stop.changed()=>break,_=interval.tick()=>{
                if let Some(export)=&self.export{
                    for (key,value) in self.samples(&db){export.gauges[key].record(value,&[]);}
                }
            }}
        }
        Ok(())
    }
    pub fn prometheus(&self, db: &Database) -> String {
        let mut output = String::new();
        let peer = db.node.me();
        let labels = format!(
            "cluster=\"{}\",node=\"{}\",provider=\"{}\",region=\"{}\"",
            db.node.cluster, peer.name, peer.provider, peer.region
        );
        for (name, value) in self.samples(db) {
            let key = name.replace('.', "_");
            let _ = writeln!(output, "# TYPE {key} gauge\n{key}{{{labels}}} {value}");
        }
        output.push_str("# TYPE atoll_requests_total counter\n# TYPE atoll_errors_total counter\n# TYPE atoll_request_duration_seconds histogram\n");
        for (op, c) in &self.counts {
            let labels = format!("{labels},operation=\"{op}\"");
            let sum = c.nanos.load(Relaxed) as f64 / 1e9;
            let errors = c.errors.load(Relaxed);
            let mut accum = 0;
            for (index, bound) in BOUNDS.iter().enumerate() {
                accum += c.buckets[index].load(Relaxed);
                let _ = writeln!(
                    output,
                    "atoll_request_duration_seconds_bucket{{{labels},le=\"{bound}\"}} {accum}"
                );
            }
            let count = c.total.load(Relaxed);
            let _ = writeln!(
                output,
                "atoll_request_duration_seconds_bucket{{{labels},le=\"+Inf\"}} {count}"
            );
            let _ = writeln!(
                output,
                "atoll_request_duration_seconds_sum{{{labels}}} {sum}"
            );
            let _ = writeln!(
                output,
                "atoll_request_duration_seconds_count{{{labels}}} {count}"
            );
            let _ = writeln!(output, "atoll_requests_total{{{labels}}} {count}");
            let _ = writeln!(output, "atoll_errors_total{{{labels}}} {errors}");
        }
        output
    }
}
