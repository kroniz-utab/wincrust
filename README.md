# wincrust

CrustComP Plugin yang menerima telemetri WIN real-time lewat UDP dan meneruskannya ke `seedcrust`. Stasiun WIN lalu tersedia lewat SeedLink, `crustarc`, `crust-watcher`, dan `crust-fdsnws` seperti stasiun lain.

## Pemasangan

`seedcrust` harus sudah terpasang. Tanpa itu, install ditolak dengan pesan `missing required dependency 'seedcrust'`.

```bash
scripts/package.sh                      # membuat dist/wincrust-<versi>.tar.zst dan dist/marketplace.toml
crustcomp marketplace add wincrust "$PWD/dist"
crustcomp plugin install wincrust@wincrust
```

Binary hasil build lokal membutuhkan glibc yang setara atau lebih baru dari mesin build. Untuk server lama, buat binary statis (musl) lewat Docker, lalu kemas:

```bash
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo \
  -v "$PWD/..":/src -w /src/wincrust \
  rust:1-alpine cargo build --release --locked --target x86_64-unknown-linux-musl
scripts/package.sh target/x86_64-unknown-linux-musl/release/wincrust
```

`dist/` diabaikan git, jadi `marketplace.toml` hasil skrip tidak pernah di-commit: katalog dan arsip yang dirujuknya (beserta sha256-nya) harus selalu satu paket. Buat ulang keduanya dengan `scripts/package.sh` di mesin tujuan, lalu daftarkan `dist/` seperti di atas.


## Konfigurasi

**1. `etc/plugins/wincrust.toml`**

```toml
default_network = "IA"          # dipakai jika network tidak ditulis di map

[[receivers]]
name = "network-a"
port = 18001
maps = ["etc/wincrust/a.map", "etc/wincrust/a-extra.map"]

[[receivers]]
name = "network-b"
port = 18002
maps = ["etc/wincrust/b.map"]
tz_offset = "JST"               # opsional, default "UTC"
```

Channel ID harus unik di dalam satu Receiver, tetapi boleh dipakai lagi di Receiver lain. Jaringan yang Channel ID-nya bentrok harus dikirim ke port berbeda. Opsi lain ada di [defaults.toml](defaults.toml).

**2. Channel Map**, formatnya sama dengan `win2sl.map`. Lihat [examples/wincrust.map](examples/wincrust.map).

**3. `etc/plugins/seedcrust.toml`**: tambahkan blok ini. Path harus absolut dan menunjuk file yang sama dengan `fifo_path` wincrust (default `$CRUSTCOMP_ROOT/var/run/wincrust.fifo`).

```toml
[[drivers.mseedfifo]]
name = "wincrust"
fifo_path = "/home/USER/.crustcomp/var/run/wincrust.fifo"
```

**4. Jalankan**

Jika `seedcrust` sudah berjalan, muat ulang agar Driver `mseedfifo` terbaca, lalu aktifkan dan jalankan wincrust:

```bash
crustcomp reload seedcrust      # me-restart semua Driver seedcrust
crustcomp enable wincrust
crustcomp start wincrust
crustcomp logs wincrust
```

Untuk cold start (belum ada Plugin yang berjalan), `reload seedcrust` dan `start wincrust` saja akan gagal karena `seedcrust` belum berjalan. Aktifkan dan jalankan keduanya sekaligus:

```bash
crustcomp enable seedcrust wincrust
crustcomp start seedcrust wincrust
crustcomp logs wincrust
```

Perubahan `wincrust.toml` atau map berlaku setelah `crustcomp stop wincrust` lalu `crustcomp start wincrust`. Konfigurasi atau map yang salah membuat wincrust gagal start, dan alasannya ada di log.

## Operasi

- Log memuat ringkasan tiap Receiver setiap 60 detik. `unmapped` adalah jumlah blok data dari Channel ID yang tidak ada di map.
- Selama `seedcrust` mati, record ditahan di memori sampai `buffer_records` per Receiver. Jika penuh, data baru terbuang. Isi buffer hilang jika wincrust ikut mati.

## Pengembangan

Repo `crustcomp`, `seedcrust`, dan `win2sc` harus ada di folder induk yang sama. Test end-to-end memakai binary debug dari `crustcomp` dan `seedcrust`.

```bash
cargo test
```
