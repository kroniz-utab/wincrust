# Footprint dependensi Wincrust

`Cargo.lock` mencatat 239 paket dari crates.io untuk semua target, termasuk dependensi transitif, build, dan test. `wincrust` adalah satu-satunya paket lokal. Build dari checkout mandiri memakai `cargo build --release --locked`.

| Kebutuhan | Paket crates.io yang terkunci | Repo untuk tiket upstream |
| --- | --- | --- |
| Konfigurasi, logging, dan siklus hidup Plugin | [crustcomp-sdk 0.3.0](https://crates.io/crates/crustcomp-sdk/0.3.0), termasuk `crust-logging` 0.1.2 | [crustcomp-sdk Issues](https://github.com/kroniz-utab/crustcomp-sdk/issues) |
| Decoder WIN/WIN32, UDP, ingest payload MQTT, dan pengemasan miniSEED | [win2sl-codec 0.1.1](https://crates.io/crates/win2sl-codec/0.1.1) dan [win2sl-ingest 0.1.2](https://crates.io/crates/win2sl-ingest/0.1.2) | [win2sl Issues](https://github.com/kroniz-utab/win2sl/issues) |
| Tipe dan decoder miniSEED untuk test | [seedcrust-seismic 0.1.4](https://crates.io/crates/seedcrust-seismic/0.1.4). Test dan ingest berbagi `crust-mseed` 0.1.4. | [seedcrust-sdk Issues](https://github.com/kroniz-utab/seedcrust-sdk/issues) |

`rumqttc`, `serde`, `socket2`, `tokio`, dan `toml` menjadi dependensi langsung untuk runtime (`toml` sudah ikut lewat `crust-config`). `tempfile` dipakai oleh test. `seedcrust` tetap menjadi dependensi Plugin saat instalasi di CrustComP.

## Pelaporan bug crate

Jika reproduksi dengan versi di `Cargo.lock` menunjukkan bug di crate upstream, buat tiket GitHub terlebih dahulu di repo yang memiliki crate tersebut. Catat nama crate, versi, langkah reproduksi minimal, dan hasil aktual serta hasil yang diharapkan. Tautkan tiket upstream dari pekerjaan Wincrust yang terkait, lalu perbarui dependensi setelah perbaikannya terbit di crates.io.

```bash
cargo tree --locked --target all --edges normal,build,dev
cargo metadata --locked --format-version 1
```
