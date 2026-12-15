//! Start-up and configuration behaviour: what an operator sees before and while WIN data flows.

mod common;

use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use win2sl_codec::TzOffset;

fn installed(here: &Path) -> Crust {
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

fn free_udp() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn free_tcp() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The `crustcomp status` line of one Plugin.
fn status_of(crust: &Crust, plugin: &str) -> String {
    crust
        .run(&["status"])
        .lines()
        .find(|line| line.split_whitespace().next() == Some(plugin))
        .unwrap_or_else(|| panic!("no status line for {plugin}"))
        .to_string()
}

fn field(line: &str, key: &str) -> String {
    line.split_whitespace()
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
        .unwrap_or_default()
        .to_string()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Like `wait_stream`, for a stream whose location is not `00`.
#[track_caller]
fn wait_stream_at(
    port: u16,
    net: &str,
    sta: &str,
    loc: &str,
    want: &std::collections::BTreeMap<i64, i32>,
) {
    let deadline = std::time::Instant::now() + Duration::from_secs(40);
    loop {
        let got = fetch_at(port, net, sta, loc);
        if got == *want {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{net}.{sta}.{loc}: got {got:?}, want {want:?}"
        );
        sleep(Duration::from_millis(500));
    }
}

#[test]
fn idle_without_receivers_and_a_port_held_by_another_process() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut crust = installed(here);
    crust.write(
        "etc/plugins/seedcrust.toml",
        &format!("[server]\nbind_addr = '127.0.0.1'\nport = {}\n", free_tcp()),
    );
    crust.write("etc/plugins/wincrust.toml", "");
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();

    // No Receivers: stay up under the Supervisor instead of crashing into a restart loop.
    crust.wait_log("no [[receivers]] configured; idle");
    let line = status_of(&crust, "wincrust");
    assert_eq!(field(&line, "state"), "running", "{line}");
    assert_eq!(field(&line, "restarts"), "0", "{line}");
    let pid = field(&line, "pid");
    sleep(Duration::from_secs(2));
    let line = status_of(&crust, "wincrust");
    assert_eq!(
        field(&line, "pid"),
        pid,
        "idle wincrust was restarted: {line}"
    );
    assert_eq!(field(&line, "restarts"), "0", "{line}");

    // A UDP port held by another process: no Receiver starts, and the log names it and the port.
    crust.run(&["stop", "wincrust"]);
    let held = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    crust.write("etc/wincrust/a.map", "0A01 IA.AAA.00 BHZ\n");
    crust.write("etc/wincrust/b.map", "0A01 IA.BBB.00 BHZ\n");
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!(
            "[[receivers]]\nname = 'b'\nport = {}\nmaps = ['etc/wincrust/b.map']\n\
             [[receivers]]\nname = 'a'\nport = {port}\nbind = '127.0.0.1'\nmaps = ['etc/wincrust/a.map']\n",
            free_udp()
        ),
    );
    let _ = crust.try_run(&["start", "wincrust"]);
    crust.wait_log(&format!("receiver 'a': udp://127.0.0.1:{port}"));
    crust.wait_log("Address already in use");
    assert!(
        !crust.log().contains("listening on udp"),
        "a Receiver started on a port held by another process:\n{}",
        crust.log()
    );
    drop(held);
}

#[test]
fn configuration_reaches_seedlink_and_reload_applies_nothing() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut crust = installed(here);
    let sl = free_tcp();
    let fifo = crust.root().join("var/run/wincrust.fifo");
    crust.write(
        "etc/plugins/seedcrust.toml",
        &format!(
            "[server]\nbind_addr = '127.0.0.1'\nport = {sl}\n\
             [[drivers.mseedfifo]]\nname = 'wincrust'\nfifo_path = '{}'\n",
            fifo.display()
        ),
    );

    let (weak, strong, jst, bound) = (free_udp(), free_udp(), free_udp(), free_udp());
    crust.write("etc/wincrust/weak.map", "0A01 SMRI BHZ\n");
    crust.write("etc/wincrust/strong.map", "0A01 GE.BKB.00 BHZ\n");
    crust.write("etc/wincrust/jst.map", "0A01 IA.JST.00 BHZ\n");
    crust.write("etc/wincrust/bound.map", "0A01 IA.BND.00 BHZ\n");
    crust.write(
        "etc/plugins/wincrust.toml",
        &format!(
            "default_network = 'IA'\n\
             [[receivers]]\nname = 'weak'\nport = {weak}\nmaps = ['etc/wincrust/weak.map']\n\
             [[receivers]]\nname = 'strong'\nport = {strong}\nmaps = ['etc/wincrust/strong.map']\n\
             [[receivers]]\nname = 'jst'\nport = {jst}\nmaps = ['etc/wincrust/jst.map']\ntz_offset = 'JST'\n\
             [[receivers]]\nname = 'bound'\nport = {bound}\nbind = '127.0.0.1'\nmaps = ['etc/wincrust/bound.map']\n"
        ),
    );
    crust.run(&["enable", "seedcrust", "wincrust"]);
    crust.start();
    for name in ["weak", "strong", "jst", "bound"] {
        crust.wait_log(&format!("receiver '{name}': feeding seedcrust"));
    }

    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let start = now_secs() - 60;
    let one = |s: i64| s..s + 1;

    // Default Network applies to a map entry without one; the helper's `fetch` assumes
    // location 00, so use `fetch_at` with the empty location this entry resolves to.
    send_second(&sock, weak, 1, 1, start);
    wait_stream_at(sl, "IA", "SMRI", "", &expected(1, one(start)));

    // A network written in the map wins over the Default Network.
    send_second(&sock, strong, 1, 2, start);
    wait_stream(sl, "GE", "BKB", &expected(2, one(start)));

    // A sender stamping JST is stored at the correct UTC time, sample by sample.
    send_second_at(
        &sock,
        SocketAddr::from(([127, 0, 0, 1], jst)),
        1,
        3,
        start,
        TzOffset::JST,
    );
    wait_stream(sl, "IA", "JST", &expected(3, one(start)));

    // bind limits the Receiver to 127.0.0.1: a packet to 127.0.0.2 on the same port is lost,
    // while a later packet to the bound address arrives.
    send_second_at(
        &sock,
        SocketAddr::from(([127, 0, 0, 2], bound)),
        1,
        4,
        start,
        TzOffset::UTC,
    );
    send_second(&sock, bound, 2, 5, start + 10);
    wait_stream(sl, "IA", "BND", &expected(5, one(start + 10)));
    let got = fetch(sl, "IA", "BND");
    assert!(
        expected(4, one(start))
            .iter()
            .all(|(t, v)| got.get(t) != Some(v)),
        "a packet addressed to 127.0.0.2 reached a Receiver bound to 127.0.0.1"
    );

    // Reload succeeds, says a restart is required, and applies nothing, map contents included.
    crust.write("etc/wincrust/weak.map", "0A01 IA.NEW.00 BHZ\n");
    let out = crust.run(&["reload", "wincrust"]);
    assert!(out.contains("Reloaded plugin 'wincrust'"), "{out}");
    crust.wait_log("restart wincrust to apply them");
    send_second(&sock, weak, 2, 6, start + 20);
    let mut want = expected(1, one(start));
    want.extend(expected(6, one(start + 20)));
    wait_stream_at(sl, "IA", "SMRI", "", &want);
    assert!(
        fetch(sl, "IA", "NEW").is_empty(),
        "a reload applied the changed map"
    );
}
