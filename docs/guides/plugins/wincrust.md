# `wincrust` Plugin Guide & Setup

`wincrust` is a CrustComP **Plugin** that receives live WIN telemetry and feeds it to `seedcrust`. Every consumer of `seedcrust` (SeedLink clients, `crustarc`, `crust-watcher`, `crust-fdsnws`) then sees the WIN stations like any other station. It closes one gap in the acquisition path: SeisComP networks that speak the WIN protocol, over UDP or an MQTT broker, need no C toolchain, no shared memory, and no upstream SeedLink hop on the receiving server.

- **Manifest (`plugin.toml`):** `version = "0.1.0"`, `dependencies = ["seedcrust"]`, `provides = []`, `consumes = []`, `crustcomp_api = "^0.1.0"`, `ipc_proto = "1.0"`, `os = "linux"`, `arch = "x86_64"`.
- **Config File Reference:** [wincrust Config File Reference (`etc/plugins/wincrust.toml`)](wincrust-config.md).

---

## Part 1: Plugin Documentation

### 1.1 Entrypoint, Environment & Root

`crustcompd` launches the `wincrust` binary as an out-of-process Plugin and binds its control socket at `$CRUSTCOMP_ROOT/var/run/wincrust.sock`. Its only CLI flag is `--version` (or `-V`), which prints the version and exits; it reads configuration through the Plugin SDK.

- `CRUSTCOMP_ROOT` sets the base directory when the root is not passed in. Without it, `~/.crustcomp` is used if it exists, then `/var/lib/crustcomp` if it exists, and otherwise `~/.crustcomp`. Every relative path in the config resolves under it.
- `wincrust` writes its own messages (start lines, summaries, warnings) to `stdout` as JSON, one per line, whatever the log level. `[logging].level` filters only the diagnostics of its libraries, which go to `stderr`; `RUST_LOG` overrides it when it holds a valid `EnvFilter` directive. `crustcomp logs wincrust` shows both.
- Configuration is resolved in CrustComP's layered order: shipped `defaults.toml`, then `etc/global.toml`, then `etc/plugins/wincrust.toml`.

Changes to `wincrust.toml` or to a Channel Map need a restart (`crustcomp stop wincrust` then `crustcomp start wincrust`). `crustcomp reload wincrust` applies nothing and only logs a warning that a restart is needed.

---

### 1.2 Receivers

A **Receiver** is one source of WIN data together with the Channel Maps that apply to it. It has either a UDP `port` or an `mq2raw` table, never both.

```toml
[[receivers]]
name = "network-a"
port = 18001
maps = ["etc/wincrust/a.map"]
bind = "192.168.1.10"   # optional, default every interface
tz_offset = "JST"      # optional, default "UTC"
```

- `name` must be unique and non-empty. It appears in every log line for that Receiver.
- `port` must be `1-65535` and unique across Receivers. Each socket is bound with exclusive semantics (no `SO_REUSEADDR`), so a port already held by another process rejects the whole configuration before any Receiver starts.
- `bind` restricts the UDP socket to one address. It applies to `port` only.
- Let only the WIN senders reach `port`, with a firewall. WIN has no login: any host that reaches the port can inject false data or make a channel drop its real data.
- `maps` must list at least one file.
- `tz_offset` is the time zone of the WIN timestamps the sender writes: `"UTC"`, `"JST"`, or an offset such as `"+07:00"`, `"-0330"`. Data sent in JST is stored at the correct UTC time.

Receivers with no `[[receivers]]` at all leave `wincrust` running and idle, with a warning in the log.

---

### 1.3 Channel Map and Default Network

A **Channel Map** assigns each WIN Channel ID to a stream identity (network, station, location, channel). It uses the `win2sl.map` format:

```
# <Channel ID, hex>  <STA | NET.STA | NET.STA.LOC>  <channel>
0A01  IA.JAGI.00  BHZ
0A02  IA.JAGI.00  BHN

# No network: uses default_network from wincrust.toml
0B01  SMRI  SHZ

# Stream ID in one column: NET.STA.LOC.CHA (location may be empty)
0C01  GE.BKB..BHZ
```

`default_network` fills the network for entries that do not state one. A network written in the map always wins. Every code must be uppercase A-Z or 0-9, with network 1-2 characters, station 1-5, location 0-2, and channel exactly 3.

Validation rejects the whole configuration, naming the file and Channel ID, when:

- a Channel ID appears twice in one Receiver's maps,
- an entry has no network and `default_network` is empty,
- a resolved stream ID is already mapped by another Receiver or Channel ID,
- a map is a FIFO or other non-regular file (it is read as a regular file, so it cannot hang).

A Channel ID must be unique inside one Receiver but may be reused in another. Each map path is resolved under `$CRUSTCOMP_ROOT`.

---

### 1.4 MQTT reception (`mq2raw`)

Some networks publish WIN data to an MQTT broker with `raw2mq`. `mq2raw` takes the place of `port`, and `wincrust` subscribes to the broker itself, so no C program and no shared memory are needed on the receiving server.

```toml
[[receivers]]
name = "network-mq"
maps = ["etc/wincrust/mq.map"]

[receivers.mq2raw]
host = "broker.example"
topic = "win/data"
```

