//! Black-box test: real `crustcomp` and `seedcrust` binaries in a throwaway `$CRUSTCOMP_ROOT`.
//! Override their locations with `CRUSTCOMP_BIN` and `SEEDCRUST_BIN`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crust_mseed::{DecodedSamples, parse_record};
use win2sl_codec::udp::encode_unmerged_udp;
use win2sl_codec::win::{ChannelBlock, SecondBlock, WinFormat, choose_sample_size};
use win2sl_codec::{TzOffset, WinCalendarTime, encode_win1_second_block};

const RATE: usize = 100;

fn sibling_bin(env: &str, default: &str) -> PathBuf {
    let path = std::env::var_os(env).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join(default),
        PathBuf::from,
    );
    assert!(path.is_file(), "{} not built; set {env}", path.display());
    path
}

struct Crust {
    bin: PathBuf,
    dir: tempfile::TempDir,
    supervisor: Option<Child>,
}

impl Crust {
    fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    fn try_run(&self, args: &[&str]) -> Result<String, String> {
        let out = Command::new(&self.bin)
            .args(args)
            .env("CRUSTCOMP_ROOT", self.root())
            .env("CRUSTCOMP_SHM_DIR", self.dir.path().join("shm"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        if out.status.success() {
            Ok(text)
        } else {
            Err(text)
        }
    }

    #[track_caller]
    fn run(&self, args: &[&str]) -> String {
        self.try_run(args)
            .unwrap_or_else(|e| panic!("crustcomp {args:?}: {e}"))
    }

    fn start(&mut self) {
        let child = Command::new(&self.bin)
            .args(["start", "--foreground"])
            .env("CRUSTCOMP_ROOT", self.root())
            .env("CRUSTCOMP_SHM_DIR", self.dir.path().join("shm"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.supervisor = Some(child);
        // `stop` in Drop only reaches a daemon whose socket exists, so wait for startup.
        let sock = self.root().join("var/run/crustcompd.sock");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !sock.exists() {
            assert!(
                Instant::now() < deadline,
                "crustcompd did not bind {}",
                sock.display()
            );
            sleep(Duration::from_millis(50));
        }
    }

    fn pack(&self, plugin_dir: &Path, bin: &Path, name: &str) -> String {
        let out = self.dir.path().join(format!("{name}.tar.zst"));
        let out = out.to_str().unwrap().to_string();
        let (dir, bin) = (plugin_dir.to_str().unwrap(), bin.to_str().unwrap());
        self.run(&["plugin", "pack", dir, "--bin", bin, "--out", &out]);
        out
    }

    fn write(&self, rel: &str, body: &str) {
        let path = self.root().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.root().join("var/log/wincrust.log")).unwrap_or_default()
    }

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
}

impl Drop for Crust {
    fn drop(&mut self) {
        let Some(mut child) = self.supervisor.take() else {
            return;
        };
        let _ = self.try_run(&["stop"]);
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// A ramp that differs per network and second, so lost, swapped or repeated data is visible.
fn samples(network: i32, second: i64) -> Vec<i32> {
    (0..RATE as i32)
        .map(|i| network * 1_000_000 + (second % 1000) as i32 * 100 + i)
        .collect()
}

fn send_second(sock: &UdpSocket, port: u16, pkt_no: u8, network: i32, second: i64) {
    let samples = samples(network, second);
    let block = SecondBlock {
        format: WinFormat::Win1,
        time: WinCalendarTime::from_unix_nanos(second * 1_000_000_000, TzOffset::UTC).unwrap(),
        raw_byte7: 0,
        raw_bytes8_11: [0; 4],
        channels: vec![ChannelBlock {
            channel_id: 0x0A01,
            sample_size: choose_sample_size(&samples),
            sample_rate: RATE as u32,
            org_id: None,
            net_id: None,
            samples,
            minute_packed: false,
        }],
    };
    let packet = encode_unmerged_udp(pkt_no, pkt_no, &encode_win1_second_block(&block).unwrap());
    sock.send_to(&packet, ("127.0.0.1", port)).unwrap();
}

/// Fetch everything buffered for one stream over SeedLink v3 as sample time (ns) -> value.
fn fetch(port: u16, net: &str, sta: &str) -> BTreeMap<i64, i32> {
    let Ok(mut tcp) = TcpStream::connect(("127.0.0.1", port)) else {
        return BTreeMap::new();
    };
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(tcp, "STATION {sta} {net}\r\nFETCH 000000\r\nEND\r\n").unwrap();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    while !raw.ends_with(b"END") {
        match tcp.read(&mut chunk) {
            Ok(n) if n > 0 => raw.extend_from_slice(&chunk[..n]),
            _ => break,
        }
    }
    let mut out = BTreeMap::new();
    let mut rest = raw.strip_prefix(b"OK\r\nOK\r\n").unwrap_or(&raw);
    while rest.len() >= 520 && rest.starts_with(b"SL") {
        let rec = parse_record(&rest[8..520]).unwrap();
        assert_eq!(
            rec.header.source_id.to_seed_string(),
            format!("{net}.{sta}.00.BHZ")
        );
        let DecodedSamples::I32(values) = rec.decode_samples().unwrap() else {
            panic!("unexpected sample type");
        };
        for (i, v) in values.into_iter().enumerate() {
            let t = rec.header.start_time.as_nanos() + i as i64 * 1_000_000_000 / RATE as i64;
            assert!(out.insert(t, v).is_none(), "sample at {t} delivered twice");
        }
        rest = &rest[520..];
    }
    out
}

fn expected(network: i32, seconds: std::ops::Range<i64>) -> BTreeMap<i64, i32> {
    seconds
        .flat_map(|s| {
            samples(network, s)
                .into_iter()
                .enumerate()
                .map(move |(i, v)| {
                    (
                        s * 1_000_000_000 + i as i64 * 1_000_000_000 / RATE as i64,
                        v,
                    )
                })
        })
        .collect()
}

#[track_caller]
fn wait_stream(port: u16, net: &str, sta: &str, want: &BTreeMap<i64, i32>) {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let got = fetch(port, net, sta);
        if got == *want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{net}.{sta}: got {} samples, want {}",
            got.len(),
            want.len()
        );
        sleep(Duration::from_millis(500));
    }
}

#[test]
fn install_gate_two_receivers_and_seedcrust_outage() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let seedcrust_bin = sibling_bin("SEEDCRUST_BIN", "../seedcrust/target/debug/seedcrust");
    let mut crust = Crust {
        bin: sibling_bin("CRUSTCOMP_BIN", "../crustcomp/target/debug/crustcomp"),
        dir: tempfile::tempdir().unwrap(),
        supervisor: None,
    };
    crust.run(&["init"]);
    let wincrust = crust.pack(here, Path::new(env!("CARGO_BIN_EXE_wincrust")), "wincrust");
    let seedcrust = crust.pack(
        &here.join("../seedcrust/plugins/seedcrust"),
        &seedcrust_bin,
        "seedcrust",
    );

    // Install gate.
    let err = crust
        .try_run(&["plugin", "install", &wincrust])
        .unwrap_err();
    assert!(err.contains("seedcrust"), "{err}");
    crust.run(&["plugin", "install", &seedcrust]);
    crust.run(&["plugin", "install", &wincrust]);
    crust
        .try_run(&["plugin", "remove", "seedcrust"])
        .unwrap_err();

    // Two Receivers reuse Channel ID 0A01.
    let sl_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (port_a, port_b) = {
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = UdpSocket::bind("127.0.0.1:0").unwrap();
        (
            a.local_addr().unwrap().port(),
            b.local_addr().unwrap().port(),
        )
    };
    let fifo = crust.root().join("var/run/wincrust.fifo");
    crust.write(
        "etc/plugins/seedcrust.toml",
        &format!(
            "[server]\nbind_addr = '127.0.0.1'\nport = {sl_port}\n\
             [[drivers.mseedfifo]]\nname = 'wincrust'\nfifo_path = '{}'\n",
            fifo.display()
        ),
    );
    crust.write("etc/wincrust/a.map", "0A01 IA.AAA.00 BHZ\n");
    crust.write("etc/wincrust/b.map", "0A01 GE.BBB.00.BHZ\n");
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!(
            "[[receivers]]\nname = 'a'\nport = {port_a}\nmaps = ['etc/wincrust/a.map']\n\
             [[receivers]]\nname = 'b'\nport = {port_b}\nmaps = ['etc/wincrust/b.map']\n"
        ),
    );
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();
    crust.wait_log("receiver 'a': feeding seedcrust");
    crust.wait_log("receiver 'b': feeding seedcrust");

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let start = now - 60;
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let send = |seconds: std::ops::Range<i64>| {
        for s in seconds {
            let pkt_no = (s - start) as u8;
            send_second(&sock, port_a, pkt_no, 1, s);
            send_second(&sock, port_b, pkt_no, 2, s);
            sleep(Duration::from_millis(20));
        }
    };
    send(start..start + 20);
    wait_stream(sl_port, "IA", "AAA", &expected(1, start..start + 20));
    wait_stream(sl_port, "GE", "BBB", &expected(2, start..start + 20));

    // Data received while seedcrust is down arrives after it returns.
    crust.run(&["stop", "seedcrust"]);
    send(start + 20..start + 40);
    crust.wait_log("seedcrust stopped reading");
    crust.run(&["start", "seedcrust"]);
    wait_stream(sl_port, "IA", "AAA", &expected(1, start..start + 40));
    wait_stream(sl_port, "GE", "BBB", &expected(2, start..start + 40));

    // Stopping flushes the records still being assembled.
    send(start + 40..start + 42);
    sleep(Duration::from_millis(200));
    let full_a = expected(1, start..start + 42);
    let full_b = expected(2, start..start + 42);
    let tail_a = expected(1, start + 40..start + 42);
    let tail_b = expected(2, start + 40..start + 42);
    let got_a = fetch(sl_port, "IA", "AAA");
    let got_b = fetch(sl_port, "GE", "BBB");
    assert!(
        tail_a.iter().any(|(t, v)| got_a.get(t) != Some(v)),
        "IA.AAA tail already delivered before stop; cannot prove shutdown flush (machine too slow?)"
    );
    assert!(
        tail_b.iter().any(|(t, v)| got_b.get(t) != Some(v)),
        "GE.BBB tail already delivered before stop; cannot prove shutdown flush (machine too slow?)"
    );
    crust.run(&["stop", "wincrust"]);
    wait_stream(sl_port, "IA", "AAA", &full_a);
    wait_stream(sl_port, "GE", "BBB", &full_b);

    // A broken map keeps wincrust from starting and names the problem.
    crust.write("etc/wincrust/b.map", "0A01 IA.AAA.00 BHZ\n");
    let _ = crust.try_run(&["start", "wincrust"]);
    crust.wait_log("stream IA.AAA.00.BHZ is already mapped by receiver 'a'");
}
