#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

//! `wincrust` CrustComP Plugin: receives live WIN telemetry over UDP or from an MQTT broker and
//! feeds miniSEED records to `seedcrust` through its `mseedfifo` Driver.

mod config;
mod fifo;
mod mq2raw;

use std::net::{SocketAddr, UdpSocket};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crustcomp_sdk::config::CrustRoot;
use crustcomp_sdk::logging::{extract_logging_level, init_daemon_tracing};
use crustcomp_sdk::plugin::{PluginContext, PluginHooks, PluginRuntime, log_structured};
use socket2::SockRef;
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinError, JoinSet};
use tokio::time::MissedTickBehavior;
use win2sl_codec::ChannelTable;
use win2sl_ingest::{ChannelTableHandle, IngestConfig, IngestEngine, IngestError, IngestMetrics};

use crate::config::{Receiver, WincrustConfig};
use crate::fifo::Delivery;
use crate::mq2raw::Subscription;

const PLUGIN_NAME: &str = "wincrust";
/// MQTT messages waiting for an engine. It rarely lags, as `pump` never lets it block.
const PAYLOAD_QUEUE: usize = 256;
const SUMMARY_INTERVAL: Duration = Duration::from_secs(60);
/// Below the 15 s stop grace set in defaults.toml, so buffered records are reported lost before
/// the Supervisor SIGKILLs us.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
/// After that, time for the engines to hand over and count what can no longer be delivered.
const COUNT_TIMEOUT: Duration = Duration::from_secs(2);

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
    /// Log the totals and return the records packed but neither delivered nor dropped.
    fn log_summary(&self) -> u64 {
        // Read before `records_packed`, which only grows, so `buffered` fits the logged numbers.
        let written = self.delivery.written.load(Ordering::Relaxed);
        let dropped = self.delivery.dropped.load(Ordering::Relaxed);
        let connected = self.delivery.connected.load(Ordering::Relaxed);
        let m = self.metrics.snapshot();
        let buffered = m.records_packed.saturating_sub(written + dropped);
        log(
            if connected { "INFO" } else { "WARN" },
            &format!(
                "receiver '{}' totals: packets={} records_sent={written} buffered={buffered} \
                 dropped={dropped} unmapped={} late={} future={} duplicate={} errors={} seedcrust={}",
                self.name,
                m.packets_received,
                m.unmapped_channels,
                m.late_drops,
                m.ts_window_drops,
                m.duplicate_seconds + m.duplicate_resends,
                m.decode_errors,
                if connected { "connected" } else { "waiting" },
            ),
        );
        buffered
    }
}

enum Input {
    Udp(UdpSocket),
    Mq2raw(Box<Subscription>),
}

/// A Receiver whose UDP socket, if it has one, is already bound, before any task starts.
struct BoundReceiver {
    name: String,
    ingest: IngestConfig,
    table: ChannelTable,
    input: Input,
}

/// Bind every UDP Receiver's socket with exclusive (no `SO_REUSEADDR`) std sockets.
///
/// Runs before the control socket is bound, so a port conflict rejects the whole config
/// instead of leaving some Receivers running.
fn bind_receivers(receivers: Vec<Receiver>) -> Result<Vec<BoundReceiver>, String> {
    let mut bound = Vec::with_capacity(receivers.len());
    for Receiver {
        name,
        mq2raw,
        ingest,
        table,
    } in receivers
    {
        if let Some(subscription) = mq2raw {
            bound.push(BoundReceiver {
                name,
                ingest,
                table,
                input: Input::Mq2raw(Box::new(subscription)),
            });
            continue;
        }
        let addr: SocketAddr = ingest.bind_addr;
        let socket =
            UdpSocket::bind(addr).map_err(|e| format!("receiver '{name}': udp://{addr}: {e}"))?;
        SockRef::from(&socket)
            .set_recv_buffer_size(ingest.so_rcvbuf_bytes)
            .map_err(|e| format!("receiver '{name}': udp://{addr}: SO_RCVBUF: {e}"))?;
        socket
            .set_nonblocking(true)
            .map_err(|e| format!("receiver '{name}': udp://{addr}: {e}"))?;
        bound.push(BoundReceiver {
            name,
            ingest,
            table,
            input: Input::Udp(socket),
        });
    }
    Ok(bound)
}

type Engines = JoinSet<(String, Result<Result<(), IngestError>, JoinError>)>;

/// Wait until a Receiver ends or a pump or writer panics, and say what happened.
/// Never returns while there are no tasks, so an idle wincrust stays up.
async fn first_failure(
    engines: &mut Engines,
    pumps: &mut JoinSet<()>,
    writers: &mut JoinSet<()>,
) -> String {
    // A pump or writer only ends normally because its Receiver did, so leave naming the cause
    // to the Receiver's own result.
    tokio::select! {
        Some(ended) = engines.join_next() => match ended {
            Ok((name, Ok(Ok(())))) => format!("receiver '{name}' stopped unexpectedly"),
            Ok((name, Ok(Err(err)))) => format!("receiver '{name}' failed: {err}"),
            Ok((name, Err(err))) => format!("receiver '{name}' failed: {err}"),
            Err(err) => format!("receiver failed: {err}"),
        },
        Some(Err(err)) = pumps.join_next() => format!("buffer pump failed: {err}"),
        Some(Err(err)) = writers.join_next() => format!("FIFO writer failed: {err}"),
        else => std::future::pending().await,
    }
}

