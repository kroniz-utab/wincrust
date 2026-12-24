//! Disruptions and data loss: no reader, exact summary numbers, a full buffer, shutdown loss,
//! a failed task and a second outage.

mod common;

use std::io::Read;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use common::*;
use seedcrust_seismic::mseed::{DecodedSamples, parse_record};

const MAPPED: u16 = 0x0A01;
const UNMAPPED: u16 = 0x0B99;
/// Consecutive Channel IDs from `MAPPED` in the map of a directly started wincrust.
const CHANNELS: u16 = 128;

/// A WIN1 second block carrying `channels` at `second`.
fn second_block(second: i64, channels: &[(u16, i32)]) -> Vec<u8> {
    let time = win2sl_codec::WinCalendarTime::from_unix_nanos(
        second * 1_000_000_000,
        win2sl_codec::TzOffset::UTC,
    )
    .unwrap();
    let block = win2sl_codec::win::SecondBlock {
        format: win2sl_codec::win::WinFormat::Win1,
        time,
        raw_byte7: 0,
        raw_bytes8_11: [0; 4],
        channels: channels
            .iter()
            .map(|&(id, base)| {
                let samples: Vec<i32> = (0..RATE as i32).map(|i| base + i).collect();
                win2sl_codec::win::ChannelBlock {
                    channel_id: id,
                    sample_size: win2sl_codec::win::choose_sample_size(&samples),
                    sample_rate: RATE as u32,
                    org_id: None,
                    net_id: None,
                    samples,
                    minute_packed: false,
                }
            })
            .collect(),
    };
    win2sl_codec::encode_win1_second_block(&block).unwrap()
}

fn win_packet(pkt_no: u8, second: i64, channels: &[(u16, i32)]) -> Vec<u8> {
    win2sl_codec::udp::encode_unmerged_udp(pkt_no, pkt_no, &second_block(second, channels))
}

/// Run the wincrust binary directly against a temporary root, without the Supervisor.
struct Direct {
    dir: tempfile::TempDir,
    child: Child,
}

impl Direct {
    /// Run wincrust with one Receiver 'a' on `port`; `top` holds extra top-level settings.
    fn start(port: u16, fifo: &Path, top: &str) -> Self {
        Self::start_with(port, fifo, top, "")
    }

    /// Like `start`; `receiver` holds extra settings of Receiver 'a'.
    fn start_with(port: u16, fifo: &Path, top: &str, receiver: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("etc/plugins")).unwrap();
        std::fs::create_dir_all(root.join("var/run")).unwrap();
        std::fs::create_dir_all(root.join("var/log")).unwrap();
        std::fs::create_dir_all(root.join("etc/wincrust")).unwrap();
        std::fs::write(
            root.join("etc/wincrust/a.map"),
            (0..CHANNELS)
                .map(|i| format!("{:04X} IA.S{i:03}.00 BHZ\n", MAPPED + i))
                .collect::<String>(),
        )
        .unwrap();
        std::fs::write(
            root.join("etc/plugins/wincrust.toml"),
            format!(
                "fifo_path = '{}'\n{top}\n[[receivers]]\nname = 'a'\nport = {port}\nmaps = ['etc/wincrust/a.map']\n{receiver}\n",
                fifo.display()
            ),
        )
        .unwrap();
        // Like the Supervisor, keep stdout and stderr in the Plugin's log file.
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("var/log/wincrust.log"))
            .unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_wincrust"))
            .env("CRUSTCOMP_ROOT", &root)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap();
        Self { dir, child }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root().join("var/log/wincrust.log")).unwrap_or_default()
    }

    /// Wait until the log contains `needle`; on timeout show what was logged.
    #[track_caller]
    fn wait_log(&self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !self.log().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "no '{needle}' in:\n{}",
                self.log()
            );
            sleep(Duration::from_millis(100));
        }
    }

    /// Stop with SIGTERM, as the Supervisor does, and return everything logged.
    fn stop(mut self) -> String {
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.log()
    }
}

