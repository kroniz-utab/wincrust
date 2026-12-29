//! The main data path, from installation to a `seedcrust` outage and a clean stop.

mod common;

use std::net::{TcpListener, UdpSocket};
use std::path::Path;
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use crustcomp_sdk::marketplace::sha256_hex;

/// `--target` and `--rust-copyright` of this toolchain, which built the binaries under test.
fn host_build_args() -> [String; 4] {
    let rustc = |args: &[&str]| {
        let out = Command::new("rustc").args(args).output().expect("rustc");
        String::from_utf8(out.stdout).expect("utf-8")
    };
    let version = rustc(&["-vV"]);
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("host triple");
    let sysroot = rustc(&["--print", "sysroot"]);
    [
        "--target".into(),
        host.into(),
        "--rust-copyright".into(),
        format!("{}/share/doc/rust/COPYRIGHT-library.html", sysroot.trim()),
    ]
}

/// Run `scripts/package.sh`, writing the catalog and `dist/` only under `out`.
fn package(crust: &Crust, key: &Path, out: &Path) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/package.sh");
    Command::new(script)
        .arg("--sign-key")
        .arg(key)
        .arg("--output")
        .arg(out.join("marketplace.toml"))
        .arg("--dist-dir")
        .arg(out.join("dist"))
        .args(host_build_args())
        .arg(env!("CARGO_BIN_EXE_wincrust"))
        .env("CRUSTCOMP_BIN", &crust.bin)
        .env_remove("WINCRUST_ARCHIVE_BASE_URL")
        .output()
        .unwrap()
}

/// A throwaway private key in `dir`.
fn genkey(dir: &Path, algorithm: &str) -> std::path::PathBuf {
    let key = dir.join(format!("{algorithm}.pem"));
    let status = Command::new("openssl")
        .args(["genpkey", "-algorithm", algorithm, "-out"])
        .arg(&key)
        .status()
        .unwrap();
    assert!(status.success());
    key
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
    let seedcrust = crust.pack(
        &here.join("../seedcrust/plugins/seedcrust"),
        &seedcrust_bin,
        "seedcrust",
    );

    // A key that is missing or not Ed25519 is refused before any catalog is written.
    let refused = crust.dir.path().join("refused");
    for (key, reason) in [
        (crust.dir.path().join("absent.pem"), "cannot read"),
        (genkey(crust.dir.path(), "x25519"), "not an Ed25519"),
    ] {
        let out = package(&crust, &key, &refused);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains(reason), "{err}");
        assert!(!refused.exists());
    }

    // A source file is not the Rust copyright document.
    let [_, host, _, _] = host_build_args();
    let out = Command::new(here.join("scripts/package.sh"))
        .args(["--target", &host, "--rust-copyright"])
        .arg(here.join("src/main.rs"))
        .arg("--dist-dir")
        .arg(refused.join("dist"))
        .arg(env!("CARGO_BIN_EXE_wincrust"))
        .env("CRUSTCOMP_BIN", &crust.bin)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains("not the Rust standard library"),
        "{err}"
    );
    assert!(!refused.exists());

    // Install from the signed Marketplace that `scripts/package.sh` builds.
    let marketplace = crust.dir.path().join("marketplace");
    let key = genkey(crust.dir.path(), "ed25519");
    let out = package(&crust, &key, &marketplace);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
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

    // A swapped archive (with a matching sha256) or an altered signature is refused.
    let catalog_path = marketplace.join("marketplace.toml");
    let archive_path = marketplace.join(concat!(
        "dist/wincrust-",
        env!("CARGO_PKG_VERSION"),
        ".tar.zst"
    ));
    let catalog = std::fs::read_to_string(&catalog_path).unwrap();
    let archive = std::fs::read(&archive_path).unwrap();
    let swapped = [archive.as_slice(), b"x"].concat();
    let signature = catalog.split("signature = \"").nth(1).unwrap();
    let signature = signature.split('"').next().unwrap();
    let flipped = if signature.starts_with('0') { "1" } else { "0" };
    for (bytes, altered) in [
        (
            &swapped,
            catalog.replace(&sha256_hex(&archive), &sha256_hex(&swapped)),
        ),
        (
            &archive,
            catalog.replace(signature, &format!("{flipped}{}", &signature[1..])),
        ),
    ] {
        assert_ne!(altered, catalog);
        std::fs::write(&archive_path, bytes).unwrap();
        std::fs::write(&catalog_path, altered).unwrap();
        crust.run(&["marketplace", "update"]);
        let err = crust
            .try_run(&["plugin", "install", "wincrust@wincrust"])
            .unwrap_err();
        assert!(err.contains("signature"), "{err}");
    }
    std::fs::write(&archive_path, &archive).unwrap();
    std::fs::write(&catalog_path, &catalog).unwrap();
    crust.run(&["marketplace", "update"]);
    crust.run(&["plugin", "install", "wincrust@wincrust"]);
    for file in ["LICENSE", "NOTICE", "THIRD-PARTY-LICENSES.txt"] {
        let path = crust.root().join("plugins/wincrust").join(file);
        let text = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(!text.trim_ascii().is_empty(), "empty {}", path.display());
    }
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
