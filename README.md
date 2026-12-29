<div align="center">

<h1><img src="waveform.svg" alt="WinCrust" width="100%"></h1>

**Receive WIN seismic telemetry over UDP or MQTT and forward miniSEED records to SeedCrust for SeedLink distribution and archiving.**

[![Latest release](https://img.shields.io/github/v/release/kroniz-utab/wincrust?style=flat-square&color=ffac69)](https://github.com/kroniz-utab/wincrust/releases/latest) ![Platform](https://img.shields.io/badge/Linux-x86__64-334155?style=flat-square)

**[Install](#install)** · **[Connect a station](#connect-a-station)** · **[MQTT](#mqtt)** · **[Latency](#latency)** · **[Troubleshooting](#troubleshooting)** · **[Development](#development)**

</div>

## Install

**WIN digitizer → UDP or MQTT → WinCrust → miniSEED FIFO → SeedCrust**

Install [CrustComP](https://github.com/kroniz-utab/crustcomp) on Linux x86_64. Install `seedcrust` first because it reads the records WinCrust produces.

```bash
curl -fsSL https://raw.githubusercontent.com/kroniz-utab/crustcomp/stable/install.sh | bash
export PATH="$HOME/.local/bin:$PATH"
crustcomp plugin install seedcrust
crustcomp plugin install wincrust
```

## Connect a station

All relative paths below start at your CrustComP root, normally `~/.crustcomp`.

**1. Map the channel.** Create `etc/wincrust/a.map`. Replace the example hex ID and stream codes with your station's values. See the [complete example](examples/wincrust.map).

```text
0A01  IA.JAGI.00  BHZ
```

**2. Configure UDP.** Save this in `etc/plugins/wincrust.toml`.

```toml
default_network = "IA"

[[receivers]]
name = "network-a"
port = 18001
maps = ["etc/wincrust/a.map"]
tz_offset = "UTC"
```

> **Restrict UDP access to trusted senders.** WIN has no login. By default the receiver listens on all interfaces. Set `bind` to a local IP to limit it to one interface.

Channel IDs must be unique within a receiver. Use separate ports for networks with overlapping IDs. Explicit network codes override `default_network`. Set `tz_offset = "JST"` for a sender using Japan Standard Time. See [all defaults](defaults.toml).

**3. Connect the FIFO.** Append this block to `etc/plugins/seedcrust.toml`. Replace the example with the absolute path matching WinCrust's `fifo_path`.

```toml
[[drivers.mseedfifo]]
name = "wincrust"
fifo_path = "/home/USER/.crustcomp/var/run/wincrust.fifo"
```

**4. Start both plugins** on a fresh node.

```bash
crustcomp enable seedcrust wincrust
crustcomp start seedcrust wincrust
crustcomp logs wincrust
```

If SeedCrust is running, reload it first with `crustcomp reload seedcrust` (this restarts all its drivers), then enable and start WinCrust. After changing a map or receiver, run `crustcomp stop wincrust && crustcomp start wincrust`. Reload alone leaves the old settings active.

## MQTT

For binary data from `raw2mq`, replace the UDP receiver with this block. Keep the channel map and FIFO setup.

```toml
[[receivers]]
name = "network-mq"
maps = ["etc/wincrust/a.map"]

[receivers.mq2raw]
host = "broker.example"
topic = "win/data"
ca_file = "/etc/ssl/certs/ca-certificates.crt"
```

| Setting | Behavior |
|---|---|
| `ca_file` | Enables TLS on port 8883 by default. Without TLS, port 1883 is the default and passwords travel in clear text. |
| `username`, `password` | Optional broker credentials. Restrict access to the TOML file. |
| `cert_file`, `key_file` | Client certificate and private key for mutual TLS |
| `client_id`, `qos` | For offline delivery use a unique persistent ID, `qos = 1` and `raw2mq -q 1`. Broker queue limits apply. |

Use normal `recvt` mode and run `raw2mq` without `-a` or `-j`. ASCII and JSON payloads count as errors. Data discarded while the publisher is disconnected cannot be recovered.

## Latency

WinCrust normally waits about 5–10 seconds to reorder packets and fill 512-byte records. Set `max_wait_secs` inside a receiver (0–60). Try **1** for UDP or **0** for ordered MQTT delivery. Check the startup log for the selected wait.

Short waits leave more padding in each record. Quiet signals can use up to six times the space. Increase the wait if `late` keeps rising. Zero leaves no time to reorder packets.

## Troubleshooting

Check the per-receiver summary every 60 seconds and at shutdown. Compare `packets` with `records_sent` to distinguish incoming traffic from records written to the pipe.

| Signal | What to check |
|---|---|
| `idle` | No receiver is configured. Invalid maps or occupied ports prevent startup. |
| `unmapped`, `errors` | Check the hex ID, binary WIN format and miniSEED encoding. |
| `future` | Timestamps exceed server time by over 60 seconds. Check both clocks and the time zone. |
| `late`, `duplicate` | Inspect packet order and repeated data. |
| `waiting`, `has no reader` | Start SeedCrust and check both FIFO paths. |
| `buffered`, `dropped` | Restore the reader. A full buffer drops new records. Size `buffer_records` for expected outages. |
| `lost=N` | N records remained after the 10-second shutdown window. Keep the reader running during shutdown. |
| MQTT connection failure | Check credentials and connectivity. Retries occur every five seconds. For a refused subscription, fix the broker ACL and restart. |

A successful FIFO write does not guarantee archival. A reader restart can lose pending pipe data (up to 64 KiB, about 128 records). A forced WinCrust stop loses its memory buffer and can cost roughly ten seconds of UDP data per channel. A SeedCrust restart can also produce duplicates.

## Development

Run `cargo test --locked`. End-to-end tests use `openssl`, `python3`, `../seedcrust/plugins/seedcrust` and sibling debug binaries. Override the latter with `CRUSTCOMP_BIN` and `SEEDCRUST_BIN`.

<details>
<summary><strong>Local packaging, static builds and catalog signing</strong></summary>

Package the catalog and archives together in a plain directory outside the Git checkout. The Git marketplace only sees committed files.

```bash
scripts/package.sh
catalog=$(mktemp -d)
cp -r marketplace.toml dist "$catalog/"
crustcomp marketplace add wincrust "$catalog"
crustcomp plugin install wincrust@wincrust
```

Native builds require compatible glibc. For a static musl build, pass the matching target and Rust copyright file when packaging an existing binary.

```bash
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo \
  -v "$PWD":/src -w /src \
  rust:1-alpine sh -ec 'cargo build --release --locked --target x86_64-unknown-linux-musl
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" target/x86_64-unknown-linux-musl/release/'
scripts/package.sh --target x86_64-unknown-linux-musl \
  --rust-copyright target/x86_64-unknown-linux-musl/release/COPYRIGHT-library.html \
  target/x86_64-unknown-linux-musl/release/wincrust
```

The release catalog is unsigned. For your own catalog, keep the private key and its backup outside the checkout and secure them offline.

```bash
(umask 077 && openssl genpkey -algorithm ed25519 -out ~/wincrust-signing.pem)
scripts/package.sh --sign-key ~/wincrust-signing.pem
```

The CLI pins the first signing key. A replacement requires users to remove and re-add the catalog after verifying the new key. Upgrade the installed plugin with `crustcomp plugin upgrade wincrust@wincrust` for this local catalog.

</details>

[Release guide](docs/releasing.md) · [Dependencies](docs/dependency-footprint.md) · [License](LICENSE)