impl Drop for Direct {
    /// A failed test panics before `stop`, so never leave the process behind.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mkfifo(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

/// Read the FIFO until wincrust closes it, as seedcrust's driver would. The bytes come through a
/// channel, so a writer that never opens the FIFO fails the test instead of hanging it.
fn spawn_reader(path: &Path) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    let path = path.to_owned();
    std::thread::spawn(move || {
        let _ = tx.send(std::fs::read(path).unwrap());
    });
    rx
}

#[track_caller]
fn delivered(reader: &Receiver<Vec<u8>>) -> Vec<u8> {
    reader
        .recv_timeout(Duration::from_secs(20))
        .expect("the FIFO was never opened and closed by wincrust")
}

#[test]
fn no_reader_of_the_ingest_fifo_is_warned_with_path_and_hint() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "");
    direct.wait_log(&format!("{} has no reader", fifo.display()));
    let log = direct.stop();
    let warn = log
        .lines()
        .find(|l| l.contains("has no reader"))
        .unwrap_or_else(|| panic!("no warning in:\n{log}"));
    assert!(warn.contains("Check that seedcrust is running"), "{warn}");
    assert!(warn.contains("[[drivers.mseedfifo]]"), "{warn}");
}

/// The `totals: ...` fields of the last summary logged for receiver `name`.
fn totals(log: &str, name: &str) -> String {
    let prefix = format!("receiver '{name}' totals:");
    let line = log
        .lines()
        .rfind(|l| l.contains(&prefix))
        .unwrap_or_else(|| panic!("no summary for '{name}' in:\n{log}"));
    line.split_once(&prefix)
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

#[track_caller]
fn assert_field(totals: &str, field: &str, want: &str) {
    let got = totals
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix(&format!("{field}=")))
        .unwrap_or_else(|| panic!("no {field} in '{totals}'"));
    assert_eq!(got, want, "{field} in '{totals}'");
}

#[test]
fn summary_counts_a_known_mix_exactly_and_is_logged_at_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "");

    // A reader so records are delivered, sent, and not buffered or dropped.
    let reader = spawn_reader(&fifo);
    direct.wait_log(&format!("listening on udp://0.0.0.0:{port}"));

    let now = now_secs();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut pkt = 0u8;
    let mut win = |second: i64, channels: &[(u16, i32)]| {
        let datagram = win_packet(pkt, second, channels);
        sock.send_to(&datagram, ("127.0.0.1", port)).unwrap();
        pkt = pkt.wrapping_add(1);
    };
    for i in 0..3 {
        win(now - 10 + i, &[(MAPPED, 1000 * i as i32)]);
    }
    // Newer data drains the three seconds above, setting the watermark.
    win(now - 2, &[(MAPPED, 4000)]);
    // Behind the watermark, so too late to use.
    win(now - 600, &[(MAPPED, 9)]);
    // The same second again: a duplicate.
    win(now - 8, &[(MAPPED, 77)]);
    // A Channel ID that is not in the map.
    win(now - 7, &[(UNMAPPED, 500)]);
    // A malformed datagram: too short to be WIN.
    sock.send_to(&[0x01, 0x02], ("127.0.0.1", port)).unwrap();

    sleep(Duration::from_millis(300));
    let log = direct.stop();
    let delivered = delivered(&reader);
    assert_eq!(delivered.len() % 512, 0);

    let totals = totals(&log, "a");
    assert_field(&totals, "packets", "8");
    // Three contiguous seconds share one record; the gap before the fourth starts another.
    assert_field(&totals, "records_sent", "2");
    assert_eq!(delivered.len(), 2 * 512);
    assert_field(&totals, "buffered", "0");
    assert_field(&totals, "dropped", "0");
    assert_field(&totals, "unmapped", "1");
    assert_field(&totals, "late", "1");
    assert_field(&totals, "duplicate", "1");
    assert_field(&totals, "errors", "1");
    assert_field(&totals, "seedcrust", "connected");
}

