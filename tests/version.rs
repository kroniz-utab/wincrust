//! `wincrust --version` answers and exits instead of starting the daemon.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn version_flags_print_and_exit() {
    let root = tempfile::tempdir().unwrap();
    for flag in ["--version", "-V"] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_wincrust"))
            .arg(flag)
            .env("CRUSTCOMP_ROOT", root.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                child.kill().unwrap();
                panic!("wincrust {flag} did not exit");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            concat!("wincrust ", env!("CARGO_PKG_VERSION"), "\n")
        );
    }
}
