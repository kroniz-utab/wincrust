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
  -v "$PWD/..":/src -w "/src/$(basename "$PWD")" \
  rust:1-alpine cargo build --release --locked --target x86_64-unknown-linux-musl
scripts/package.sh target/x86_64-unknown-linux-musl/release/wincrust
```

`dist/` berisi arsip dan katalog yang memuat sha256-nya, jadi keduanya selalu satu paket dan tidak di-commit. Untuk server lain, salin seluruh `dist/` ke sana, lalu jalankan `marketplace add` dan `plugin install` dengan path folder itu.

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
# bind = "192.168.1.10"         # opsional, default semua interface
tz_offset = "JST"               # opsional, default "UTC"
```

`default_network` dipakai untuk baris map yang tidak menulis network; network yang ditulis di map selalu menang. `bind` membatasi Receiver ke satu alamat, sehingga paket yang dikirim ke alamat lain pada port yang sama tidak diterima. `tz_offset` adalah zona waktu stempel WIN dari pengirim: data yang dikirim dalam JST disimpan pada waktu UTC yang benar.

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

Perubahan `wincrust.toml` atau map berlaku setelah `crustcomp stop wincrust` lalu `crustcomp start wincrust`. `crustcomp reload wincrust` tidak menerapkan apa pun; log hanya mengingatkan bahwa restart diperlukan.

Tanpa `[[receivers]]`, wincrust tetap berjalan dan log memuat `idle`. Sebaliknya, konfigurasi atau map yang salah, atau port UDP yang sudah dipakai, membuat wincrust gagal start tanpa menjalankan satu Receiver pun. Alasannya ada di log.

## Operasi

Log memuat ringkasan tiap Receiver setiap 60 detik dan sekali lagi saat berhenti. Kecuali `buffered`, semua angka dihitung sejak wincrust start:

| Kolom | Arti |
|---|---|
| `packets` | Paket UDP yang diterima |
| `records_sent` | Record yang sudah ditulis ke FIFO |
| `buffered` | Record yang saat ini menunggu `seedcrust` |
| `dropped` | Record baru yang terbuang karena buffer penuh |
| `unmapped` | Blok data dari Channel ID yang tidak ada di map |
| `late` | Data yang datang terlalu terlambat untuk dipakai |
| `duplicate` | Data yang diterima lebih dari sekali |
| `errors` | Paket yang tidak bisa dibaca sebagai WIN, atau data yang gagal dikemas menjadi miniSEED |
| `seedcrust` | `connected`, atau `waiting` jika FIFO belum ada pembacanya |

Peringatan yang perlu ditindaklanjuti:

- **`has no reader`**: jalankan `seedcrust`, lalu pastikan `fifo_path` di `seedcrust.toml` menunjuk ke file yang sama dengan `fifo_path` wincrust.
- **`seedcrust stopped reading`**: `seedcrust` berhenti. Record ditahan di memori dan dikirim setelah `seedcrust` kembali. Isi buffer hilang jika wincrust ikut mati.
- **`buffer_records full`**: data baru sedang terbuang. Hidupkan kembali `seedcrust`, atau naikkan `buffer_records` jika gangguan seperti ini sering lama.
- **`lost=N`**: saat wincrust berhenti, `N` record belum terkirim dalam 10 detik dan hilang. Agar tidak terulang, pastikan `seedcrust` berjalan sebelum menghentikan wincrust.

Jika sebuah Receiver gagal, wincrust berhenti dengan error dan Supervisor menyalakannya lagi.

## Pengembangan

Repo `crustcomp`, `seedcrust`, dan `win2sc` harus ada di folder induk yang sama. Test end-to-end memakai binary debug dari `crustcomp` dan `seedcrust`.

```bash
cargo test
```