#[test]
fn future_stamped_seconds_do_not_block_normal_data() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "");
    let reader = spawn_reader(&fifo);
    direct.wait_log("receiver 'a': feeding seedcrust");

    let now = now_secs();
    let day = 86_400;
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    // The second future stamp pushes the first out of the Jitter Window at once.
    for (pkt, second) in [now + day, now + day + 10, now - 1, now]
        .into_iter()
        .enumerate()
    {
        send_second(&sock, port, pkt as u8, 1, second);
    }
    sleep(Duration::from_millis(300));
    let log = direct.stop();

    let totals = totals(&log, "a");
    assert_field(&totals, "late", "0");
    // Both normal seconds are contiguous, so they share one record.
    assert_field(&totals, "records_sent", "1");
    assert_field(&totals, "future", "2");
    let record = delivered(&reader);
    let record = parse_record(&record).unwrap();
    assert_eq!(
        record.header.start_time.as_nanos(),
        (now - 1) * 1_000_000_000
    );
    let DecodedSamples::I32(values) = record.decode_samples().unwrap() else {
        panic!("unexpected sample type");
    };
    assert_eq!(values, [samples(1, now - 1), samples(1, now)].concat());
}

/// On a steady feed, each WIN second leaves within `max_wait_secs` in its own record, unchanged.
#[test]
fn max_wait_secs_sends_every_second_on_time_in_its_own_record() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start_with(port, &fifo, "", "max_wait_secs = 1");
    let (tx, records) = channel();
    let path = fifo.clone();
    std::thread::spawn(move || {
        let mut fifo = std::fs::File::open(path).unwrap();
        let mut record = [0u8; 512];
        while fifo.read_exact(&mut record).is_ok() {
            let _ = tx.send((record, Instant::now()));
        }
    });
    direct.wait_log("receiver 'a': feeding seedcrust");

    let start = now_secs();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut sent = Vec::new();
    for i in 0..4 {
        sent.push(Instant::now());
        send_second(&sock, port, i as u8, 1, start + i);
        sleep(Duration::from_secs(1));
    }
    for (second, sent) in (start..).zip(sent) {
        let (record, at) = records.recv_timeout(Duration::from_secs(3)).unwrap();
        let waited = at - sent;
        // The limit plus time for a slow test machine; the default waits would take over 5 s.
        assert!(waited < Duration::from_millis(1800), "waited {waited:?}");
        let record = parse_record(&record).unwrap();
        assert_eq!(record.header.start_time.as_nanos(), second * 1_000_000_000);
        let DecodedSamples::I32(values) = record.decode_samples().unwrap() else {
            panic!("unexpected sample type");
        };
        assert_eq!(values, samples(1, second));
    }
    assert_field(&totals(&direct.stop(), "a"), "records_sent", "4");
}

/// A lost packet is asked for at once, so its resend still arrives within `max_wait_secs`.
#[test]
fn max_wait_secs_still_recovers_a_lost_packet() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start_with(port, &fifo, "", "max_wait_secs = 1");
    let reader = spawn_reader(&fifo);
    direct.wait_log("receiver 'a': feeding seedcrust");
    direct.wait_log("data waits up to 1 s");

    let start = now_secs() - 3;
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    send_second(&sock, port, 0, 1, start);
    // Packet 1 is lost.
    send_second(&sock, port, 2, 1, start + 2);
    let mut request = [0u8; 8];
    let len = sock.recv(&mut request).expect("no resend request");
    assert_eq!(request[..len], [1]);
    // The resend carries a new packet number and the original one.
    let block = common::second_block(1, start + 1, win2sl_codec::TzOffset::UTC);
    let resend = win2sl_codec::udp::encode_unmerged_udp(3, 1, &block);
    sock.send_to(&resend, ("127.0.0.1", port)).unwrap();
    sleep(Duration::from_millis(300));
    assert_field(&totals(&direct.stop(), "a"), "late", "0");

    let mut values = Vec::new();
    for record in delivered(&reader).chunks(512) {
        let DecodedSamples::I32(v) = parse_record(record).unwrap().decode_samples().unwrap() else {
            panic!("unexpected sample type");
        };
        values.extend(v);
    }
    let want: Vec<i32> = (start..start + 3).flat_map(|s| samples(1, s)).collect();
    assert_eq!(values, want);
}

