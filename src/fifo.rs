use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncWriteExt, Interest};
use tokio::net::unix::pipe::{OpenOptions, Sender};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::sync::watch;
use win2sl_ingest::IngestFrame;

use crate::log;

const RETRY: Duration = Duration::from_millis(200);
const WARN_AFTER: Duration = Duration::from_secs(5);
const DROP_QUIET: Duration = Duration::from_secs(60);

/// Delivery state of one Receiver, read by the periodic summary.
#[derive(Default)]
pub struct Delivery {
    pub connected: AtomicBool,
    pub written: AtomicU64,
    pub dropped: AtomicU64,
}

/// Whether a drop at `now` starts a new outage. A slow reader drops on and off for as long as it
/// is slow, so only a long stretch without drops ends an outage.
fn starts_outage(last_drop: &mut Option<Instant>, now: Instant) -> bool {
    last_drop
        .replace(now)
        .is_none_or(|last| now.duration_since(last) >= DROP_QUIET)
}

/// Drain a Receiver's engine channel into the bounded writer channel.
///
/// Drops what does not fit, so the engine keeps reading UDP while `seedcrust` is away. Once
/// `shutdown` is set there is no more UDP to read, so the final records wait for room instead.
pub async fn pump(
    receiver: String,
    mut engine_rx: mpsc::Receiver<IngestFrame>,
    tx: mpsc::Sender<IngestFrame>,
    delivery: Arc<Delivery>,
    shutdown: watch::Receiver<bool>,
) {
    let mut last_drop = None;
    while let Some(frame) = engine_rx.recv().await {
        match tx.try_send(frame) {
            // The writer is gone once the drain times out. Keep taking records, so the engine can
            // finish and count all of them as lost.
            Ok(()) | Err(TrySendError::Closed(_)) => {}
            Err(TrySendError::Full(frame)) if *shutdown.borrow() => {
                let _ = tx.send(frame).await;
            }
            Err(TrySendError::Full(_)) => {
                delivery.dropped.fetch_add(1, Ordering::Relaxed);
                if starts_outage(&mut last_drop, Instant::now()) {
                    log(
                        "WARN",
                        &format!(
                            "receiver '{receiver}': buffer_records full; dropping new records"
                        ),
                    );
                }
            }
        }
    }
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
    let mut fifo = None;
    loop {
        if fifo.is_none() {
            fifo = connect(&receiver, &path, || rx.is_closed() && rx.is_empty()).await;
            if fifo.is_none() {
                return;
            }
            delivery.connected.store(true, Ordering::Relaxed);
        }
        let Some(sender) = fifo.as_ref() else {
            return;
        };
        // Waiting on the write end also reports the reader closing, so an idle FIFO notices.
        let frame = tokio::select! {
            frame = rx.recv() => frame,
            ready = sender.ready(Interest::ERROR) => {
                let reason = match ready {
                    Ok(ready) if !ready.is_error() => continue,
                    Ok(_) => "reader closed".to_string(),
                    Err(e) => e.to_string(),
                };
                delivery.connected.store(false, Ordering::Relaxed);
                fifo = None;
                log(
                    "WARN",
                    &format!(
                        "receiver '{receiver}': seedcrust stopped reading ({reason}); buffering"
                    ),
                );
                continue;
            }
        };
        let Some(frame) = frame else {
            return;
        };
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

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use seedcrust_seismic::mseed::{NsTime, SourceId};
    use tokio::io::AsyncReadExt;
    use win2sl_ingest::PackedRecord;

    fn mkfifo(path: &Path) {
        assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
    }

    fn packed(value: u32) -> IngestFrame {
        let mut bytes = vec![0u8; 8];
        bytes[..4].copy_from_slice(&value.to_le_bytes());
        IngestFrame::Packed(PackedRecord {
            source_id: SourceId::from_nslc("IA", "AAA", "", "BHZ").unwrap(),
            station_id: "IA.AAA..BHZ".to_string(),
            start_time: NsTime(i64::from(value)),
            sample_rate_hz: 100.0,
            sample_count: 1,
            mseed_version: 2,
            bytes,
        })
    }

    async fn wait_until(mut cond: impl FnMut() -> bool) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !cond() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("condition timed out");
    }

    #[tokio::test]
    async fn tiny_buffer_drops_newest_and_delivers_oldest_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("wincrust.fifo");
        mkfifo(&fifo);

        let (engine_tx, engine_rx) = mpsc::channel::<IngestFrame>(4096);
        let (writer_tx, writer_rx) = mpsc::channel::<IngestFrame>(2);
        let delivery = Arc::new(Delivery::default());
        let pump_task = tokio::spawn(pump(
            "a".to_string(),
            engine_rx,
            writer_tx,
            Arc::clone(&delivery),
            watch::channel(false).1,
        ));
        let writer_task = tokio::spawn(forward(
            "a".to_string(),
            Arc::from(fifo.as_path()),
            writer_rx,
            Arc::clone(&delivery),
        ));

        // More records than the engine channel holds, with no reader yet.
        const TOTAL: u32 = 4100;
        tokio::time::timeout(Duration::from_secs(2), async {
            for i in 0..TOTAL {
                engine_tx.send(packed(i)).await.unwrap();
            }
        })
        .await
        .expect("engine channel blocked while the FIFO had no reader");
        wait_until(|| delivery.dropped.load(Ordering::Relaxed) == u64::from(TOTAL - 2)).await;

        let mut reader = OpenOptions::new().open_receiver(&fifo).unwrap();
        let mut buf = [0u8; 16];
        tokio::time::timeout(Duration::from_secs(2), reader.read_exact(&mut buf))
            .await
            .expect("timed out reading delivered records")
            .unwrap();
        let first = u32::from_le_bytes(buf[..4].try_into().unwrap());
        let second = u32::from_le_bytes(buf[8..12].try_into().unwrap());
        assert_eq!((first, second), (0, 1));
        wait_until(|| delivery.written.load(Ordering::Relaxed) == 2).await;
        let buffered = u64::from(TOTAL)
            .saturating_sub(delivery.written.load(Ordering::Relaxed))
            .saturating_sub(delivery.dropped.load(Ordering::Relaxed));
        assert_eq!(buffered, 0);

        drop(engine_tx);
        tokio::time::timeout(Duration::from_secs(2), async {
            pump_task.await.unwrap();
            writer_task.await.unwrap();
        })
        .await
        .expect("pipeline did not finish after the channel closed");
        drop(reader);
    }

    #[test]
    fn drops_on_and_off_are_one_outage_until_a_quiet_stretch() {
        let start = Instant::now();
        let mut last_drop = None;
        assert!(starts_outage(&mut last_drop, start));
        for secs in [0, 10, 69, 128] {
            let now = start + Duration::from_secs(secs);
            assert!(!starts_outage(&mut last_drop, now), "at {secs} s");
        }
        assert!(starts_outage(
            &mut last_drop,
            start + Duration::from_secs(128) + DROP_QUIET
        ));
    }

    #[tokio::test]
    async fn idle_reader_close_marks_disconnected_and_shutdown_ends() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("wincrust.fifo");
        mkfifo(&fifo);

        let reader = OpenOptions::new().open_receiver(&fifo).unwrap();
        let (tx, rx) = mpsc::channel::<IngestFrame>(4);
        let delivery = Arc::new(Delivery::default());
        let writer = tokio::spawn(forward(
            "a".to_string(),
            Arc::from(fifo.as_path()),
            rx,
            Arc::clone(&delivery),
        ));
        wait_until(|| delivery.connected.load(Ordering::Relaxed)).await;

        // No record is in flight; closing the reader must still be noticed.
        drop(reader);
        wait_until(|| !delivery.connected.load(Ordering::Relaxed)).await;

        // Waiting for a reconnect with nothing buffered ends once the channel closes.
        drop(tx);
        tokio::time::timeout(Duration::from_secs(2), writer)
            .await
            .expect("writer did not end after the channel closed")
            .unwrap();
    }
}
