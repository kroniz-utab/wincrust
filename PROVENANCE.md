# Provenance

AI tools were used to write this project. Upstream source was read during development, including ERI WIN_pkg (GPL-2.0). This is not a clean-room implementation. Licence notices for linked code are in [NOTICE](NOTICE).

Relationship is one of: **own work**, **adapted** (includes copied or translated), **interface facts only** (names, formats, layouts), **reference read** (the source was read while the code was written).

| Area | Source and version | Source licence | Relationship | Status |
| :--- | :--- | :--- | :--- | :--- |
| `src`, `scripts`, `tests`, `examples` | this project | Apache-2.0 | own work | No adaptation recorded |
| `scripts/licenses/musl-COPYRIGHT` | musl 1.2.6 | MIT | copied | Shipped in the licence texts of a static build |
| `scripts/licenses/rumqttc-LICENSE` | [bytebeamio/rumqtt](https://github.com/bytebeamio/rumqtt) at `f1e9e8d`, the commit of `rumqttc` 0.25.1 | Apache-2.0 | copied | The published crate carries no licence file |
| `src/mq2raw.rs`: option names and defaults | ERI WIN_pkg 3.0.17 `mq2raw` | GPL-2.0 | interface facts only | No adaptation recorded |
| Monitor packet detection and resend tracking, linked from `win2sl-codec` | WIN_pkg manual pages, see [win2sl](https://github.com/kroniz-utab/win2sl/blob/development/PROVENANCE.md) | n/a | interface facts only | The locked `win2sl-codec` 0.1.1 has the rewrite from a specification, by an implementer who did not see the earlier code, which followed WIN_pkg (GPL-2.0) |
| Other linked SDK crates | [seedcrust-sdk](https://github.com/kroniz-utab/seedcrust-sdk/blob/development/PROVENANCE.md), [crustcomp-sdk](https://github.com/kroniz-utab/crustcomp-sdk/blob/development/PROVENANCE.md) | see there | unmodified dependencies | Attributions in NOTICE |
| Other crates | crates.io, per `Cargo.lock` | permissive | unmodified dependencies | Checked by `cargo deny check licenses` |
