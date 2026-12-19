//! The main data path, from installation to a `seedcrust` outage and a clean stop.

mod common;

use std::net::{TcpListener, UdpSocket};
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use crustcomp_sdk::marketplace::{MarketplaceCatalog, sha256_hex};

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

    // Install from the Marketplace catalog, with the packed archive placed beside it.
    let marketplace = crust.dir.path().join("marketplace");
    std::fs::create_dir_all(&marketplace).unwrap();
    let archive_name = "wincrust.tar.zst";
    std::fs::copy(&wincrust, marketplace.join(archive_name)).unwrap();
    let catalog_path = here.join("marketplace.toml");
    let mut catalog = MarketplaceCatalog::from_toml_str(
        &catalog_path,
        &std::fs::read_to_string(&catalog_path).unwrap(),
    )
    .unwrap();
    catalog.plugins[0].archive = archive_name.to_string();
    catalog.plugins[0].sha256 = sha256_hex(&std::fs::read(&wincrust).unwrap());
    std::fs::write(
        marketplace.join("marketplace.toml"),
        catalog.to_toml_string().unwrap(),
    )
    .unwrap();
    let source = marketplace.to_str().unwrap();
    crust.run(&["marketplace", "add", "wincrust", source]);
    assert!(
        crust
            .run(&["plugin", "search", "wincrust"])
            .contains("wincrust@wincrust")
    );

    // Install gate.
    let err = crust
        .try_run(&["plugin", "install", "wincrust@wincrust"])
        .unwrap_err();
    assert!(err.contains("seedcrust"), "{err}");
    crust.run(&["plugin", "install", &seedcrust]);
    crust.run(&["plugin", "install", "wincrust@wincrust"]);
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
