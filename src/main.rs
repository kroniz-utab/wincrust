#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! `wincrust` CrustComP Plugin: receives live WIN telemetry on one or more UDP ports and feeds
//! miniSEED records to `seedcrust` through its `mseedfifo` Driver.

mod config;
mod fifo;

use std::net::UdpSocket;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crust_config::CrustRoot;
use crust_logging::{extract_logging_level, init_daemon_tracing};
use crust_plugin_sdk::{PluginContext, PluginHooks, PluginRuntime, log_structured};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;
use win2sl_ingest::{ChannelTableHandle, IngestEngine, IngestMetrics};

use crate::config::{Receiver, WincrustConfig};
use crate::fifo::Delivery;

const PLUGIN_NAME: &str = "wincrust";
const SUMMARY_INTERVAL: Duration = Duration::from_secs(60);
/// Below the Supervisor's 15 s stop grace, so buffered records are drained or reported lost.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) fn log(level: &str, msg: &str) {
    log_structured(level, PLUGIN_NAME, msg);
}

struct Hooks {
    shutdown: mpsc::UnboundedSender<()>,
}

impl PluginHooks for Hooks {
    fn on_reload(&mut self, _ctx: &PluginContext) -> Result<(), String> {
        log(
            "WARN",
            "reload does not apply wincrust.toml or map changes; restart wincrust to apply them",
        );
        Ok(())
    }

    fn on_shutdown(&mut self) {
        let _ = self.shutdown.send(());
    }
}

struct Running {
    name: String,
    metrics: Arc<IngestMetrics>,
    delivery: Arc<Delivery>,
}

impl Running {
    fn log_summary(&self) {
        let m = self.metrics.snapshot();
        let written = self.delivery.written.load(Ordering::Relaxed);
        let connected = self.delivery.connected.load(Ordering::Relaxed);
        log(
            if connected { "INFO" } else { "WARN" },
            &format!(
                "receiver '{}' totals: packets={} records_sent={written} buffered={} \
                 unmapped={} late={} duplicate={} errors={} seedcrust={}",
                self.name,
                m.packets_received,
                m.records_packed.saturating_sub(written),
                m.unmapped_channels,
                m.late_drops,
                m.duplicate_seconds + m.duplicate_resends,
                m.decode_errors,
                if connected { "connected" } else { "waiting" },
            ),
        );
    }
}

/// Run all Receivers until `stop` fires, then flush what is buffered.
async fn serve(
    receivers: Vec<Receiver>,
    fifo_path: &Path,
    mut stop: mpsc::UnboundedReceiver<()>,
) -> Result<(), String> {
    let fifo_path: Arc<Path> = fifo_path.into();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut engines = JoinSet::new();
    let mut writers = JoinSet::new();
    let mut running = Vec::with_capacity(receivers.len());
    for Receiver {
        name,
        ingest,
        table,
    } in receivers
    {
        let addr = ingest.bind_addr;
        // The engine binds with SO_REUSEADDR, which would silently share a port already in use.
        UdpSocket::bind(addr).map_err(|e| format!("receiver '{name}': udp://{addr}: {e}"))?;
        let channels = table.entries().len();
        let (rx, metrics, engine) =
            IngestEngine::spawn(ingest, ChannelTableHandle::new(table), shutdown_rx.clone())
                .map_err(|e| format!("receiver '{name}': udp://{addr}: {e}"))?;
        log(
            "INFO",
            &format!("receiver '{name}' listening on udp://{addr} with {channels} channel(s)"),
        );
        let engine_name = name.clone();
        engines.spawn(async move { (engine_name, engine.await) });
        let delivery = Arc::new(Delivery::default());
        writers.spawn(fifo::forward(
            name.clone(),
            Arc::clone(&fifo_path),
            rx,
            Arc::clone(&delivery),
        ));
        running.push(Running {
            name,
            metrics,
            delivery,
        });
    }

    let mut summary = tokio::time::interval(SUMMARY_INTERVAL);
    summary.set_missed_tick_behavior(MissedTickBehavior::Delay);
    summary.tick().await;
    loop {
        tokio::select! {
            _ = stop.recv() => break,
            Some(ended) = engines.join_next() => {
                return Err(format!("receiver stopped unexpectedly: {ended:?}"));
            }
            Some(ended) = writers.join_next() => {
                return Err(format!("FIFO writer stopped unexpectedly: {ended:?}"));
            }
            _ = summary.tick() => running.iter().for_each(Running::log_summary),
        }
    }

    let _ = shutdown_tx.send(true);
    let drained = tokio::time::timeout(DRAIN_TIMEOUT, async {
        while engines.join_next().await.is_some() {}
        while writers.join_next().await.is_some() {}
    })
    .await;
    running.iter().for_each(Running::log_summary);
    if drained.is_err() {
        log(
            "WARN",
            "seedcrust did not take all buffered records before shutdown; they are lost",
        );
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let root = CrustRoot::resolve(None).map_err(|e| e.to_string())?;
    let ctx =
        PluginContext::load_with_root(root.clone(), PLUGIN_NAME).map_err(|e| e.to_string())?;
    let cfg: WincrustConfig = ctx.config().deserialize().map_err(|e| e.to_string())?;
    init_daemon_tracing(extract_logging_level(ctx.config()).as_deref());

    let receivers = cfg.load_receivers(root.path())?;
    if receivers.is_empty() {
        log(
            "WARN",
            "no [[receivers]] configured; idle. Add them to etc/plugins/wincrust.toml and restart",
        );
    }

    let (shutdown, stop) = mpsc::unbounded_channel();
    let mut runtime =
        PluginRuntime::with_hooks(ctx, Box::new(Hooks { shutdown })).map_err(|e| e.to_string())?;
    runtime.bind().map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("wincrust-control".to_string())
        .spawn(move || {
            if let Err(err) = runtime.run() {
                log("ERROR", &format!("control runtime failed: {err}"));
            }
        })
        .map_err(|e| format!("failed to spawn control thread: {e}"))?;

    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to build tokio runtime: {e}"))?
        .block_on(serve(receivers, &root.path().join(&cfg.fifo_path), stop))
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log("ERROR", &err);
            ExitCode::FAILURE
        }
    }
}
