//! Black-box harness: real `crustcomp` and `seedcrust` binaries in a throwaway `$CRUSTCOMP_ROOT`.
//! Override their locations with `CRUSTCOMP_BIN` and `SEEDCRUST_BIN`.
#![allow(dead_code)] // each test binary uses a different subset

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use seedcrust_seismic::mseed::{DecodedSamples, parse_record};
use win2sl_codec::udp::encode_unmerged_udp;
use win2sl_codec::win::{ChannelBlock, SecondBlock, WinFormat, choose_sample_size};
use win2sl_codec::{TzOffset, WinCalendarTime, encode_win1_second_block};

pub const RATE: usize = 100;

pub fn sibling_bin(env: &str, default: &str) -> PathBuf {
    let path = std::env::var_os(env).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join(default),
        PathBuf::from,
    );
    assert!(path.is_file(), "{} not built; set {env}", path.display());
    path
}

pub struct Crust {
    pub bin: PathBuf,
    pub dir: tempfile::TempDir,
    pub supervisor: Option<Child>,
}

impl Crust {
    pub fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    pub fn try_run(&self, args: &[&str]) -> Result<String, String> {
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
    pub fn run(&self, args: &[&str]) -> String {
        self.try_run(args)
            .unwrap_or_else(|e| panic!("crustcomp {args:?}: {e}"))
    }

    pub fn start(&mut self) {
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

    pub fn pack(&self, plugin_dir: &Path, bin: &Path, name: &str) -> String {
        let out = self.dir.path().join(format!("{name}.tar.zst"));
        let out = out.to_str().unwrap().to_string();
        let (dir, bin) = (plugin_dir.to_str().unwrap(), bin.to_str().unwrap());
        // The sibling seedcrust Plugin directory has no LICENSE of its own.
        let license = concat!(env!("CARGO_MANIFEST_DIR"), "/LICENSE");
        self.run(&[
            "plugin",
            "pack",
            dir,
            "--bin",
            bin,
            "--out",
            &out,
            "--license",
            license,
        ]);
        out
    }

    pub fn write(&self, rel: &str, body: &str) {
        let path = self.root().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.root().join("var/log/wincrust.log")).unwrap_or_default()
    }

    #[track_caller]
    pub fn wait_log(&self, needle: &str) {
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
pub fn samples(network: i32, second: i64) -> Vec<i32> {
    (0..RATE as i32)
        .map(|i| network * 1_000_000 + (second % 1000) as i32 * 100 + i)
        .collect()
}

pub fn send_second(sock: &UdpSocket, port: u16, pkt_no: u8, network: i32, second: i64) {
    send_second_at(
        sock,
        SocketAddr::from(([127, 0, 0, 1], port)),
        pkt_no,
        network,
        second,
        TzOffset::UTC,
    );
}

/// One WIN second as `[BCD time][channel block]`, stamped in `tz`.
pub fn second_block(network: i32, second: i64, tz: TzOffset) -> Vec<u8> {
    let samples = samples(network, second);
    let block = SecondBlock {
        format: WinFormat::Win1,
        time: WinCalendarTime::from_unix_nanos(second * 1_000_000_000, tz).unwrap(),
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
    encode_win1_second_block(&block).unwrap()
}

/// Send one WIN second to an explicit address, stamped in `tz` like a sender in that zone.
/// The samples still come from the UTC `second`, so `expected` stays the UTC truth.
pub fn send_second_at(
    sock: &UdpSocket,
    addr: SocketAddr,
    pkt_no: u8,
    network: i32,
    second: i64,
    tz: TzOffset,
) {
    let packet = encode_unmerged_udp(pkt_no, pkt_no, &second_block(network, second, tz));
    sock.send_to(&packet, addr).unwrap();
}

/// Fetch everything buffered for one stream over SeedLink v3 as sample time (ns) -> value.
pub fn fetch(port: u16, net: &str, sta: &str) -> BTreeMap<i64, i32> {
    fetch_at(port, net, sta, "00")
}

/// Like `fetch`, for a stream whose location is not `00` (a map entry without a network has none).
pub fn fetch_at(port: u16, net: &str, sta: &str, loc: &str) -> BTreeMap<i64, i32> {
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
            format!("{net}.{sta}.{loc}.BHZ")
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

pub fn expected(network: i32, seconds: std::ops::Range<i64>) -> BTreeMap<i64, i32> {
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
pub fn wait_stream(port: u16, net: &str, sta: &str, want: &BTreeMap<i64, i32>) {
    wait_stream_at(port, net, sta, "00", want);
}

/// Like `wait_stream`, for a stream whose location is not `00`.
#[track_caller]
pub fn wait_stream_at(port: u16, net: &str, sta: &str, loc: &str, want: &BTreeMap<i64, i32>) {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let got = fetch_at(port, net, sta, loc);
        if got == *want {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{net}.{sta}.{loc}: got {} samples, want {}",
            got.len(),
            want.len()
        );
        sleep(Duration::from_millis(500));
    }
}

/// A fresh root with `seedcrust` and this wincrust installed, not yet configured.
pub fn installed() -> Crust {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crust = Crust {
        bin: sibling_bin("CRUSTCOMP_BIN", "../crustcomp/target/debug/crustcomp"),
        dir: tempfile::tempdir().unwrap(),
        supervisor: None,
    };
    crust.run(&["init"]);
    let seedcrust = crust.pack(
        &here.join("../seedcrust/plugins/seedcrust"),
        &sibling_bin("SEEDCRUST_BIN", "../seedcrust/target/debug/seedcrust"),
        "seedcrust",
    );
    let wincrust = crust.pack(here, Path::new(env!("CARGO_BIN_EXE_wincrust")), "wincrust");
    crust.run(&["plugin", "install", &seedcrust]);
    crust.run(&["plugin", "install", &wincrust]);
    crust
}

pub fn free_udp() -> u16 {
    let [port] = free_udp_ports();
    port
}

/// Distinct free ports: all are held until the last one is chosen.
pub fn free_udp_ports<const N: usize>() -> [u16; N] {
    let held: [UdpSocket; N] = std::array::from_fn(|_| UdpSocket::bind("127.0.0.1:0").unwrap());
    held.map(|sock| sock.local_addr().unwrap().port())
}

pub fn free_tcp() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
