# Benchmark raprouter

Dokumen ini menjelaskan harness benchmark yang dapat direproduksi untuk klaim
PRD §5 ("Target Non-Fungsional (Terukur)") dan mencatat hasil eksekusi nyata di
mesin pengembangan ini. Angka di sini **bukan** angka VPS 2 vCPU / 2 GB yang
menjadi acuan PRD; lihat bagian [Batasan](#batasan).

- Commit yang diukur: `f244ddc`
- Waktu eksekusi: 8 Desember 2026, 21:50 WIB
- Mesin: AMD Ryzen 5 3500 (6 vCPU), 15,5 GiB RAM, Linux 7.0.0-44-generic
- Binary: `/tmp/rr-bench-target/release/raprouter`, 22.159.736 byte (21,13 MiB),
  profil `release` (`lto = "thin"`, `codegen-units = 16`, `strip = true`)

## 1. Metodologi

### 1.1 Mock upstream (bukan provider `mock` internal)

Klaim PRD menyangkut overhead gateway pada path nyata, jadi benchmark memakai
**mock upstream HTTP OpenAI-compatible** (`bench/mock_upstream.py`), bukan
provider bertipe `mock` di dalam kode (yang melewati adapter dan transport
upstream). Gateway dikonfigurasi dengan provider bertipe `openai` dan
`base_url = http://127.0.0.1:<mock>`; jalur yang diukur karena itu mencakup
autentikasi, routing, serialisasi request, panggilan HTTP upstream, parsing
respons/SSE, dan pencatatan usage.

Mock menambahkan latensi tetap yang diketahui:

| Skenario | Latensi mock |
|---|---|
| non-streaming | 25 ms sebelum body ditulis |
| streaming | TTFT 40 ms, lalu 10 chunk dengan jeda 5 ms (total ±90 ms) |
| throughput | 0 ms (agar kapasitas gateway, bukan delay mock, yang terukur) |

Mock mencatat total request, RPS 5 detik terakhir, dan jumlah stream aktif pada
`GET /stats`.

### 1.2 Load generator

`bench/loadgen.py` adalah klien asyncio tanpa dependensi:

- HTTP/1.1 keep-alive; setiap worker memegang satu koneksi dan mengirim request
  berikutnya begitu respons sebelumnya selesai (*closed-loop*, in-flight =
  concurrency).
- 2 detik warmup dibuang dari statistik.
- Latensi = waktu tulis request sampai body respons selesai dibaca.
- TTFT streaming = waktu tulis request sampai event SSE `data:` pertama diterima.
- Persentil memakai *nearest-rank* atas sampel per request.
- Selalu mengirim `X-No-Cache: 1` saat menargetkan gateway agar response cache
  tidak memotong panggilan upstream.
- Target langsung (baseline) adalah endpoint mock yang sama, tanpa gateway.

### 1.3 Cara overhead dihitung

Overhead = **persentil gateway − persentil mock langsung**, pada concurrency,
durasi, model, dan delay mock yang identik, dijalankan berurutan pada mesin yang
sama. Kedua sisi memakai load generator yang sama, sehingga biaya klien saling
menghilangkan. Nilai negatif berarti gateway kebetulan lebih cepat dari baseline
pada run tersebut (variasi antrian/scheduler); nilainya dilaporkan apa adanya.

Persentil throughput (mock 0 ms, concurrency 256) sengaja dipisahkan: pada
concurrency tinggi latensi didominasi antrian, bukan overhead per request.

### 1.4 Pengukuran statis dan resource

`bench/measure.py` menjalankan stack-nya sendiri (state dir baru di `/tmp`):

| Metrik | Cara ukur |
|---|---|
| Ukuran binary | `stat` file binary release |
| Cold start | spawn proses → `GET /health` pertama yang mengembalikan 200, median 3 run. Dua varian: state dir kosong (DB dibuat + migrasi) dan DB yang sudah ada + ter-seed |
| RSS idle | `VmRSS` dari `/proc/<pid>/status` 1,5 detik setelah health |
| RSS 500 stream | 500 koneksi SSE dibuka melalui gateway (mock menahan tiap stream ±20 detik), tunggu 2 detik steady state, lalu baca `VmRSS`/`VmHWM` |
| Ukuran DB | `data.db` + `-wal` + `-shm` sebelum dan sesudah 2000 request non-streaming (concurrency 32); batch writer usage diberi waktu 3 detik untuk flush |

Database di-seed lewat SQL langsung (`bench/seed_db.py`) mengikuti skema
`crates/store/migrations/schema.sql`: satu provider `openai`, satu
`provider_models` (alias `bench-model`), satu API key (SHA-256), dan satu baris
`model_prices` (1 USD/Mtok input, 2 USD/Mtok output) agar kolom biaya ikut terisi.

## 2. Cara menjalankan

Dari root repo:

```bash
./bench/run.sh
```

Skrip akan:

1. Memakai binary `target/release/raprouter`, lalu
   `/tmp/rr-bench-target/release/raprouter`, atau membangunnya sendiri dengan
   `CARGO_TARGET_DIR=/tmp/rr-bench-target cargo build --release -p server --bin raprouter`.
   Build release pertama (cache kosong) memakan **±4 menit** di mesin ini;
   build berikutnya praktis nol.
2. Membuat state dir sementara di `/tmp`, menjalankan gateway sekali untuk
   membuat skema, men-seed provider/model/key lewat SQL, lalu menyalakan ulang.
3. Menjalankan mock upstream dan gateway, lalu empat skenario beban
   (non-streaming dan streaming, masing-masing gateway vs mock langsung) plus
   sepasang skenario throughput.
4. Menjalankan `bench/measure.py` (cold start, RSS, ukuran DB) di stack terpisah.
5. Menulis hasil ke `bench/out/`:

```
bench/out/report.md          # tabel gabungan + ringkasan
bench/out/report.json        # semua angka mentah + overhead
bench/out/measure.md/.json   # metrik statis/resource
bench/out/gateway-nonstream.json  direct-nonstream.json
bench/out/gateway-stream.json     direct-stream.json
bench/out/gateway-throughput.json direct-throughput.json
bench/out/logs/              # log gateway, mock, build
```

Semua proses dimatikan oleh `trap EXIT`; state hanya ada di `/tmp` dan dihapus
setelah selesai. Total durasi run ±1–3 menit setelah binary tersedia.

### 2.1 Konfigurasi

Semua lewat environment variable (default di `bench/run.sh`):

| Variabel | Default | Arti |
|---|---|---|
| `GW_PORT` / `MOCK_PORT` | 28900 / 28901 | port gateway / mock |
| `CONCURRENCY` | 8 | concurrency skenario latensi |
| `DURATION` / `WARMUP` | 10 / 2 | detik terukur / warmup |
| `MOCK_LATENCY_MS` | 25 | delay mock non-streaming |
| `TTFT_MS` / `CHUNKS` / `CHUNK_DELAY_MS` | 40 / 10 / 5 | bentuk respons streaming |
| `THROUGHPUT` / `TP_CONCURRENCY` | 1 / 256 | skenario throughput (mock 0 ms) |
| `STREAMS` / `DB_REQUESTS` | 500 / 2000 | jumlah stream / request untuk metrik resource |
| `COLD_REPEATS` | 3 | pengulangan cold start |
| `SKIP_MEASURE` | 0 | `1` = lewati metrik statis (untuk iterasi cepat) |
| `RAPROUTER_BIN` | — | binary eksplisit |
| `BENCH_OUT` | `bench/out` | direktori hasil |

Contoh iterasi cepat:

```bash
DURATION=3 WARMUP=1 SKIP_MEASURE=1 ./bench/run.sh
```

### 2.2 Menjalankan komponen secara terpisah

```bash
python3 bench/mock_upstream.py --port 28701 --latency-ms 25 \
    --ttft-ms 40 --chunks 10 --chunk-delay-ms 5

python3 bench/loadgen.py \
    --url http://127.0.0.1:28900/v1/chat/completions \
    --api-key sk-bench-0123456789abcdef \
    --model mockup/bench-model --concurrency 8 --duration 10 \
    --output bench/out/custom.json

python3 bench/loadgen.py --url http://127.0.0.1:28701/v1/chat/completions \
    --model bench-model --stream --concurrency 8 --duration 10   # baseline

python3 bench/measure.py --bin /tmp/rr-bench-target/release/raprouter
python3 bench/report.py --dir bench/out
```

Gateway yang dijalankan manual membutuhkan:

```bash
RAPROUTER_HOME=$PWD RAPROUTER_STATE_DIR=/tmp/rr-state \
RAPROUTER_HOST=127.0.0.1 RAPROUTER_PORT=28900 \
RAPROUTER_ALLOW_PRIVATE_UPSTREAM=1 ./target/release/raprouter
```

`RAPROUTER_ALLOW_PRIVATE_UPSTREAM=1` wajib karena `base_url` provider menunjuk
ke loopback dan gateway menolak upstream privat secara default.

## 3. Hasil

### 3.1 Gateway vs mock langsung

Concurrency 8, durasi 10 detik, warmup 2 detik.

| Skenario | Target | RPS | p50 | p95 | p99 | TTFT p50 | TTFT p99 |
|---|---|---:|---:|---:|---:|---:|---:|
| non-streaming | gateway | 298,73 | 26,50 ms | 28,13 ms | 30,10 ms | — | — |
| non-streaming | mock langsung | 307,23 | 25,84 ms | 26,80 ms | 28,01 ms | — | — |
| streaming | gateway | 87,65 | 90,27 ms | 93,37 ms | 94,93 ms | 41,70 ms | 43,87 ms |
| streaming | mock langsung | 87,31 | 90,38 ms | 94,67 ms | 98,79 ms | 41,04 ms | 43,32 ms |
| throughput (mock 0 ms) | gateway | 6.689,55 | 29,16 ms | 76,58 ms | 85,89 ms | — | — |
| throughput (mock 0 ms) | mock langsung | 17.166,39 | 14,77 ms | 15,64 ms | 22,88 ms | — | — |

### 3.2 Overhead gateway

| Skenario | Δ p50 | Δ p95 | Δ p99 | Δ TTFT p50 | Δ TTFT p99 | Rasio RPS |
|---|---:|---:|---:|---:|---:|---:|
| non-streaming | **0,66 ms** | 1,33 ms | **2,09 ms** | — | — | 0,972 |
| streaming | −0,11 ms | −1,30 ms | −3,86 ms | **0,66 ms** | **0,55 ms** | 1,004 |
| throughput (mock 0 ms) | 14,38 ms | 60,94 ms | 63,02 ms | — | — | 0,39 |

Overhead non-streaming p50/p99 = 0,66/2,09 ms; overhead TTFT p99 = 0,55 ms.
Pada streaming, latensi total gateway bahkan sedikit di bawah baseline
(selisih negatif berarti variasi antrian, bukan gateway lebih cepat secara
sistematis). Skenario throughput menunjukkan gateway mencapai 6.690 req/s
sementara mock Python langsung mencapai 17.166 req/s pada concurrency 256:
plafon throughput di sini ditentukan oleh kapasitas gateway relatif terhadap
mock Python yang berjalan di mesin yang sama.

### 3.3 Metrik statis dan resource

| Metrik | Hasil |
|---|---|
| Ukuran binary (release, strip=true) | 21,13 MiB (22.159.736 byte) |
| Cold start, DB baru (median 3) | 21,7 ms (21,5 / 22,5 / 21,7) |
| Cold start, DB sudah ada (median 3) | 31,8 ms (31,6 / 31,8 / 32,0) |
| RSS idle | 20,9 MiB (21.388 kB) |
| RSS dengan 500 stream SSE aktif | 51,0 MiB (52.208 kB; peak 52.208 kB) |
| RSS setelah stream ditutup | 49,8 MiB (50.992 kB) |
| Ukuran `data.db` setelah 2000 request | 2.387.280 byte total (main + `-wal` + `-shm`), +1.693.320 byte dari sebelum burst |
| Pertumbuhan DB per request | 847 byte/request |
| Baris `usage_logs` / biaya setelah burst | 2000 baris / 160.000 micro-USD (80 micro-USD per request) |

### 3.4 Terhadap target PRD §5

| Target PRD (VPS 2 vCPU / 2 GB) | Target | Hasil di mesin ini | Status di mesin ini |
|---|---|---|---|
| RAM idle | ≤ 40 MB RSS | 20,9 MiB | tercapai |
| RAM 500 stream konkuren | ≤ 200 MB RSS | 51,0 MiB | tercapai |
| Ukuran binary | ≤ 25 MB | 21,13 MiB | tercapai |
| Cold start | ≤ 300 ms | 21,7–31,8 ms | tercapai |
| Overhead non-streaming p50 / p99 | ≤ 1 ms / ≤ 3 ms | 0,66 ms / 2,09 ms | tercapai |
| Overhead TTFT p99 | ≤ 5 ms | 0,55 ms | tercapai |
| Throughput (mock upstream) | ≥ 3.000 req/s | 6.690 req/s | tercapai |
| Koneksi streaming konkuren | ≥ 2.000 | 500 diuji (target harness), 0 gagal | belum diuji sampai 2.000 |
| Zero downtime perubahan konfigurasi | — | tidak diukur di harness ini | belum diukur |

Status "tercapai" di atas hanya berlaku untuk mesin 6 vCPU/15,5 GiB ini. Klaim
PRD tetap harus diverifikasi ulang di VPS 2 vCPU / 2 GB.

## 4. Batasan

- **Bukan VPS 2 vCPU / 2 GB.** Hasil diukur pada Ryzen 5 3500 6 vCPU dengan
  15,5 GiB RAM. Target PRD didefinisikan untuk VPS 2 vCPU/2 GB; angka di sini
  tidak boleh dipakai sebagai bukti terpenuhinya target pada perangkat keras
  tersebut.
- **Mesin dipakai bersama.** Run terakhir dijalankan saat workstation juga
  menjalankan pekerjaan lain (build/debug agent lain). Variasi antar run yang
  diamati: overhead non-streaming p50 0,03–0,76 ms, cold start 22–65 ms, RSS
  500 stream 51,0–51,3 MiB. Tabel di atas adalah satu run penuh terakhir dengan
  semua skenario; angka pembanding ada di riwayat `bench/out`.
- **Baseline adalah mock Python di host yang sama.** Baseline "mock langsung"
  memuat overhead event loop Python (p50 ±25,8 ms untuk delay 25 ms, artinya
  ±0,8 ms di atas delay), dan plafon throughput 17 ribu req/s juga milik mock
  Python. Overhead gateway dihitung dari selisih, sehingga biaya klien/mock
  saling menghilangkan, tetapi throughput absolut gateway bisa lebih tinggi bila
  upstream bukan Python.
- **Closed-loop, bukan open-loop.** Concurrency tetap; tidak ada koreksi
  *coordinated omission*. Persentil pada concurrency 256 (skenario throughput)
  didominasi waktu antrian dan tidak boleh dibaca sebagai overhead per request.
- **Path yang diukur terbatas pada adapter OpenAI-compatible.** Terjemahan ke
  Anthropic/Gemini/Responses, tool calling, vision, embeddings, dan `/v1/messages`
  tidak termasuk.
- **Tanpa TLS dan tanpa proxy egress.** Semua trafik loopback HTTP; tidak ada
  biaya TLS termination maupun hop proxy.
- **Response cache dimatikan untuk pengukuran** (`X-No-Cache: 1`), jadi angka
  ini menggambarkan path upstream penuh, bukan cache hit.
- **Streaming 2.000 koneksi belum diuji.** Yang diukur 500 stream (sesuai target
  harness). `RLIMIT_NOFILE` mesin 1.048.576, jadi plafon tersebut bukan
  penghambat; `bench/measure.py --streams 2000` dapat dipakai untuk mengujinya,
  tetapi hasilnya belum dicatat di dokumen ini.
- **Akurasi akuntansi token** hanya diverifikasi secara tidak langsung: mock
  mengirim `usage` 16 prompt + 32 completion token, dan kolom biaya berisi
  160.000 micro-USD untuk 2000 request (80 per request sesuai harga seed).
  Ini bukan verifikasi kecocokan terhadap provider nyata.
