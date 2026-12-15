use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::net::unix::pipe::{OpenOptions, Sender};
use tokio::sync::mpsc;
use win2sl_ingest::IngestFrame;

use crate::log;

const RETRY: Duration = Duration::from_millis(200);
const WARN_AFTER: Duration = Duration::from_secs(5);

/// Delivery state of one Receiver, read by the periodic summary.
#[derive(Default)]
pub struct Delivery {
    pub connected: AtomicBool,
    pub written: AtomicU64,
}

/// Forward a Receiver's records to the Ingest FIFO until the engine closes the channel.
///
/// While `seedcrust` is away the current record is retried and the rest wait in the channel.
/// Several Receivers share the FIFO: a 512-byte write is below `PIPE_BUF`, so it is atomic.
pub async fn forward(
    receiver: String,
    path: Arc<Path>,
    mut rx: mpsc::Receiver<IngestFrame>,
    delivery: Arc<Delivery>,
) {
    let mut fifo = connect(&receiver, &path, || rx.is_closed() && rx.is_empty()).await;
    delivery.connected.store(fifo.is_some(), Ordering::Relaxed);
    while let Some(frame) = rx.recv().await {
        let IngestFrame::Packed(record) = frame else {
            continue;
        };
        loop {
            if fifo.is_none() {
                fifo = connect(&receiver, &path, || false).await;
                delivery.connected.store(true, Ordering::Relaxed);
            }
            let Some(sender) = fifo.as_mut() else {
                continue;
            };
            match sender.write_all(&record.bytes).await {
                Ok(()) => {
                    delivery.written.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                Err(err) => {
                    delivery.connected.store(false, Ordering::Relaxed);
                    fifo = None;
                    log(
                        "WARN",
                        &format!(
                            "receiver '{receiver}': seedcrust stopped reading ({err}); buffering"
                        ),
                    );
                }
            }
        }
    }
}

/// Wait until `seedcrust` has the FIFO open for reading, or until `give_up` says so.
async fn connect(receiver: &str, path: &Path, give_up: impl Fn() -> bool) -> Option<Sender> {
    let started = Instant::now();
    let mut warned = false;
    loop {
        match OpenOptions::new().open_sender(path) {
            Ok(sender) => {
                log(
                    "INFO",
                    &format!(
                        "receiver '{receiver}': feeding seedcrust via {}",
                        path.display()
                    ),
                );
                return Some(sender);
            }
            Err(_) if give_up() => return None,
            Err(err) => {
                if !warned && started.elapsed() >= WARN_AFTER {
                    warned = true;
                    log(
                        "WARN",
                        &format!(
                            "receiver '{receiver}': {} has no reader ({err}); buffering. Check that \
                         seedcrust is running and that etc/plugins/seedcrust.toml has a \
                         [[drivers.mseedfifo]] with this fifo_path",
                            path.display()
                        ),
                    );
                }
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}
