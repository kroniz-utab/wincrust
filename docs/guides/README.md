# wincrust Documentation Guides

**wincrust** is an Apache-2.0, pure-Rust CrustComP **Plugin** for Linux `x86_64`. It receives live WIN telemetry over UDP or from an MQTT broker and feeds miniSEED records to `seedcrust`, so WIN stations reach SeedLink clients, `crustarc`, `crust-watcher` and `crust-fdsnws` like any other station.

It is installed standalone, depends on `seedcrust`, and takes the place of the C WIN acquisition programs (`recvt`, `mq2raw`) on the receiving server.

---

## Plugin

| Plugin | Version | Provides | Consumes | Default Endpoints & Paths | Documentation | Config Reference |
| :--- | :---: | :--- | :--- | :--- | :--- | :--- |
| **`wincrust`** | `0.1.0` | none | none | UDP Receiver ports (from config), Ingest FIFO `var/run/wincrust.fifo`, control socket `var/run/wincrust.sock` | [wincrust Guide](plugins/wincrust.md) | [wincrust Config](plugins/wincrust-config.md) |

`dependencies = ["seedcrust"]`. `provides` and `consumes` are empty: `wincrust` talks to `seedcrust` through a FIFO file, not a CrustComP IPC contract.

---

## Guide Index

1. **`wincrust` (WIN Receiver, UDP and MQTT)**
   - [Plugin Documentation & Step-by-Step Setup Guide](plugins/wincrust.md)
   - [Complete Config File Reference (`etc/plugins/wincrust.toml`)](plugins/wincrust-config.md)

Architecture decisions are in [../adr](../adr): ADR 0001 for the FIFO delivery to `seedcrust`, ADR 0002 for receiving `raw2mq` data inside `wincrust`.

---

## Key Terminology

wincrust guides follow the vocabulary in the repository [GLOSSARY](../../GLOSSARY.md):

- **Plugin**: The out-of-process `wincrust` binary managed under `$CRUSTCOMP_ROOT/plugins/wincrust/`.
- **Receiver**: One source of WIN data (a UDP port or an mq2raw Subscription) with its Channel Maps.
- **mq2raw Subscription**: A topic on an MQTT broker where `raw2mq` publishes WIN data.
- **Channel Map**: A `wincrust.map` file assigning each WIN Channel ID to a stream identity.
- **Default Network**: The network code for Channel Map entries that do not state one.
- **Ingest FIFO**: The named pipe through which `wincrust` hands miniSEED records to `seedcrust`.