Each message is one WIN1 second block, `[BCD time][channel blocks]`, which the WIN codec already decodes. Channel Maps, reordering, miniSEED packing and the Ingest FIFO are shared with UDP.

| C `mq2raw` option | Key in `[receivers.mq2raw]` | Default |
| :--- | :--- | :--- |
| `host` | `host` | required |
| `-p` | `port` | `1883`, or `8883` when TLS is on |
| `-t` | `topic` | `win/data` |
| `-q` | `qos` | `0` |
| `-i` | `client_id` | assigned by the broker |
| `-u`, `-P` | `username`, `password` | no login |
| `-s` with `-c` | `ca_file` (setting it turns TLS on) | no TLS |
| `-C`, `-k` | `cert_file`, `key_file` | no client certificate |
| `out_key`, `shm_size`, `-a`, `-b`, `-D` | not needed | |

- `password` without `username` is rejected. `cert_file` and `key_file` must be set together and need `ca_file`.
- For a broker with a public CA, point `ca_file` at the system bundle, for example `/etc/ssl/certs/ca-certificates.crt`.
- Without TLS the password crosses the network in clear text. Also restrict who can read `wincrust.toml`, since the password is stored there.
- To keep data published while `wincrust` is down, set `client_id`, use `qos = 1`, and run `raw2mq -q 1`. The `client_id` must be unique per broker, and the broker caps how many messages it stores.
- Data lost because `raw2mq` disconnected from the broker cannot be recovered: `raw2mq` discards it.
- Run `raw2mq` without `-a` and `-j`. ASCII and JSON are not WIN and count as `errors`, so avoid topics like `win/#` if the sender publishes them too.

---

### 1.5 Ingest FIFO to `seedcrust`

Records leave `wincrust` through the named pipe at `fifo_path` (default `var/run/wincrust.fifo`, resolved under `$CRUSTCOMP_ROOT`), which the operator configures as a `[[drivers.mseedfifo]]` in `seedcrust`. Records enter the Ringbuffer directly, and `seedcrust` works unmodified.

- While `seedcrust` is away, records wait in memory, up to `buffer_records` (default `131072`, 512 bytes of data each). New records are dropped once it is full, so UDP keeps being read.
- Several Receivers share the FIFO. A 512-byte write is below `PIPE_BUF`, so writes stay atomic.
- There is no acknowledgement: records already handed over when `seedcrust` crashes can be lost. A normal `seedcrust` stop or restart can lose them too: its `mseedfifo` Driver does not drain the pipe, so up to 64 KiB (about 128 records) counted in `records_sent` are discarded.
- `kill -9` of `wincrust` loses about 10 seconds of UDP data per channel. `kill -9` of `seedcrust` can leave duplicate records in the archive; none are lost from it.
- On stop, `wincrust` flushes for up to 10 seconds. The Supervisor's stop grace is 15 seconds (`[supervisor] stop_grace_timeout_secs`), so buffered records are reported lost before a `SIGKILL`. Anything still undelivered is logged as `lost=N`.

---

### 1.6 Runtime Metrics and Log Summary

Every Receiver logs a summary every 60 seconds and once more at shutdown. All numbers count from start except `buffered`:

| Field | Meaning |
| :--- | :--- |
| `packets` | UDP packets or MQTT messages received |
| `records_sent` | miniSEED records written to the FIFO |
| `buffered` | records currently waiting for `seedcrust` |
| `dropped` | new records discarded because the buffer was full |
| `unmapped` | data blocks whose Channel ID is not in the map |
| `late` | data that arrived too late to be used |
| `future` | Second Blocks rejected because their timestamp is more than 60 seconds ahead of the server clock. Check the sender clock, the server clock and `tz_offset` |
| `duplicate` | seconds or resends received more than once |
| `errors` | packets or messages that were not readable WIN, or data that failed miniSEED packing |
| `seedcrust` | `connected`, or `waiting` when the FIFO has no reader |

Warnings that need action:

- `has no reader`: start `seedcrust`, and check that its `fifo_path` matches `wincrust`'s.
- `seedcrust stopped reading`: `seedcrust` exited. Records are held and sent once it returns.
- `no connection to mqtt(s)://...`: the broker is unreachable or refused the login; the reason is in parentheses. `wincrust` retries every 5 seconds.
- `broker refused the subscription`: the user is not allowed to read the topic. Fix the broker ACL and restart.
- `buffer_records full`: new data is being dropped. Restart `seedcrust` or raise `buffer_records`.
- `lost=N`: `N` records were still unsent after the 10 second drain at shutdown.

If a Receiver fails, `wincrust` exits with an error and the Supervisor restarts it.

---

### 1.7 Live Control

| Change | Applies live? |
| :--- | :--- |
| `etc/plugins/wincrust.toml`, Channel Maps | **No (Restart)** |
| `[logging].level` | **No (Restart)** |
| Station tags, Scope assignment | Yes, through the Plugin SDK control socket |

---

## Part 2: Step-by-Step Setup

### Setup 0: Install from the Marketplace