#[test]
fn small_buffer_without_reader_still_reads_udp_drops_and_later_delivers() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "buffer_records = 2");
    direct.wait_log(&format!("listening on udp://0.0.0.0:{port}"));

    // No reader yet, so the writer waits and the 2-record buffer fills.
    let now = now_secs();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    const SECONDS: i64 = 60;
    for i in 0..SECONDS {
        sock.send_to(
            &win_packet(i as u8, now - 200 + i, &[(MAPPED, 100 * i as i32)]),
            ("127.0.0.1", port),
        )
        .unwrap();
        sleep(Duration::from_millis(100));
    }
    direct.wait_log("buffer_records full");

    // A reader appears and stays until the writer closes: the records kept are delivered.
    let reader = spawn_reader(&fifo);
    sleep(Duration::from_millis(200));
    let log = direct.stop();
    let delivered = delivered(&reader);

    let totals = totals(&log, "a");
    // Every packet was read from UDP even though most records could not be kept.
    assert_field(&totals, "packets", &SECONDS.to_string());
    let dropped: u64 = totals
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("dropped="))
        .unwrap()
        .parse()
        .unwrap();
    assert!(dropped > 0, "nothing dropped in '{totals}'");
    let sent: u64 = totals
        .split_whitespace()
        .find_map(|kv| kv.strip_prefix("records_sent="))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(sent, delivered.len() as u64 / 512, "{totals}");
    assert!(sent > 0, "nothing delivered in '{totals}'");
    assert_field(&totals, "buffered", "0");
}

#[test]
fn stop_delivers_a_final_flush_larger_than_the_buffer() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "buffer_records = 1");
    let reader = spawn_reader(&fifo);
    direct.wait_log("receiver 'a': feeding seedcrust");

    // One second of every channel is still being assembled when the stop begins.
    let channels: Vec<_> = (0..CHANNELS).map(|i| (MAPPED + i, i32::from(i))).collect();
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .send_to(&win_packet(1, now_secs(), &channels), ("127.0.0.1", port))
        .unwrap();
    sleep(Duration::from_millis(200));
    let log = direct.stop();

    assert_eq!(delivered(&reader).len(), usize::from(CHANNELS) * 512);
    let totals = totals(&log, "a");
    assert_field(&totals, "records_sent", &CHANNELS.to_string());
    assert_field(&totals, "dropped", "0");
    assert_field(&totals, "buffered", "0");
    assert!(!log.contains("lost="), "{log}");
}

#[test]
fn stop_without_reader_counts_a_final_flush_larger_than_the_buffer_as_lost() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("wincrust.fifo");
    mkfifo(&fifo);
    let port = free_udp();
    let direct = Direct::start(port, &fifo, "buffer_records = 1");
    direct.wait_log("listening on udp");
    let channels: Vec<_> = (0..CHANNELS).map(|i| (MAPPED + i, i32::from(i))).collect();
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .send_to(&win_packet(1, now_secs(), &channels), ("127.0.0.1", port))
        .unwrap();
    sleep(Duration::from_millis(200));
    let log = direct.stop();
    assert!(log.contains(&format!("lost={CHANNELS}")), "{log}");
    assert_field(&totals(&log, "a"), "buffered", &CHANNELS.to_string());
}

/// Write a seedcrust.toml whose FIFO driver reads `fifo`, with SeedLink on a free port.
fn write_seedcrust(crust: &Crust, fifo: &Path) {
    crust.write(
        "etc/plugins/seedcrust.toml",
        &format!(
            "[server]\nbind_addr = '127.0.0.1'\nport = {}\n\
             [[drivers.mseedfifo]]\nname = 'wincrust'\nfifo_path = '{}'\n",
            free_tcp(),
            fifo.display()
        ),
    );
}

