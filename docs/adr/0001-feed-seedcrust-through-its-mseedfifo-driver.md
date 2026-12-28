---
status: accepted
---

# Feed `seedcrust` through its existing `mseedfifo` Driver

`wincrust` writes miniSEED records to a FIFO that the operator configures as a `[[drivers.mseedfifo]]` in `seedcrust`. Records enter the Ringbuffer directly, so SeedLink clients, `crustarc`, `crust-watcher` and `crust-fdsnws` receive WIN data without an upstream SeedLink hop, and `seedcrust` 0.1.2 works unmodified.

## Considered Options

- **A FIFO `seedcrust` always opens**: needs no operator settings, but needs a new `seedcrust` release. `wincrust` would barely change, so this stays open for later.
- **Direct `shm://` egress** (the `crust-win` plan in win2sc ADR-0005): rejected. `seedcrust`'s ring has a single writer, and a separate ring would bypass the Ringbuffer, so SeedLink clients would never see the data.
- **`wincrust` as a SeedLink server pulled by a `chain` Driver**: rejected. It adds the extra upstream hop this Plugin exists to remove.
- **`wincrust` editing `etc/plugins/seedcrust.toml` itself**: rejected. One Plugin must not rewrite another's configuration.

## Consequences

- The FIFO path is set in two files. A mismatch delivers nothing, so `wincrust` warns in its log while the FIFO has no reader.
- `dependencies = ["seedcrust"]` checks presence only. A minimum-version check is deferred until both are publicly released.
- There is no acknowledgement: records already handed over when `seedcrust` crashes, stops or restarts can be lost.
