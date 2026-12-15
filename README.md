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

Perubahan `wincrust.toml` atau map berlaku setelah `crustcomp stop wincrust` lalu `crustcomp start wincrust`. Konfigurasi atau map yang salah membuat wincrust gagal start, dan alasannya ada di log.

## Operasi

- Log memuat ringkasan tiap Receiver setiap 60 detik dan sekali lagi saat berhenti: `packets`, `records_sent` (record yang sudah ditulis ke FIFO), `buffered` (record yang masih menunggu), `dropped` (record baru yang dibuang karena buffer penuh), `unmapped`, `late` (detik yang terlalu tua atau terlalu jauh di masa depan), `duplicate`, `errors` (datagram atau blok yang tidak bisa diurai), dan `seedcrust=connected|waiting`.
- `... has no reader ... Check that seedcrust is running ... [[drivers.mseedfifo]]`: tidak ada yang membaca FIFO. Jalankan `seedcrust` dan pastikan `fifo_path` di `etc/plugins/seedcrust.toml` sama dengan `fifo_path` di sini.
- `seedcrust stopped reading (...); buffering`: pembaca FIFO menutup koneksi. Record ditahan di memori sampai `buffer_records` per Receiver. Setelah pembaca kembali, record yang tertahan dikirim lagi.
- `buffer_records full; dropping new records`: buffer penuh, jadi data baru terbuang, tetapi wincrust tetap membaca UDP. Naikkan `buffer_records` bila ini sering terjadi; peringatan ini muncul lagi setelah buffer sempat kosong dan penuh lagi.
- Saat berhenti, wincrust menghentikan Receiver, menguras buffer ke FIFO, mencatat ringkasan terakhir, lalu memberi peringatan `... did not take all buffered records before shutdown; lost=N` bila buffer belum habis dalam 10 detik; jumlah `N` sama dengan `buffered` di ringkasan. `stop_grace_timeout_secs` di `[supervisor]` harus lebih besar dari 10 detik agar Supervisor tidak mematikan wincrust paksa di tengah pengurasan.
- Jika wincrust berhenti sendiri (Receiver gagal atau panic), Supervisor menyalakannya lagi; log mencatat `exited with status ...; restarting in ...ms`. Isi buffer yang belum terkirim hilang bersama proses lama.

## Pengembangan

Repo `crustcomp`, `seedcrust`, dan `win2sc` harus ada di folder induk yang sama. Test end-to-end memakai binary debug dari `crustcomp` dan `seedcrust`.

```bash
cargo test
```