Each GitHub release holds the Plugin archive and its own single-Plugin Marketplace (`marketplace.toml`). `seedcrust` must be installed first.

```bash
curl -fsSL https://raw.githubusercontent.com/kroniz-utab/crustcomp/stable/install.sh | bash
crustcomp plugin install seedcrust
crustcomp plugin install wincrust
crustcomp plugin upgrade wincrust   # later, for a new version
```

Both come from the official catalog, which `crustcomp init` registers. You can also add this repository's own Marketplace, `https://github.com/kroniz-utab/wincrust/releases/latest/download`, with `crustcomp marketplace add wincrust <url>`.

Developers can build from source instead. Package, then copy the catalog and archive into a plain folder (a git checkout is read as a Git Marketplace and would skip the ignored `dist/`):

```bash
scripts/package.sh
mkdir -p /tmp/wincrust-marketplace && cp marketplace.toml /tmp/wincrust-marketplace/ && cp -r dist /tmp/wincrust-marketplace/dist
crustcomp marketplace add wincrust /tmp/wincrust-marketplace
crustcomp plugin install wincrust@wincrust
```

---

### Setup 1: Minimal UDP Receiver

1. Check the dependency and the FIFO on the `seedcrust` side. `seedcrust` must be installed (`dependencies = ["seedcrust"]`). Add to `$CRUSTCOMP_ROOT/etc/plugins/seedcrust.toml`:

   ```toml
   [[drivers.mseedfifo]]
   name = "wincrust"
   fifo_path = "/home/USER/.crustcomp/var/run/wincrust.fifo"
   ```

   The path must be absolute and name the same file as `wincrust`'s `fifo_path`.

2. Write `$CRUSTCOMP_ROOT/etc/plugins/wincrust.toml`:

   ```toml
   default_network = "IA"

   [[receivers]]
   name = "network-a"
   port = 18001
   maps = ["etc/wincrust/a.map"]
   ```

3. Write `$CRUSTCOMP_ROOT/etc/wincrust/a.map`:

   ```
   0A01  IA.JAGI.00  BHZ
   0A02  IA.JAGI.00  BHN
   ```

4. Enable and start both Plugins:

   ```bash
   crustcomp enable seedcrust wincrust
   crustcomp start seedcrust wincrust
   crustcomp logs wincrust
   ```

   If `seedcrust` is already running, `crustcomp reload seedcrust` (restarts all its Drivers) then `crustcomp start wincrust` is enough.

---

### Setup 2: Production MQTT Receiver with TLS and Login

1. Prepare the CA and an optional client certificate and key as PEM files.

2. Write the `mq2raw` table:

   ```toml
   # Top-level keys go above the first [table].
   buffer_records = 262144
   fifo_path = "var/run/wincrust.fifo"

   [logging]
   level = "info"

   [[receivers]]
   name = "network-mq"
   maps = ["etc/wincrust/mq.map"]
   tz_offset = "UTC"

   [receivers.mq2raw]
   host = "broker.example.org"
   port = 8883
   topic = "win/data"
   qos = 1
   client_id = "wincrust-mq"
   username = "wincrust"
   password = "REPLACE_ME"
   ca_file = "etc/wincrust/ca.pem"
   # cert_file = "etc/wincrust/client.pem"
   # key_file  = "etc/wincrust/client.key"
   ```

3. Restrict the config file, then start:

   ```bash
   chmod 600 ~/.crustcomp/etc/plugins/wincrust.toml
   crustcomp enable wincrust
   crustcomp start wincrust
   crustcomp logs wincrust --lines 40
   ```

   A broker that cannot be reached does not stop start-up: `wincrust` keeps retrying every 5 seconds and logs `subscribed to` once it succeeds.

---

### Verification Checklist

1. Confirm the plugin status: `crustcomp status` shows a `wincrust` line with `state=running` and `healthy=true`.
2. Watch the log for the start line: `receiver 'network-a' listening on udp://0.0.0.0:18001 with 2 channel(s), data waits up to 10 s` (UDP), or `receiver 'network-mq' connecting to mqtts://broker.example.org:8883 topic 'win/data' with N channel(s), data waits up to 10 s` followed by `receiver 'network-mq': subscribed to mqtts://broker.example.org:8883 topic 'win/data'` (MQTT). The wait is `max_wait_secs`, or 10 when unset.
3. Check that `seedcrust` is reading the FIFO: the log shows `feeding seedcrust via`, and the summary line (every 60 seconds) ends with `seedcrust=connected`, not `seedcrust=waiting`.
4. Open a SeedLink client first, because `DATA` starts at the live edge and does not show records stored earlier:

   ```bash
   printf 'STATION JAGI IA\r\nSELECT 00BHZ\r\nDATA\r\nEND\r\n' | nc 127.0.0.1 18000   # keeps printing records; Ctrl+C to stop
   ```
5. Then, while it runs, send a WIN packet to the UDP port or publish one with `raw2mq`. The record appears after the wait of step 2.
6. After 60 seconds, read the summary line: `packets` should grow, and `errors`, `unmapped`, `late`, `future` and `duplicate` should stay at 0 for a clean feed.
