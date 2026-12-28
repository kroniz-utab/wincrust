# Provenance

AI tools were used to write this project. Upstream source was read during development, including ERI WIN_pkg (GPL-2.0). This is not a clean-room implementation. Licence notices for linked code are in [NOTICE](NOTICE).

Relationship is one of: **own work**, **adapted** (includes copied or translated), **interface facts only** (names, formats, layouts), **reference read** (the source was read while the code was written).

| Area | Source and version | Source licence | Relationship | Status |
| :--- | :--- | :--- | :--- | :--- |
| `src`, `scripts`, `tests`, `examples` | this project | Apache-2.0 | own work | No adaptation recorded |
| `src/mq2raw.rs`: option names and defaults | ERI WIN_pkg 3.0.17 `mq2raw` | GPL-2.0 | interface facts only | No adaptation recorded |
| Monitor packet detection and resend tracking, linked from `win2sl-codec` | ERI WIN_pkg 3.0.17, see [win2sl](https://github.com/kroniz-utab/win2sl/blob/development/PROVENANCE.md) | GPL-2.0 | reference read | Independent rewrite planned before the first release |
| Other linked SDK crates | [seedcrust-sdk](https://github.com/kroniz-utab/seedcrust-sdk/blob/development/PROVENANCE.md), [crustcomp-sdk](https://github.com/kroniz-utab/crustcomp-sdk/blob/development/PROVENANCE.md) | see there | unmodified dependencies | Attributions in NOTICE |
| Other crates | crates.io, per `Cargo.lock` | permissive | unmodified dependencies | Checked by `cargo deny check licenses` |
