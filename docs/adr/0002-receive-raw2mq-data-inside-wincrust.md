---
status: accepted
---

# Receive `raw2mq` data inside `wincrust`

Some networks send WIN data through an MQTT broker with `raw2mq`. A Receiver takes it with an `mq2raw` table in place of `port`, and `wincrust` subscribes to the broker itself. Each message is one WIN1 second block, `[BCD time][channel blocks]`, which `win2sl-codec` already decodes, so Channel Maps, reordering, miniSEED packing and the Ingest FIFO are shared with UDP.

The engine gets messages through `IngestEngine::spawn_with_payloads` in `win2sl-ingest`, a channel in place of its UDP socket. This needs a `win2sc` that has that function.

## Considered Options

- **Configuration only**, running the C `mq2raw` and a sender such as `send_raw` next to `wincrust`: works today, but needs the WIN package, shared memory and two more processes on every server.
- **A separate Plugin**: rejected. It would repeat the configuration, the FIFO delivery and the loss reporting, and differ only in where bytes come from.
- **Sending each message to the engine's UDP socket over loopback**: rejected. The kernel drops datagrams when a reconnect delivers a burst, and a datagram cannot hold a merged second above 64 KiB.

## Consequences

- MQTT messages have no packet numbers, so gaps cannot be detected or requested again. With `client_id` and QoS 1 the broker keeps messages while `wincrust` is away.
- `rumqttc` is a new dependency. It is pure Rust and uses the `rustls` and `ring` already in the tree.
