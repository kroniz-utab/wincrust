# wincrust

CrustComP Plugin yang menerima telemetri WIN real-time lewat UDP atau MQTT dan meneruskannya ke `seedcrust`. Stasiun WIN lalu tersedia lewat SeedLink, `crustarc`, `crust-watcher`, dan `crust-fdsnws` seperti stasiun lain.

## Pemasangan

`seedcrust` harus sudah terpasang. Tanpa itu, install ditolak dengan pesan `missing required dependency 'seedcrust'`.

Pasang CrustComP dan `seedcrust`, lalu `wincrust`, dari release terbaru:

```bash
curl -fsSL https://raw.githubusercontent.com/kroniz-utab/crustcomp/stable/install.sh | bash
crustcomp plugin install seedcrust
crustcomp plugin install wincrust
crustcomp plugin upgrade wincrust   # nanti, untuk versi baru
```

Keduanya berasal dari katalog resmi yang didaftarkan oleh `crustcomp init`. Alternatifnya, daftarkan Marketplace milik repo ini: `crustcomp marketplace add wincrust https://github.com/kroniz-utab/wincrust/releases/latest/download` (atau `.../releases/download/v0.1.0` untuk mengunci satu tag).

### Build dari source (untuk developer)

`marketplace.toml` dan arsipnya harus berada di folder biasa yang sama: checkout git dibaca sebagai Marketplace Git yang hanya meng-clone file ter-commit, sedangkan `dist/` di-ignore. Karena itu kemas dulu, lalu salin katalog dan arsipnya ke folder biasa:

```bash
scripts/package.sh                      # membuat dist/wincrust-<versi>.tar.zst dan memperbarui marketplace.toml
mkdir -p /tmp/wincrust-marketplace && cp marketplace.toml /tmp/wincrust-marketplace/ && cp -r dist /tmp/wincrust-marketplace/dist
crustcomp marketplace add wincrust /tmp/wincrust-marketplace
crustcomp plugin install wincrust@wincrust
```

Binary hasil build lokal membutuhkan glibc yang setara atau lebih baru dari mesin build. Untuk server lama, buat binary statis (musl) lewat Docker, lalu kemas:

```bash
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/tmp/cargo \
  -v "$PWD":/src -w /src \
  rust:1-alpine sh -ec 'cargo build --release --locked --target x86_64-unknown-linux-musl
    cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" target/x86_64-unknown-linux-musl/release/'
scripts/package.sh --target x86_64-unknown-linux-musl \
  --rust-copyright target/x86_64-unknown-linux-musl/release/COPYRIGHT-library.html \
  target/x86_64-unknown-linux-musl/release/wincrust
```

Binary yang tidak di-build oleh skrip (argumen binary atau `--skip-build`) wajib disertai `--target` dan `--rust-copyright` dari build tersebut, agar teks lisensi di arsip sesuai dengan yang di-link ke binary. Skrip menolak jika binary tidak cocok dengan target.

`marketplace.toml` di root menamai arsip di `dist/` beserta sha256-nya, jadi keduanya harus dikemas dengan `scripts/package.sh` yang sama. `dist/` tidak di-commit. Untuk server lain, salin `marketplace.toml` dan `dist/` ke folder yang sama di sana, lalu jalankan `marketplace add` dan `plugin install` dengan path folder itu. Katalog untuk rilis di GitHub dibuat CI dengan `scripts/package.sh --archive-base-url https://github.com/kroniz-utab/wincrust/releases/download/<tag>`, sehingga `archive` menunjuk URL aset release, bukan `dist/`. Kedua bentuk katalog diverifikasi ulang oleh skrip terhadap `plugin.toml` dan sha256 arsip sebelum ditulis.

### Menandatangani katalog

Katalog release di GitHub **tidak ditandatangani**. Untuk Marketplace sendiri, `scripts/package.sh` bisa menandatanganinya dengan key Ed25519:

```bash
(umask 077 && openssl genpkey -algorithm ed25519 -out ~/wincrust-signing.pem)
scripts/package.sh --sign-key ~/wincrust-signing.pem
```

File ini rahasia: simpan offline (beserta cadangannya), di luar checkout, dan jangan pernah di-commit.

Baris terakhir skrip menyebut `signed` atau `UNSIGNED`. Env `WINCRUST_SIGNING_KEY` juga berisi path file key, bukan isinya. Path relatif dibaca dari root repo.