#[test]
fn stop_with_undeliverable_records_warns_with_the_loss_before_exit() {
    // Uses the stop grace shipped in defaults.toml: it must outlast the 10 s drain.
    let mut crust = installed();
    let port = free_udp();
    let fifo = crust.root().join("var/run/wincrust.fifo");
    write_seedcrust(&crust, &fifo);
    crust.write(
        "etc/wincrust/a.map",
        &format!("{MAPPED:04X} IA.AAA.00 BHZ\n"),
    );
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!(
            "buffer_records = 100000\n\
             [[receivers]]\nname = 'a'\nport = {port}\nmaps = ['etc/wincrust/a.map']\n"
        ),
    );
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();
    crust.wait_log("receiver 'a': feeding seedcrust");
    // seedcrust goes away, so the FIFO has no reader while wincrust keeps buffering.
    crust.run(&["stop", "seedcrust"]);
    crust.wait_log("seedcrust stopped reading");

    let now = now_secs();
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    for i in 0..30 {
        sock.send_to(
            &win_packet(i as u8, now - 100 + i, &[(MAPPED, 100 * i as i32)]),
            ("127.0.0.1", port),
        )
        .unwrap();
        sleep(Duration::from_millis(20));
    }

    crust.run(&["stop", "wincrust"]);
    let log = crust.log();
    assert!(
        !log.contains("SIGKILL"),
        "the Supervisor had to SIGKILL wincrust:\n{log}"
    );
    let loss = log
        .lines()
        .find(|l| l.contains("did not take all buffered records before shutdown"))
        .unwrap_or_else(|| panic!("no loss warning in:\n{log}"));
    let lost: u64 = loss
        .split_whitespace()
        .find_map(|w| w.strip_prefix("lost="))
        .unwrap_or_else(|| panic!("no lost count in '{loss}'"))
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(lost > 0, "{loss}");
    // The last summary agrees: what was buffered is exactly what was lost.
    let totals = totals(&log, "a");
    assert_field(&totals, "buffered", &lost.to_string());
}

#[test]
fn supervisor_restarts_wincrust_after_it_crashes() {
    let mut crust = installed();
    let port = free_udp();
    let fifo = crust.root().join("var/run/wincrust.fifo");
    write_seedcrust(&crust, &fifo);
    crust.write(
        "etc/wincrust/a.map",
        &format!("{MAPPED:04X} IA.AAA.00 BHZ\n"),
    );
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!("[[receivers]]\nname = 'a'\nport = {port}\nmaps = ['etc/wincrust/a.map']\n"),
    );
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();
    crust.wait_log(&format!("listening on udp://0.0.0.0:{port}"));

    // Kill wincrust outright: the Supervisor must notice and start it again.
    let pid = crust
        .log()
        .lines()
        .find(|l| l.contains("listening on udp"))
        .and_then(|l| l.split("\"pid\":").nth(1))
        .and_then(|p| p.split(|c: char| !c.is_ascii_digit()).next())
        .unwrap()
        .to_string();
    assert!(
        Command::new("kill")
            .args(["-KILL", &pid])
            .status()
            .unwrap()
            .success(),
        "could not kill pid {pid}"
    );
    crust.wait_log("exited with status");
    crust.wait_log("restarting in");
    // A new process, with a new pid, is listening again on the same port.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let listening: Vec<String> = crust
            .log()
            .lines()
            .filter(|l| l.contains(&format!("listening on udp://0.0.0.0:{port}")))
            .filter_map(|l| {
                l.split("\"pid\":").nth(1).map(|p| {
                    p.split(|c: char| !c.is_ascii_digit())
                        .next()
                        .unwrap()
                        .to_string()
                })
            })
            .collect();
        if listening.iter().any(|p| *p != pid) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "wincrust was not restarted:\n{}",
            crust.log()
        );
        sleep(Duration::from_millis(100));
    }
}
