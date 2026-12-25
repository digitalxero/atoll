//! Lifecycle management shared by the service binary and the integration tests.
use crate::{
    config::{Node, Tls},
    engine::{Database, Jobs},
    http,
    telemetry::Telemetry,
};
use anyhow::{Context, Result, bail};
use std::{future::Future, path::Path, sync::Arc};
use tokio::sync::{Semaphore, watch};

pub async fn serve(home: &Path, shutdown: impl Future<Output = ()>) -> Result<()> {
    let node = Arc::new(Node::load(home)?);
    let tls = Tls::load(&node)?;
    let stats = tokio::task::spawn_blocking({
        let node = node.clone();
        move || Telemetry::new(&node)
    })
    .await??;
    let (signal, stop) = watch::channel(false);
    let mut jobs = Jobs::new();
    let result = async {
        let db = Database::start(node.clone(), &tls, &mut jobs, stop.clone()).await?;
        let capacity = Arc::new(Semaphore::new(node.max_connections));
        http::start(
            db.clone(),
            &tls,
            stats.clone(),
            capacity.clone(),
            &mut jobs,
            stop.clone(),
        )
        .await?;
        crate::postgres::start(
            db.clone(),
            &tls,
            stats.clone(),
            capacity,
            &mut jobs,
            stop.clone(),
        )
        .await?;
        jobs.spawn(stats.clone().publish(db, stop.clone()));
        tracing::info!(
            node = node.node, cluster = %node.cluster, api = %node.listen(node.me().api),
            postgres = %node.listen(node.me().pg), raft = %node.listen(node.me().raft),
            "Atoll listening"
        );
        tokio::select! {
            _ = shutdown => Ok(()),
            job = jobs.join_next() => {
                let outcome = job.context("service tasks exited")?;
                outcome??;
                bail!("service task stopped unexpectedly")
            }
        }
    }
    .await;
    signal.send_replace(true);
    let mut error = result.err();
    while let Some(job) = jobs.join_next().await {
        if let Err(e) = job.map_err(anyhow::Error::from).and_then(|r| r) {
            error.get_or_insert(e);
        }
    }
    let export = tokio::task::spawn_blocking(move || stats.shutdown()).await?;
    if let Some(e) = error {
        return Err(e);
    }
    export?;
    tracing::info!("Atoll stopped");
    Ok(())
}