Katalog lalu memuat `public_key` dan `signature` arsip. `crustcomp` mengunci (pin) public key itu saat `marketplace add`, atau saat `marketplace update` berikutnya jika Marketplace didaftarkan sebelum ditandatangani. Setelah itu setiap rilis harus memakai key yang sama. Jika key hilang, diganti, atau lupa dipakai, `crustcomp` menolak katalog baru. Untuk key baru, setiap pengguna harus menjalankan `crustcomp marketplace remove wincrust`, lalu `marketplace add` lagi, dan `crustcomp plugin upgrade wincrust@wincrust` jika wincrust sudah terpasang.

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

Batasi setiap port UDP dengan firewall agar hanya pengirim WIN yang bisa mencapainya. WIN tidak punya login: siapa pun yang mencapai port itu bisa memasukkan data palsu atau membuat data asli sebuah channel terbuang.

Channel ID harus unik di dalam satu Receiver, tetapi boleh dipakai lagi di Receiver lain. Jaringan yang Channel ID-nya bentrok harus dikirim ke port berbeda. Opsi lain ada di [defaults.toml](defaults.toml).

Receiver juga bisa mengambil data dari broker MQTT (misalnya Mosquitto); lihat [Menerima dari MQTT](#menerima-dari-mqtt-mq2raw).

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

Broker MQTT yang belum bisa dihubungi tidak menggagalkan start: wincrust terus mencoba setiap 5 detik.

Tanpa `[[receivers]]`, wincrust tetap berjalan dan log memuat `idle`. Sebaliknya, konfigurasi atau map yang salah, atau port UDP yang sudah dipakai, membuat wincrust gagal start tanpa menjalankan satu Receiver pun. Alasannya ada di log.

## Latensi rendah

Secara default, data menunggu sekitar 5 sampai 10 detik di wincrust: untuk mengurutkan paket dan mengisi record 512 byte. Isi `max_wait_secs` di Receiver untuk membatasinya:

```toml
[[receivers]]
name = "network-a"
port = 18001
maps = ["etc/wincrust/a.map"]
max_wait_secs = 1               # 0-60
```

Setiap detik WIN dikirim paling lambat sekian detik setelah tiba, berapa pun isinya, dan sisa record diisi nol. Jika data datang menumpuk, misalnya setelah broker tersambung lagi, beberapa detik bisa digabung dalam satu record; detik yang tidak muat dibagi ke beberapa record. Nilai awal yang disarankan: `1` untuk UDP dan `0` untuk MQTT. Log saat start memuat `data waits up to 1 s` jika opsi ini terbaca; tanpa opsi ini angkanya 10.

- Detik yang datang setelah detik yang lebih baru terkirim akan dibuang dan dihitung sebagai `late`. Jika `late` terus naik, naikkan `max_wait_secs`. Nilai `0` tidak menoleransi urutan yang tertukar sama sekali.
- Volume data naik hingga sekitar 6 kali saat sinyal tenang, dan lebih sedikit saat sinyal ramai. Buffer wincrust, ring `seedcrust`, dan arsip memuat rentang waktu yang lebih pendek pada ukuran yang sama.

## Menerima dari MQTT (mq2raw)

Jika data WIN dikirim ke broker dengan `raw2mq`, wincrust menggantikan `mq2raw`: shared memory dan paket WIN tidak diperlukan di server penerima. Isi `mq2raw` sebagai pengganti `port`; map, `tz_offset`, dan `seedcrust.toml` tetap sama.

```toml
[[receivers]]
name = "network-mq"
maps = ["etc/wincrust/mq.map"]

[receivers.mq2raw]
host = "broker.example"
topic = "win/data"
```

| Opsi `mq2raw` (C) | Kunci di `[receivers.mq2raw]` | Default |
|---|---|---|
| `host` | `host` | wajib diisi |
| `-p` | `port` | 1883, atau 8883 dengan TLS |
| `-t` | `topic` | `win/data` |
| `-q` | `qos` | 0 |
| `-i` | `client_id` | dibuat oleh broker |
| `-u`, `-P` | `username`, `password` | tanpa login |
| `-s` dengan `-c` | `ca_file` (mengisinya mengaktifkan TLS) | tanpa TLS |
| `-C`, `-k` | `cert_file`, `key_file` | tanpa sertifikat klien |
| `out_key`, `shm_size`, `-a`, `-b`, `-D` | tidak diperlukan | |

- Untuk broker dengan sertifikat CA publik, isi `ca_file` dengan bundel CA sistem, misalnya `/etc/ssl/certs/ca-certificates.crt`.
- Tanpa TLS, password dikirim apa adanya lewat jaringan. Batasi juga izin baca `wincrust.toml` karena password tersimpan di sana.
- Agar data yang terbit saat wincrust mati tetap terkirim, isi `client_id`, pakai `qos = 1`, dan jalankan `raw2mq -q 1`. `client_id` harus unik di satu broker, dan jumlah pesan yang disimpan dibatasi oleh konfigurasi broker.
- Data yang hilang karena `raw2mq` terputus dari broker tidak bisa dipulihkan: `raw2mq` membuangnya.
- Jalankan `raw2mq` tanpa `-a` dan `-j`. Format ASCII dan JSON bukan WIN dan dihitung sebagai `errors`, jadi hindari topic seperti `win/#` jika pengirim juga menerbitkannya.
- `recvt` yang mengisi shared memory untuk `raw2mq` harus memakai mode biasa. Record dari `recvt -a`, `-A`, `-N`, atau `-M` bisa bukan detik WIN standar.

## Operasi

Log memuat ringkasan tiap Receiver setiap 60 detik dan sekali lagi saat berhenti. Kecuali `buffered`, semua angka dihitung sejak wincrust start:

| Kolom | Arti |
|---|---|
| `packets` | Paket UDP atau pesan MQTT yang diterima |
| `records_sent` | Record yang sudah ditulis ke FIFO |
| `buffered` | Record yang saat ini menunggu `seedcrust` |
| `dropped` | Record baru yang terbuang karena buffer penuh |
| `unmapped` | Blok data dari Channel ID yang tidak ada di map |
| `late` | Data yang datang terlalu terlambat untuk dipakai |
| `future` | Data yang dibuang karena stempel waktunya lebih dari 60 detik di depan jam server. Periksa jam pengirim, jam server, dan `tz_offset` |
| `duplicate` | Data yang diterima lebih dari sekali |
| `errors` | Paket atau pesan yang tidak bisa dibaca sebagai WIN, atau data yang gagal dikemas menjadi miniSEED |
| `seedcrust` | `connected`, atau `waiting` jika FIFO belum ada pembacanya |

Peringatan yang perlu ditindaklanjuti:

- **`has no reader`**: jalankan `seedcrust`, lalu pastikan `fifo_path` di `seedcrust.toml` menunjuk ke file yang sama dengan `fifo_path` wincrust.
- **`seedcrust stopped reading`**: `seedcrust` berhenti. Record ditahan di memori dan dikirim setelah `seedcrust` kembali. Isi buffer hilang jika wincrust ikut mati. Record yang masih berada di pipe (hingga 64 KiB, sekitar 128 record) bisa hilang walaupun sudah dihitung di `records_sent`, juga pada stop atau restart `seedcrust` yang normal, karena driver `mseedfifo` belum menguras pipe saat berhenti.
- **`no connection to mqtt://...`**: broker tidak bisa dihubungi atau menolak login; alasannya ada dalam kurung. wincrust terus mencoba, dan `subscribed to` muncul setelah berhasil.
- **`broker refused the subscription`**: user tersebut tidak diizinkan membaca topic itu. Perbaiki ACL broker, lalu restart wincrust.
- **`buffer_records full`**: data baru sedang terbuang. Hidupkan kembali `seedcrust`, atau naikkan `buffer_records` jika gangguan seperti ini sering lama.
- **`lost=N`**: saat wincrust berhenti, `N` record belum terkirim dalam 10 detik dan hilang. Agar tidak terulang, pastikan `seedcrust` berjalan sebelum menghentikan wincrust.

Jika `wincrust` dimatikan dengan `kill -9`, sekitar 10 detik data UDP per channel hilang. Jika `seedcrust` yang dimatikan dengan `kill -9`, arsip bisa memuat record ganda, tetapi tidak ada yang hilang dari arsip.

Jika sebuah Receiver gagal, wincrust berhenti dengan error dan Supervisor menyalakannya lagi.

## Rilis

Merge pull request ke `stable` menerbitkan release lewat CI. Langkah untuk maintainer: [docs/releasing.md](docs/releasing.md).

## Pengembangan

Build mengambil dependensi dari crates.io. Untuk test end-to-end, siapkan direktori paket Plugin di `../seedcrust/plugins/seedcrust` serta binary `crustcomp` dan `seedcrust`. Arahkan `CRUSTCOMP_BIN` dan `SEEDCRUST_BIN` ke binary yang ingin diuji. Test end-to-end juga memakai `openssl` dan `python3`. Secara default, test memakai `target/debug/` dari checkout masing-masing di folder induk.

```bash
cargo test --locked
```

Lihat [footprint dependensi](docs/dependency-footprint.md) untuk versi crate yang dipakai dan repo GitHub tempat melaporkan bug upstream.
