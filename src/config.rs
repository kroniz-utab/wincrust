use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use win2sl_codec::{ChannelMappingOptions, ChannelTable, TzOffset};
use win2sl_ingest::IngestConfig;

use crate::mq2raw::{Mq2rawConfig, Subscription};

#[derive(Deserialize)]
#[serde(default)]
pub struct WincrustConfig {
    pub default_network: String,
    pub fifo_path: PathBuf,
    pub buffer_records: u32,
    /// Deserialized one by one, so that an error can name its Receiver.
    pub receivers: Vec<toml::Value>,
}

impl Default for WincrustConfig {
    fn default() -> Self {
        Self {
            default_network: String::new(),
            fifo_path: PathBuf::from("var/run/wincrust.fifo"),
            buffer_records: 131_072,
            receivers: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiverConfig {
    pub name: String,
    /// UDP port. A Receiver has either this or `mq2raw`.
    pub port: Option<u16>,
    pub mq2raw: Option<Mq2rawConfig>,
    pub maps: Vec<PathBuf>,
    pub bind: Option<IpAddr>,
    #[serde(default)]
    pub tz_offset: Option<String>,
    /// Longest time a WIN second waits here before it is sent, however little data it holds.
    pub max_wait_secs: Option<i64>,
}

/// A validated Receiver, ready to hand to the ingest engine.
pub struct Receiver {
    pub name: String,
    /// Where the WIN data comes from; `None` is UDP on `ingest.bind_addr`.
    pub mq2raw: Option<Subscription>,
    pub ingest: IngestConfig,
    pub table: ChannelTable,
}

impl WincrustConfig {
    /// Validate every Receiver and load its Channel Maps. Any problem rejects the whole config.
    pub fn load_receivers(&self, root: &Path) -> Result<Vec<Receiver>, String> {
        let default_network = self.default_network.trim();
        if !default_network.is_empty() && !is_code(default_network, 1, 2) {
            return Err(format!(
                "default_network '{default_network}' must be 1-2 characters A-Z or 0-9"
            ));
        }

        let mut names: HashSet<String> = HashSet::new();
        let mut ports: HashMap<u16, String> = HashMap::new();
        let mut streams: HashMap<String, String> = HashMap::new();
        let mut out = Vec::with_capacity(self.receivers.len());
        // tokio panics on a zero-capacity channel, so reject it before any Receiver starts.
        if self.buffer_records == 0 {
            return Err("buffer_records must be at least 1".into());
        }
        for (i, value) in self.receivers.iter().enumerate() {
            let label = value
                .get("name")
                .and_then(toml::Value::as_str)
                .filter(|name| !name.trim().is_empty());
            let who = label.map_or_else(
                || format!("receiver #{}", i + 1),
                |name| format!("receiver '{name}'"),
            );
            // serde would quote a wrongly typed value, and this one may be a URL with a password.
            if value.get("mq2raw").is_some_and(|v| !v.is_table()) {
                return Err(format!("{who}: mq2raw must be a table"));
            }
            let rx: ReceiverConfig = value
                .clone()
                .try_into()
                .map_err(|e: toml::de::Error| format!("{who}: {}", e.to_string().trim_end()))?;
            let name = rx.name.as_str();
            if name.trim().is_empty() {
                return Err(format!("{who}: name must not be empty"));
            }
            let fail = |msg: String| format!("receiver '{name}': {msg}");
            if !names.insert(name.to_string()) {
                return Err(fail("name is used by more than one receiver".into()));
            }
            let (port, mq2raw) = match (rx.port, &rx.mq2raw) {
                (Some(0), None) => return Err(fail("port must be 1-65535".into())),
                (Some(port), None) => {
                    if let Some(other) = ports.insert(port, name.to_string()) {
                        return Err(fail(format!(
                            "port {port} is already used by receiver '{other}'"
                        )));
                    }
                    (port, None)
                }
                (None, Some(_)) if rx.bind.is_some() => {
                    return Err(fail("bind applies to port, not to mq2raw".into()));
                }
                (None, Some(mq2raw)) => (0, Some(mq2raw.load(root).map_err(fail)?)),
                _ => return Err(fail("needs either port or mq2raw".into())),
            };
            if rx.maps.is_empty() {
                return Err(fail("maps must list at least one file".into()));
            }

            let tz_offset = match &rx.tz_offset {
                Some(raw) => raw
                    .parse::<TzOffset>()
                    .map_err(|e| fail(format!("tz_offset: {e}")))?,
                None => TzOffset::UTC,
            };
            let mut ingest = IngestConfig {
                bind_addr: SocketAddr::new(rx.bind.unwrap_or(Ipv4Addr::UNSPECIFIED.into()), port),
                tz_offset,
                // A second stamped far ahead would make the engine drop all normal data as late.
                ts_future_limit_secs: Some(60),
                mapping_options: ChannelMappingOptions {
                    default_network: default_network.to_string(),
                    ..ChannelMappingOptions::default()
                },
                ..IngestConfig::default()
            };
            if let Some(secs) = rx.max_wait_secs {
                let secs = u8::try_from(secs)
                    .ok()
                    .filter(|secs| *secs <= 60)
                    .ok_or_else(|| fail("max_wait_secs must be 0-60".into()))?;
                ingest.jitter_secs = secs.into();
                ingest.max_flush_latency_secs = 0;
                // Ask for a lost packet early enough for its resend to arrive within the wait.
                ingest.resend_delay_secs = secs.saturating_sub(1).min(1);
            }
            ingest.validate().map_err(|e| fail(e.to_string()))?;

            let mut ids: HashMap<u16, PathBuf> = HashMap::new();
            let mut tables = Vec::with_capacity(rx.maps.len());
            for map in &rx.maps {
                let path = root.join(map);
                let table = load_map(&path).map_err(fail)?;
                for entry in table.entries() {
                    let id = entry.channel_id;
                    let fail_id = |msg: String| {
                        fail(format!("{}: Channel ID {id:04X}: {msg}", path.display()))
                    };
                    if let Some(first) = ids.insert(id, path.clone()) {
                        return Err(fail_id(format!(
                            "duplicate, first defined in {}",
                            first.display()
                        )));
                    }
                    if entry.explicit_network.is_none() && default_network.is_empty() {
                        return Err(fail_id(
                            "no network in the map and default_network is not set".into(),
                        ));
                    }
                    let stream = stream_id(&table, id, &ingest.mapping_options).map_err(fail_id)?;
                    let here = format!("receiver '{name}' Channel ID {id:04X}");
                    if let Some(other) = streams.insert(stream.clone(), here) {
                        return Err(fail_id(format!(
                            "stream {stream} is already mapped by {other}"
                        )));
                    }
                }
                tables.push(table);
            }

            out.push(Receiver {
                name: name.to_string(),
                mq2raw,
                ingest,
                table: ChannelTable::concat(tables),
            });
        }
        Ok(out)
    }
}

fn load_map(path: &Path) -> Result<ChannelTable, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let table = ChannelTable::parse_win2sl_map_bytes(&bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if table.entries().is_empty() {
        return Err(format!("{}: map has no channels", path.display()));
    }
    Ok(table)
}

/// Resolve the `NET.STA.LOC.CHA` of a mapped channel and check it fits a miniSEED v2 header.
fn stream_id(
    table: &ChannelTable,
    id: u16,
    opts: &ChannelMappingOptions,
) -> Result<String, String> {
    // Maps state the channel code, so the sample rate does not influence the result.
    let ch = table
        .resolve(id, 100.0, None, opts)
        .ok_or("cannot be resolved")?;
    for (what, code, min, max) in [
        ("network", &ch.network, 1, 2),
        ("station", &ch.station, 1, 5),
        ("location", &ch.location, 0, 2),
        ("channel", &ch.channel, 3, 3),
    ] {
        if !is_code(code, min, max) {
            return Err(format!(
                "{what} '{code}' must be {min}-{max} characters A-Z or 0-9"
            ));
        }
    }
    Ok(ch.seed_string())
}

fn is_code(code: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write `maps` as `0.map`, `1.map`, ... and load `config` against them.
    fn load(config: &str, maps: &[&str]) -> Result<Vec<Receiver>, String> {
        let dir = tempfile::tempdir().unwrap();
        for (i, body) in maps.iter().enumerate() {
            std::fs::write(dir.path().join(format!("{i}.map")), body).unwrap();
        }
        toml::from_str::<WincrustConfig>(config)
            .map_err(|e| e.to_string())?
            .load_receivers(dir.path())
    }

    const A: &str = "[[receivers]]\nname = 'a'\nport = 1\nmaps = ['0.map']\n";
    const B: &str = "[[receivers]]\nname = 'b'\nport = 2\nmaps = ['1.map']\n";

    #[track_caller]
    fn rejects(config: &str, maps: &[&str], needle: &str) {
        let err = load(config, maps).err().expect("config was accepted");
        assert!(err.contains(needle), "{err}");
    }

    #[test]
    fn map_network_wins_over_default_network() {
        let cfg = format!("default_network = 'IA'\n{A}");
        let rx = load(&cfg, &["0A01 JAGI BHZ\n0A02 GE.BKB BHZ"]).unwrap();
        let name = |id| stream_id(&rx[0].table, id, &rx[0].ingest.mapping_options).unwrap();
        assert_eq!(name(0x0A01), "IA.JAGI..BHZ");
        assert_eq!(name(0x0A02), "GE.BKB..BHZ");
    }

    #[test]
    fn receivers_may_reuse_a_channel_id_and_combine_maps() {
        let cfg = format!("{A}{}", B.replace("['1.map']", "['1.map', '2.map']"));
        let maps = ["0A01 IA.AAA BHZ", "0A01 IA.BBB BHZ", "0A02 IA.BBB BHN"];
        let rx = load(&cfg, &maps).unwrap();
        assert_eq!(rx.len(), 2);
        assert_eq!(rx[1].table.entries().len(), 2);
    }

    #[test]
    fn no_receivers_is_valid() {
        assert!(load("", &[]).unwrap().is_empty());
    }

    #[test]
    fn bad_configuration_is_rejected() {
        let ok = "0A01 IA.AAA BHZ";
        let both = format!("{A}{B}");
        rejects(A, &[], "0.map");
        rejects(A, &["# empty"], "no channels");
        rejects(A, &["zz IA.AAA BHZ"], "0.map");
        rejects(A, &["0A01 AAA BHZ"], "default_network is not set");
        rejects(A, &["0A01 IA.TOOLONG BHZ"], "station 'TOOLONG'");
        rejects(A, &["0A01 IA.AAA BHZ\n0A01 IA.AAA BHN"], "0A01: duplicate");
        rejects(
            &A.replace("['0.map']", "['0.map', '1.map']"),
            &[ok, "0A01 IA.BBB BHZ"],
            "1.map: Channel ID 0A01: duplicate",
        );
        rejects(A, &["0A01 IA.AAA BHZ\n0A02 IA.AAA BHZ"], "already mapped");
        rejects(&both, &[ok, ok], "already mapped by receiver 'a'");
        let same_port = both.replace("port = 2", "port = 1");
        rejects(
            &same_port,
            &[ok, "0A01 IA.BBB BHZ"],
            "port 1 is already used",
        );
        let same_name = both.replace("'b'", "'a'");
        rejects(
            &same_name,
            &[ok, "0A01 IA.BBB BHZ"],
            "more than one receiver",
        );
        rejects(&A.replace("port = 1", "port = 0"), &[ok], "port must be");
        rejects(&A.replace("['0.map']", "[]"), &[ok], "at least one file");
        rejects(&format!("{A}prot = 3\n"), &[ok], "prot");
        rejects(&format!("{A}tz_offset = 'WIB'\n"), &[ok], "tz_offset");
        rejects(
            &format!("default_network = 'ABC'\n{A}"),
            &[ok],
            "default_network",
        );
    }

    #[test]
    fn type_errors_and_unknown_keys_name_the_receiver() {
        for extra in [
            "port = 70000",
            "prot = 3",
            "bind = 'foo'",
            "max_wait_secs = 1.5",
        ] {
            let cfg = A.replace("port = 1\n", "") + extra;
            rejects(&cfg, &[], "receiver 'a': ");
        }
        let second = |entry: &str| format!("{A}[[receivers]]\n{entry}\n");
        let ok = "0A01 IA.AAA BHZ";
        rejects(&second("port = 2"), &[ok], "receiver #2: ");
        rejects(&second("name = 5"), &[ok], "receiver #2: ");
        rejects(&second("name = ' '\nprot = 3"), &[ok], "receiver #2: ");
        rejects("receivers = [1]", &[], "receiver #1: ");
    }

    #[test]
    fn a_password_is_never_echoed() {
        let with = |mq2raw: &str| {
            format!("[[receivers]]\nname = 'm'\nmaps = ['0.map']\nmq2raw = {mq2raw}\n")
        };
        for mq2raw in [
            "{ host = 'h', username = 'u', password = 8675309 }",
            "{ host = 'h', username = 'u', password = 8675.309 }",
            "{ host = 'h', username = 'u', password = [8675309] }",
            "{ host = 'h', username = 'u', password = { x = 8675309 } }",
            "'mqtt://u:8675309@h'",
        ] {
            let err = load(&with(mq2raw), &[]).err().expect("config was accepted");
            assert!(err.contains("receiver 'm': "), "{err}");
            assert!(!err.contains("8675"), "{err}");
        }
    }

    #[test]
    fn max_wait_secs_sets_the_engine_waits() {
        let ok = "0A01 IA.AAA BHZ";
        let waits = |cfg: &str| {
            let rx = load(cfg, &[ok]).unwrap();
            let i = &rx[0].ingest;
            (i.jitter_secs, i.max_flush_latency_secs, i.resend_delay_secs)
        };
        assert_eq!(waits(A), (5, 5, 1));
        for (secs, want) in [
            (0, (0, 0, 0)),
            (1, (1, 0, 0)),
            (2, (2, 0, 1)),
            (60, (60, 0, 1)),
        ] {
            assert_eq!(waits(&format!("{A}max_wait_secs = {secs}\n")), want);
        }
        let mq = "[[receivers]]\nname = 'm'\nmaps = ['0.map']\nmq2raw = { host = 'h' }\n";
        assert_eq!(waits(&format!("{mq}max_wait_secs = 0\n")), (0, 0, 0));
        for bad in [61, 300, -1] {
            rejects(
                &format!("{A}max_wait_secs = {bad}\n"),
                &[ok],
                "receiver 'a': max_wait_secs must be 0-60",
            );
        }
    }

    /// A throwaway self-signed certificate `<name>.pem` and its key `<name>.key` in `dir`.
    fn openssl_pair(dir: &Path, name: &str) {
        let out = std::process::Command::new("openssl")
            .current_dir(dir)
            .args(["req", "-x509", "-nodes", "-days", "1", "-subj", "/CN=test"])
            .args(["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"])
            .args([
                "-keyout",
                &format!("{name}.key"),
                "-out",
                &format!("{name}.pem"),
            ])
            .output()
            .expect("openssl CLI");
        assert!(out.status.success(), "{out:?}");
    }

    #[test]
    fn mq2raw_tls_files_are_parsed_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        std::fs::write(path("0.map"), "0A01 IA.AAA BHZ").unwrap();
        openssl_pair(dir.path(), "ca");
        openssl_pair(dir.path(), "client");
        let ec = std::process::Command::new("openssl")
            .current_dir(dir.path())
            .args(["ec", "-in", "client.key", "-out", "sec1.key"])
            .output()
            .unwrap();
        assert!(ec.status.success(), "{ec:?}");
        let junk = "-----BEGIN CERTIFICATE-----\nc2VjcmV0\n-----END CERTIFICATE-----\n";
        let ca = std::fs::read_to_string(path("ca.pem")).unwrap();
        std::fs::write(path("bundle.pem"), format!("{junk}{ca}")).unwrap();
        std::fs::write(path("junk.pem"), junk).unwrap();
        std::fs::write(path("garbage.pem"), "secret garbage").unwrap();

        let load = |tls: &str| {
            toml::from_str::<WincrustConfig>(&format!(
                "[[receivers]]\nname = 'm'\nmaps = ['0.map']\nmq2raw = {{ host = 'h', {tls} }}\n"
            ))
            .unwrap()
            .load_receivers(dir.path())
        };
        let client = |cert: &str, key: &str| {
            format!("ca_file = 'ca.pem', cert_file = '{cert}', key_file = '{key}'")
        };
        for good in [
            "ca_file = 'ca.pem'".to_string(),
            "ca_file = 'bundle.pem'".to_string(),
            client("client.pem", "client.key"),
            client("client.pem", "sec1.key"),
        ] {
            if let Err(e) = load(&good) {
                panic!("{good}: {e}");
            }
        }
        for (tls, file) in [
            ("ca_file = 'garbage.pem'".to_string(), "garbage.pem"),
            ("ca_file = 'junk.pem'".to_string(), "junk.pem"),
            ("ca_file = 'client.key'".to_string(), "client.key"),
            (client("garbage.pem", "client.key"), "garbage.pem"),
            (client("client.pem", "garbage.pem"), "garbage.pem"),
            (client("client.pem", "ca.pem"), "ca.pem"),
            (client("client.pem", "ca.key"), "ca.key"),
        ] {
            let err = load(&tls)
                .err()
                .unwrap_or_else(|| panic!("{tls}: accepted"));
            assert!(err.starts_with("receiver 'm': "), "{err}");
            assert!(err.contains(file), "{tls}: {err}");
            assert!(!err.contains("secret") && !err.contains("BEGIN"), "{err}");
        }
    }

    #[test]
    fn mq2raw_receivers_are_validated() {
        let ok = "0A01 IA.AAA BHZ";
        let base = "[[receivers]]\nname = 'm'\nmaps = ['0.map']\n";
        let with = |table: &str| format!("{base}mq2raw = {{ {table} }}\n");
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("0.map"), ok).unwrap();
        openssl_pair(dir.path(), "ca");
        let target = |table: &str| {
            let rx = toml::from_str::<WincrustConfig>(&with(table))
                .unwrap()
                .load_receivers(dir.path())
                .unwrap_or_else(|e| panic!("{table}: {e}"));
            rx[0].mq2raw.as_ref().unwrap().to_string()
        };
        assert_eq!(target("host = 'h'"), "mqtt://h:1883 topic 'win/data'");
        assert_eq!(
            target("host = 'h', topic = 'win/+', qos = 1, ca_file = 'ca.pem'"),
            "mqtts://h:8883 topic 'win/+'"
        );
        target("host = 'h', client_id = 'c', username = 'u', password = 'p'");

        rejects(base, &[ok], "either port or mq2raw");
        rejects(
            &format!("{base}port = 1\nmq2raw = {{ host = 'h' }}\n"),
            &[ok],
            "either port or mq2raw",
        );
        rejects(
            &format!("{base}bind = '127.0.0.1'\nmq2raw = {{ host = 'h' }}\n"),
            &[ok],
            "bind applies to port",
        );
        for (table, needle) in [
            ("host = ''", "mq2raw.host"),
            ("host = 'h', port = 0", "mq2raw.port"),
            ("host = 'h', topic = 'win/#/x'", "mq2raw.topic"),
            ("host = 'h', qos = 3", "mq2raw.qos"),
            ("host = 'h', client_id = ''", "mq2raw.client_id"),
            ("host = 'h', password = 'p'", "mq2raw.username"),
            ("host = 'h', ca_file = 'none.pem'", "none.pem"),
            ("host = 'h', cert_file = '0.map'", "set together"),
            (
                "host = 'h', cert_file = '0.map', key_file = '0.map'",
                "needs mq2raw.ca_file",
            ),
            ("host = 'h', tpoic = 'x'", "tpoic"),
        ] {
            rejects(&with(table), &[ok], needle);
        }
    }

    #[test]
    fn map_that_is_a_fifo_is_rejected_without_hanging() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("0.map");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success()
        );
        let root = dir.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = toml::from_str::<WincrustConfig>(A)
                .map_err(|e| e.to_string())
                .and_then(|cfg| cfg.load_receivers(&root));
            let _ = tx.send(result);
        });
        let result = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("load_receivers blocked on FIFO map");
        let err = result.err().expect("config was accepted");
        assert!(err.contains("0.map"), "{err}");
        assert!(err.contains("not a regular file"), "{err}");
    }

    #[test]
    fn map_relative_symlink_to_regular_file_works() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real.map"), "0A01 IA.AAA BHZ").unwrap();
        std::os::unix::fs::symlink("real.map", dir.path().join("0.map")).unwrap();
        let cfg: WincrustConfig = toml::from_str(A).unwrap();
        let rx = cfg.load_receivers(dir.path()).unwrap();
        assert_eq!(rx.len(), 1);
    }

    #[test]
    fn buffer_records_must_be_at_least_one() {
        let err = load("buffer_records = 0\n", &[]).err().unwrap();
        assert!(err.contains("buffer_records"), "{err}");
        // The engine keeps its own default capacity; buffer_records belongs to the pump.
        let rx = load("buffer_records = 5\n", &[]).unwrap();
        assert!(rx.is_empty());
    }

    #[test]
    fn shipped_files_are_valid() {
        let cfg: WincrustConfig = toml::from_str(include_str!("../defaults.toml")).unwrap();
        assert!(cfg.receivers.is_empty());
        let raw: toml::Value = toml::from_str(include_str!("../defaults.toml")).unwrap();
        assert_eq!(
            raw["supervisor"]["stop_grace_timeout_secs"].as_integer(),
            Some(15)
        );
        let cfg = format!("default_network = 'IA'\n{A}");
        load(&cfg, &[include_str!("../examples/wincrust.map")]).unwrap();
    }

    /// A top-level key written below `[logging]` belongs to that table and is silently ignored.
    #[test]
    fn guide_examples_keep_top_level_keys_out_of_logging() {
        let guide = include_str!("../docs/guides/plugins/wincrust.md");
        let mut checked = 0;
        for block in guide.split("```toml\n").skip(1) {
            let example: toml::Table = block.split("```").next().unwrap().parse().unwrap();
            if let Some(logging) = example.get("logging") {
                let keys: Vec<_> = logging.as_table().unwrap().keys().collect();
                assert_eq!(keys, ["level"]);
                checked += 1;
            }
        }
        assert!(checked > 0, "no example has a [logging] table");
    }
}