/// Run all Receivers until `stop` fires or one of them fails, then flush what is buffered.
async fn serve(
    receivers: Vec<BoundReceiver>,
    fifo_path: &Path,
    buffer_records: usize,
    mut stop: mpsc::UnboundedReceiver<()>,
) -> Result<(), String> {
    let fifo_path: Arc<Path> = fifo_path.into();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut engines = Engines::new();
    let mut pumps = JoinSet::new();
    let mut writers = JoinSet::new();
    let mut running = Vec::with_capacity(receivers.len());
    for BoundReceiver {
        name,
        ingest,
        table,
        input,
    } in receivers
    {
        let addr = ingest.bind_addr;
        let channels = table.entries().len();
        let wait = ingest.jitter_secs + ingest.max_flush_latency_secs;
        let table = ChannelTableHandle::new(table);
        let (rx, metrics, engine) = match input {
            Input::Udp(socket) => {
                let handles = tokio::net::UdpSocket::from_std(socket)
                    .map_err(IngestError::from)
                    .and_then(|socket| {
                        IngestEngine::spawn_with_socket(ingest, socket, table, shutdown_rx.clone())
                    })
                    .map_err(|e| format!("receiver '{name}': udp://{addr}: {e}"))?;
                log(
                    "INFO",
                    &format!(
                        "receiver '{name}' listening on udp://{addr} with {channels} channel(s), \
                         data waits up to {wait} s"
                    ),
                );
                handles
            }
            Input::Mq2raw(subscription) => {
                let (tx, payloads) = mpsc::channel(PAYLOAD_QUEUE);
                let handles =
                    IngestEngine::spawn_with_payloads(ingest, payloads, table, shutdown_rx.clone())
                        .map_err(|e| format!("receiver '{name}': {e}"))?;
                log(
                    "INFO",
                    &format!(
                        "receiver '{name}' connecting to {subscription} with {channels} channel(s), \
                         data waits up to {wait} s"
                    ),
                );
                // Not joined: it ends with the engine, and the engine ends if it panics.
                tokio::spawn(mq2raw::subscribe(name.clone(), *subscription, tx));
                handles
            }
        };
        let engine_name = name.clone();
        engines.spawn(async move { (engine_name, engine.await) });
        let delivery = Arc::new(Delivery::default());
        let (buffered_tx, buffered_rx) = mpsc::channel(buffer_records);
        pumps.spawn(fifo::pump(
            name.clone(),
            rx,
            buffered_tx,
            Arc::clone(&delivery),
            shutdown_rx.clone(),
        ));
        writers.spawn(fifo::forward(
            name.clone(),
            Arc::clone(&fifo_path),
            buffered_rx,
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
    let ended = loop {
        tokio::select! {
            _ = stop.recv() => break Ok(()),
            failure = first_failure(&mut engines, &mut pumps, &mut writers) => break Err(failure),
            _ = summary.tick() => running.iter().for_each(|r| {
                r.log_summary();
            }),
        }
    };

    let _ = shutdown_tx.send(true);
    let drained = tokio::time::timeout(DRAIN_TIMEOUT, async {
        while writers.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        // Stop delivering first, so the totals below are final.
        writers.shutdown().await;
        let _ = tokio::time::timeout(COUNT_TIMEOUT, async {
            while pumps.join_next().await.is_some() {}
        })
        .await;
    }
    let lost: u64 = running.iter().map(Running::log_summary).sum();
    if lost > 0 {
        log(
            "WARN",
            &format!("seedcrust did not take all buffered records before shutdown; lost={lost}"),
        );
    }
    ended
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
    let receivers = bind_receivers(receivers)?;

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
        .block_on(serve(
            receivers,
            &root.path().join(&cfg.fifo_path),
            cfg.buffer_records as usize,
            stop,
        ))
}

fn main() -> ExitCode {
    // Before anything else: without this, asking for the version starts the daemon.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version" || arg == "-V")
    {
        println!("{PLUGIN_NAME} {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log("ERROR", &err);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;
    use win2sl_codec::win::{ChannelBlock, SecondBlock, WinFormat, choose_sample_size};
    use win2sl_codec::{TzOffset, WinCalendarTime};

    use super::*;

    fn receiver(name: &str, bind: SocketAddr) -> Receiver {
        Receiver {
            name: name.to_string(),
            mq2raw: None,
            ingest: IngestConfig {
                bind_addr: bind,
                ..IngestConfig::default()
            },
            table: ChannelTable::default(),
        }
    }

    #[test]
    fn occupied_port_for_second_receiver_fails_naming_it() {
        let occupied = UdpSocket::bind("127.0.0.1:0").unwrap();
        let occupied_addr = occupied.local_addr().unwrap();
        let any_port = "127.0.0.1:0".parse().unwrap();
        let receivers = vec![receiver("a", any_port), receiver("b", occupied_addr)];
        let Err(err) = bind_receivers(receivers) else {
            panic!("expected the occupied port to be rejected");
        };
        assert!(err.contains("receiver 'b'"), "{err}");
        assert!(err.contains(&occupied_addr.to_string()), "{err}");
    }

    #[tokio::test]
    async fn first_failure_names_the_cause() {
        let (mut engines, mut pumps, mut writers) =
            (Engines::new(), JoinSet::new(), JoinSet::new());
        // The pump and writer of a dead Receiver end first; the Receiver is still the one named.
        pumps.spawn(async {});
        writers.spawn(async {});
        engines.spawn(async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            ("a".to_string(), Ok(Ok(())))
        });
        assert_eq!(
            first_failure(&mut engines, &mut pumps, &mut writers).await,
            "receiver 'a' stopped unexpectedly"
        );
        engines.spawn(std::future::pending());
        writers.spawn(async { panic!("boom") });
        let msg = first_failure(&mut engines, &mut pumps, &mut writers).await;
        assert!(
            msg.starts_with("FIFO writer failed") && msg.contains("boom"),
            "{msg}"
        );
    }

    fn udp_addr(bound: &BoundReceiver) -> SocketAddr {
        let Input::Udp(socket) = &bound.input else {
            panic!("expected a UDP receiver");
        };
        socket.local_addr().unwrap()
    }

    /// One second of data on Channel ID 0A01, as a UDP packet.
    fn packet() -> Vec<u8> {
        let second = win2sl_codec::encode_win1_second_block(&SecondBlock {
            format: WinFormat::Win1,
            time: WinCalendarTime::from_unix_nanos(1_767_225_600_000_000_000, TzOffset::UTC)
                .unwrap(),
            raw_byte7: 0,
            raw_bytes8_11: [0; 4],
            channels: vec![ChannelBlock {
                channel_id: 0x0A01,
                sample_size: choose_sample_size(&[1, 2]),
                sample_rate: 2,
                org_id: None,
                net_id: None,
                samples: vec![1, 2],
                minute_packed: false,
            }],
        });
        win2sl_codec::udp::encode_unmerged_udp(1, 1, &second.unwrap())
    }

    /// A Receiver whose engine panics on its first mapped data.
    fn dying_receiver() -> Receiver {
        let mut dying = receiver("a", "127.0.0.1:0".parse().unwrap());
        dying.table = ChannelTable::parse_win2sl_map_bytes(b"0A01 IA.AAA.00 BHZ\n").unwrap();
        dying.ingest.jitter_secs = 0;
        // Overflows the flush deadline, so the engine panics on its first mapped data.
        dying.ingest.max_flush_latency_secs = u64::MAX;
        dying
    }

    /// A Receiver that dies while running ends `serve`, and so the process, with an error.
    #[tokio::test]
    async fn serve_fails_when_a_receiver_dies() {
        let bound = bind_receivers(vec![dying_receiver()]).unwrap();
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&packet(), udp_addr(&bound[0])).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let (_shutdown, stop) = mpsc::unbounded_channel();
        let served = tokio::time::timeout(
            Duration::from_secs(5),
            serve(bound, &dir.path().join("wincrust.fifo"), 4, stop),
        )
        .await
        .expect("serve kept running without its Receiver");
        let err = served.unwrap_err();
        assert!(err.contains("receiver 'a' failed"), "{err}");
    }

    /// What the other Receivers still hold is delivered before `serve` returns the failure.
    #[tokio::test]
    async fn serve_drains_the_other_receivers_when_one_dies() {
        let mut healthy = receiver("b", "127.0.0.1:0".parse().unwrap());
        healthy.table = ChannelTable::parse_win2sl_map_bytes(b"0A01 IA.BBB.00 BHZ\n").unwrap();
        // Holds the record in the engine until the shutdown flush.
        healthy.ingest.jitter_secs = 60;
        healthy.ingest.max_flush_latency_secs = 60;
        let bound = bind_receivers(vec![healthy, dying_receiver()]).unwrap();
        let (healthy_addr, dying_addr) = (udp_addr(&bound[0]), udp_addr(&bound[1]));

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("wincrust.fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.unwrap().success());
        let mut reader = tokio::net::unix::pipe::OpenOptions::new()
            .open_receiver(&fifo)
            .unwrap();

        tokio::spawn(async move {
            let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
            sender.send_to(&packet(), healthy_addr).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            sender.send_to(&packet(), dying_addr).unwrap();
        });
        let (_shutdown, stop) = mpsc::unbounded_channel();
        let served = tokio::time::timeout(Duration::from_secs(5), serve(bound, &fifo, 4, stop))
            .await
            .expect("serve did not return");
        let err = served.unwrap_err();
        assert!(err.contains("receiver 'a' failed"), "{err}");

        let mut record = [0u8; 512];
        tokio::time::timeout(Duration::from_secs(1), reader.read_exact(&mut record))
            .await
            .expect("no record delivered")
            .expect("the healthy Receiver's record was dropped");
    }
}
