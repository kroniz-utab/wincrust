# `wincrust` Configuration Reference (`etc/plugins/wincrust.toml`)

User configuration for `wincrust` lives at `$CRUSTCOMP_ROOT/etc/plugins/wincrust.toml`. It is Layer 3 of CrustComP's layered TOML resolution, over `plugins/wincrust/defaults.toml` (Layer 1) and `etc/global.toml` (Layer 2). Every relative path resolves under `$CRUSTCOMP_ROOT`.

Fields below are verified from `src/config.rs`, `src/mq2raw.rs` and `defaults.toml`.

---

## Top-level keys

| Key | Type | Default | Description |
| :--- | :--- | :---: | :--- |
| `default_network` | `string` | `""` | Network code for Channel Map entries that do not state one (1-2 characters A-Z or 0-9). A network in the map wins. |
| `fifo_path` | `string` | `"var/run/wincrust.fifo"` | Ingest FIFO that `seedcrust` reads with `[[drivers.mseedfifo]]`. Must match the `fifo_path` configured there. |
| `buffer_records` | `integer` (`u32`) | `131072` | Records each Receiver holds in memory while `seedcrust` is down (512 bytes of data each). Must be at least 1. |
| `receivers` | `array of table` | `[]` | One entry per UDP port or MQTT subscription. Empty leaves the Plugin running and idle. |

---

## `[[receivers]]`

| Key | Type | Default | Description |
| :--- | :--- | :---: | :--- |
| `name` | `string` | required | Unique, non-empty Receiver name used in log lines. |
| `port` | `integer` (`u16`) | none | UDP port to listen on (1-65535, unique across Receivers). Mutually exclusive with `mq2raw`. |
| `mq2raw` | `table` | none | MQTT source instead of `port`. See below. |
| `maps` | `array of string` | required | Channel Map files for this Receiver, at least one. |
| `bind` | `string` (IP) | all interfaces | UDP bind address. Rejected together with `mq2raw`. |
| `tz_offset` | `string` | `"UTC"` | Time zone of the WIN timestamps: `"UTC"`, `"JST"`, `"+07:00"`, `"-0330"`. Max 18 hours. |
| `max_wait_secs` | `integer` (0-60) | none | Send each WIN second at most this long after it arrives, zero-filling the rest of the 512-byte record. Unset, data waits about 5 to 10 seconds. Start with `1` for UDP and `0` for MQTT. A second that arrives after a newer one was sent is dropped as `late`; `0` has no tolerance for this. Data volume grows up to about 6x on a quiet signal, less on a noisy one, so `buffer_records`, the Ringbuffer and the archive cover less time. |

A Receiver must have exactly one of `port` or `mq2raw`.

---

## `[receivers.mq2raw]`

| Key | Type | Default | Description |
| :--- | :--- | :---: | :--- |
| `host` | `string` | required | Broker host name or address. Must not be empty. |
| `port` | `integer` (`u16`) | `1883`, or `8883` with `ca_file` | Broker port. Must not be 0. |
| `topic` | `string` | `"win/data"` | Subscription filter. Must be a valid MQTT filter. |
| `qos` | `integer` (`u8`) | `0` | Requested QoS: `0`, `1` or `2`. |
| `client_id` | `string` | none | Client identifier. A fixed ID keeps the session persistent, so the broker holds QoS 1 and 2 messages while `wincrust` is away. |
| `username` | `string` | none | Login user. |
| `password` | `string` | none | Login password. Requires `username`. |
| `ca_file` | `string` | none | CA PEM file. Setting it turns TLS on. |
| `cert_file` | `string` | none | Client certificate PEM. Requires `key_file` and `ca_file`. |
| `key_file` | `string` | none | Client private key PEM. Requires `cert_file` and `ca_file`. |

Unknown keys inside the `mq2raw` table are rejected.

---

## `[logging]`

| Key | Type | Default | Description |
| :--- | :--- | :---: | :--- |
| `logging.level` | `string` | `"info"` | Filter for library diagnostics on `stderr`; `wincrust`'s own messages are always written. `RUST_LOG` overrides it when set. |

---

## `[supervisor]`

| Key | Type | Default | Description |
| :--- | :--- | :---: | :--- |
| `supervisor.stop_grace_timeout_secs` | `integer` | `15` | Stop grace before the Supervisor sends `SIGKILL`. Must outlast the 10 second drain, or buffered records are lost mid-flush. |

---

## Channel Map (`wincrust.map`)

One mapping per line, `#` starts a comment:

```
<Channel ID, hex>  <STA | NET.STA | NET.STA.LOC>  <channel>
<Channel ID, hex>  <NET.STA.LOC.CHA>
```

A location needs a network: `JAGI.00` is read as network `JAGI`, station `00`, and is rejected.

Codes are uppercase A-Z or 0-9: network 1-2, station 1-5, location 0-2, channel 3 characters.

---

## Validation errors

The whole configuration is rejected, and `wincrust` does not start, when any of these occur. The message names the Receiver, file, or Channel ID.

- `needs either port or mq2raw`, or both set.
- `bind applies to port, not to mq2raw`.
- `port must be 1-65535`, `port N is already used by receiver 'x'`.
- `name is used by more than one receiver`, or an empty name.
- `max_wait_secs must be 0-60`.
- `maps must list at least one file`.
- `tz_offset: ...` for an unknown zone.
- Map errors: missing file, `not a regular file`, `map has no channels`, a bad Channel ID, `duplicate`, `no network in the map and default_network is not set`, an invalid code, or `stream ... is already mapped`.
- `mq2raw.*`: empty `host`, `port must be 1-65535`, invalid `topic`, `qos must be 0, 1 or 2`, empty `client_id`, `password needs mq2raw.username`, an unreadable CA or certificate file, `cert_file and key_file must be set together`, `cert_file needs mq2raw.ca_file`.
