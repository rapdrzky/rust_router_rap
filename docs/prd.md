# PRD: raprouter (Rap Router)

| | |
|---|---|
| **Versi** | 1.0.0 |
| **Tanggal** | 8 Desember 2026 |
| **Status** | Rilis 1.0; sebagian target masih aspirasi pasca-v1 |
| **Tagline** | Router AI teringan, tercepat, dan terpresisi. |

> **Status implementasi:** Dokumen ini adalah target produk, bukan kontrak implementasi satu banding satu. Source dan tes adalah sumber kebenaran. Perbedaan yang diketahui dicatat di bagian 1.1; bagian yang belum ada ditandai sebagai rencana pasca-v1.

---

## 1. Ringkasan

**raprouter** adalah AI gateway/router *self-hosted* yang menyediakan satu endpoint **OpenAI-compatible** untuk mengakses banyak provider LLM (OpenAI, Anthropic, Google Gemini, OpenRouter, dan endpoint kustom OpenAI-compatible). raprouter menangani autentikasi, routing, fallback, rate limit, budget, serta pencatatan biaya dan penggunaan secara akurat.

Seluruh sistem dikemas sebagai **satu binary Rust + satu file SQLite**, sanggup berjalan nyaman di VPS **2 vCPU / 2 GB RAM**.

### Masalah yang diselesaikan

1. Developer memakai banyak provider LLM, masing-masing dengan SDK, format, dan billing berbeda.
2. Provider bisa down atau kena rate limit; aplikasi butuh fallback otomatis tanpa mengubah kode klien.
3. Biaya LLM sulit dilacak per aplikasi, per tim, atau per API key.
4. Solusi yang ada (mis. LiteLLM berbasis Python) cenderung berat di RAM dan menambah latency.
5. Key provider tersebar di banyak aplikasi sehingga rawan bocor.

### Proposisi nilai

| Pilar | Janji | Bukti terukur (lihat §5) |
|---|---|---|
| **Teringan** | Satu binary, tanpa Node/Python/Redis/Postgres | Idle RAM ≤ 40 MB, ukuran binary ≤ 25 MB |
| **Tercepat** | Overhead gateway nyaris tak terasa | p99 overhead ≤ 3 ms (non-streaming, tanpa cache) |
| **Terpresisi** | Token, biaya, dan routing akurat serta deterministik | Biaya memakai bilangan bulat (tanpa float), kompatibilitas spec OpenAI diuji otomatis |
| **Aman** | Secure by default | Key terenkripsi, hash, audit log, tanpa penyimpanan prompt secara default |

### 1.1 Selisih implementasi yang diketahui

| Area | PRD lama | Implementasi saat ini |
|---|---|---|
| Prefix admin | `/admin/api/v1` | `/api/*` |
| Prefix key gateway | `rpr_live_...` | `rr_nokey...` dan `rr_bankey...` |
| Password admin | Argon2id | PBKDF2-HMAC-SHA256 |
| Admin multi-user, proyek, TOTP | Ada di PRD | Belum diimplementasikan; key diatur per baris `api_keys` |
| Frontend | SvelteKit + `adapter-static` | Svelte 5 + Vite, output `out/static` |
| UI di binary | `rust-embed` | Direktori static terpisah; binary tidak membawa UI |
| Cache/rate limit | `moka`, `governor` | State in-memory buatan sendiri + SQLite |
| IP klien | Hash bergaram | Plaintext di `usage_logs.client_ip` dengan retensi usage |
| CLI | `raprouter doctor` | `--health-check`, `--print-dashboard-token` |
| Data model | Nama tabel rancangan | Schema aktual: `crates/store/migrations/schema.sql` |

---

## 2. Tujuan dan Non-Tujuan

### Tujuan (v1.0)

- G1. Endpoint OpenAI-compatible penuh untuk chat completions dan models, termasuk streaming dan tool calling. Embeddings direncanakan setelah v1.
- G2. Routing berbasis alias model dengan fallback, retry, dan circuit breaker.
- G3. Multi-tenant ringan: API key dengan limit RPM/TPM, budget, dan pembatasan model.
- G4. Akuntansi token dan biaya yang akurat per request.
- G5. Dashboard admin untuk konfigurasi, analitik, dan log.
- G6. Landing page berkualitas tinggi, cepat, dan jujur.
- G7. Deploy dalam satu perintah pada VPS 2 GB.

### Non-Tujuan (v1.0)

- Bukan platform *prompt management* atau *evaluation* penuh.
- Bukan *model host*; raprouter tidak menjalankan inferensi.
- Tidak mendukung horizontal scaling/multi-node (direncanakan setelah v1, lihat §17).
- Tidak ada billing/pembayaran untuk pelanggan akhir (hanya pelacakan biaya).
- Tidak ada semantic cache berbasis embedding di v1 (hanya exact-match).

---

## 3. Target Pengguna

| Persona | Kebutuhan utama | Fitur kunci |
|---|---|---|
| **Solo developer / indie hacker** | Satu base_url, fallback, biaya terkontrol, VPS murah | Alias model, budget, deploy 1 binary |
| **Tim kecil / startup** | Pisahkan key per aplikasi/tim, lihat biaya per tim | Multi-key, limit, dashboard analitik |
| **Platform engineer** | Keamanan, observability, SLO | Metrics Prometheus, audit log, circuit breaker |
| **Reseller / komunitas** | Bagi akses ke banyak orang dengan kuota | Key dengan budget dan expiry, pembatasan model |

---

## 4. Prinsip Produk

1. **Hemat sumber daya dulu.** Setiap dependensi baru harus lolos pertanyaan: apakah menambah RAM, proses, atau kompleksitas deploy?
2. **Hot path minimalis.** Request path tidak boleh menyentuh disk secara sinkron; semua write dilakukan async.
3. **Deterministik.** Input yang sama + konfigurasi yang sama menghasilkan keputusan routing yang sama (kecuali strategi acak yang diminta eksplisit).
4. **Secure by default.** Pengaturan paling aman adalah pengaturan bawaan.
5. **Terorganisir.** Banyak fitur, tetapi setiap fitur punya tempat yang jelas (modul di kode, bagian di dashboard, bagian di dokumentasi).
6. **Jujur.** Klaim performa selalu disertai metodologi benchmark yang bisa direproduksi.

---

## 5. Target Non-Fungsional (Terukur)

Benchmark diukur pada VPS 2 vCPU / 2 GB RAM dengan upstream *mock* (latency tetap) agar overhead gateway terisolasi.

| Metrik | Target v1.0 |
|---|---|
| RAM idle | ≤ 40 MB RSS |
| RAM di bawah beban (500 stream konkuren) | ≤ 200 MB RSS |
| Ukuran binary + aset static terpisah | ≤ 25 MB |
| Cold start | ≤ 300 ms sampai siap menerima request |
| Overhead latency non-streaming | p50 ≤ 1 ms, p99 ≤ 3 ms |
| Overhead TTFT streaming | p99 ≤ 5 ms |
| Throughput | ≥ 3.000 req/s (non-streaming, mock upstream) |
| Koneksi streaming konkuren | ≥ 2.000 |
| Ketersediaan | Zero downtime untuk perubahan konfigurasi (hot reload) |
| Akurasi akuntansi token | 100% sesuai angka `usage` dari provider bila tersedia; estimasi lokal ditandai jelas |
| Dependensi runtime | Nol (selain Caddy opsional untuk TLS) |

---

## 6. Ruang Lingkup Fitur

Prioritas: **P0** = wajib MVP, **P1** = wajib v1.0, **P2** = pasca v1.0.

### 6.1 Gateway Core

| ID | Fitur | Prioritas |
|---|---|---|
| GW-01 | `POST /v1/chat/completions` (non-stream dan SSE stream) | P0 |
| GW-02 | `GET /v1/models` (daftar alias yang boleh diakses key tersebut) | P0 |
| GW-03 | `POST /v1/embeddings` | P2, belum diimplementasikan |
| GW-04 | Tool/function calling dan JSON mode diteruskan dan diterjemahkan | P1 |
| GW-05 | Input multimodal (gambar) untuk model yang mendukung | P1 |
| GW-06 | Endpoint native Anthropic `/v1/messages` (agar SDK Anthropic bisa dipakai langsung) | P2 |
| GW-07 | `X-Request-Id` di setiap response; mendukung header trace W3C `traceparent` | P0 |
| GW-08 | Pembatalan upstream saat klien disconnect | P0 |

### 6.2 Provider Adapter

| ID | Fitur | Prioritas |
|---|---|---|
| PV-01 | Adapter OpenAI | P0 |
| PV-02 | Adapter Anthropic (translate request, response, streaming, tool use) | P0 |
| PV-03 | Adapter Google Gemini | P1 |
| PV-04 | Adapter generik "OpenAI-compatible" (OpenRouter, Groq, Together, vLLM, Ollama, dll) | P0 |
| PV-05 | Multi-key per provider (rotasi dan pembagian beban) | P1 |
| PV-06 | Capability matrix per model (tools, vision, JSON mode, context window) | P1 |
| PV-07 | Adapter AWS Bedrock dan Azure OpenAI | P2 |

### 6.3 Routing dan Resiliensi

| ID | Fitur | Prioritas |
|---|---|---|
| RT-01 | Model alias → daftar target berprioritas | P0 |
| RT-02 | Fallback otomatis saat error 429/5xx/timeout (sebelum byte pertama stream) | P0 |
| RT-03 | Retry dengan exponential backoff + jitter; menghormati `Retry-After` | P0 |
| RT-04 | Circuit breaker per provider/key (closed → open → half-open) | P1 |
| RT-05 | Strategi: priority, weighted round-robin | P1 |
| RT-06 | Strategi: lowest latency (EWMA), lowest cost | P2 |
| RT-07 | Filter kandidat berdasarkan capability (mis. request berisi gambar hanya ke model vision) | P1 |
| RT-08 | Timeout bertingkat: connect, TTFT, total, idle stream | P0 |
| RT-09 | Hedged request opsional untuk alias kritis | P2 |
| RT-10 | Header `X-Raprouter-Route` di response yang menjelaskan provider mana yang dipakai dan berapa kali fallback (bisa dimatikan) | P1 |

### 6.4 Autentikasi dan Akses

| ID | Fitur | Prioritas |
|---|---|---|
| AU-01 | API key gateway (`rr_nokey...`/`rr_bankey...`), disimpan sebagai hash | P0 |
| AU-02 | Scope per key: alias model yang diizinkan, IP allowlist, expiry | P1 |
| AU-03 | Pencabutan key instan (cache invalidation) | P0 |
| AU-04 | Admin login (password PBKDF2-HMAC-SHA256) + sesi cookie aman | P0 |
| AU-05 | TOTP 2FA untuk admin | P1 |
| AU-06 | Multi-user admin dengan peran (owner, admin, viewer) | P2 |
| AU-07 | Grup/proyek: kelompokkan beberapa key dengan budget bersama | P1 |

### 6.5 Limit dan Budget

| ID | Fitur | Prioritas |
|---|---|---|
| LM-01 | Rate limit RPM per key | P0 |
| LM-02 | Rate limit TPM per key | P1 |
| LM-03 | Budget harian/bulanan per key dan per grup | P1 |
| LM-04 | Pengecekan budget sebelum request, pemotongan setelah selesai | P1 |
| LM-05 | Batas `max_tokens` dan batas ukuran request | P0 |
| LM-06 | Response header limit standar (`x-ratelimit-*`) | P1 |
| LM-07 | Notifikasi webhook saat budget mencapai 80% dan 100% | P2 |

### 6.6 Akuntansi (Presisi)

| ID | Fitur | Prioritas |
|---|---|---|
| AC-01 | Token in/out dari `usage` provider (streaming memakai `include_usage`) | P0 |
| AC-02 | Fallback estimasi token lokal bila provider tidak mengirim usage, ditandai `usage_estimated=true` | P1 |
| AC-03 | Tabel harga per model (input, output, cached input, reasoning) dengan versi dan tanggal berlaku | P1 |
| AC-04 | Biaya dihitung dalam **micro-USD (integer)**, tanpa floating point | P0 |
| AC-05 | Pencatatan biaya untuk request yang gagal di tengah stream (token parsial) | P1 |
| AC-06 | Rekonsiliasi: ekspor CSV biaya untuk dicocokkan dengan tagihan provider | P2 |

### 6.7 Observability

| ID | Fitur | Prioritas |
|---|---|---|
| OB-01 | Log terstruktur JSON (`tracing`), tanpa prompt dan completion | P0 |
| OB-02 | Metrics Prometheus `/metrics` (latency, TTFT, error rate, token, biaya, status circuit breaker) | P1 |
| OB-03 | Log request di SQLite dengan retensi otomatis | P0 |
| OB-04 | `/health` (liveness) dan `/ready` (readiness) | P0 |
| OB-05 | OpenTelemetry export (OTLP) | P2 |
| OB-06 | Penyimpanan body request/response **opt-in** per key dengan masking PII | P2 |

### 6.8 Fitur Tambahan

| ID | Fitur | Prioritas |
|---|---|---|
| EX-01 | Exact-match cache (hash prompt + parameter), TTL, hanya untuk request non-stream dan `temperature=0` secara default | P2 |
| EX-02 | Guardrail: blokir model, batasi panjang prompt, regex deny-list | P2 |
| EX-03 | Hot reload konfigurasi tanpa restart | P1 |
| EX-04 | Import/export konfigurasi (YAML/JSON) untuk GitOps | P1 |
| EX-05 | Playground di dashboard untuk mencoba alias | P2 |
| EX-06 | Backup SQLite terjadwal (`VACUUM INTO`) ke folder lokal atau S3-compatible | P2 |
| EX-07 | CLI: `raprouter serve`, `migrate`, `keys create`, `config validate`, `doctor` | P1 |

---

## 7. Arsitektur dan Tech Stack

### 7.1 Stack

| Lapisan | Pilihan | Alasan |
|---|---|---|
| Bahasa | Rust (stable) | Memori kecil, tanpa GC, latency stabil |
| HTTP server | `axum` + `tokio` + `hyper` | Streaming SSE efisien, ekosistem `tower` |
| HTTP client | `reqwest` (rustls, connection pool, HTTP/2) | Streaming body, tanpa OpenSSL |
| DB | SQLite via `sqlx` (WAL, `synchronous=NORMAL`) | Nol dependensi, cukup untuk 1 node |
| Cache | State in-memory + SQLite | Cache key, config, routing, response cache |
| Rate limit | State in-memory sharded | RPM, concurrency, kuota request/token |
| Kripto | `aes-gcm`, `pbkdf2`, `sha2`, `subtle`, `zeroize` | Enkripsi key provider, password admin, hash key, perbandingan constant-time |
| Observability | `tracing`, `metrics-exporter-prometheus` | Standar |
| Frontend | Svelte 5 + Vite + Tailwind | Output statis, tanpa Node di produksi |
| UI | Direktori `static` terpisah | Binary dan aset UI didistribusikan bersama |
| Reverse proxy | Caddy (opsional, direkomendasikan) | TLS otomatis |

### 7.2 Komponen internal

```
┌──────────────────────────────────────────────────────────┐
│                        raprouter (1 proses)              │
│                                                          │
│  ┌─────────┐  ┌──────────┐  ┌─────────┐  ┌────────────┐  │
│  │ HTTP API│→ │ Pipeline │→ │ Router  │→ │ Adapters   │──┼─→ Provider LLM
│  │ (axum)  │  │ auth,    │  │ engine  │  │ (trait)    │  │
│  └─────────┘  │ limit,   │  └─────────┘  └────────────┘  │
│       ↑       │ normalize│       ↑                       │
│  ┌─────────┐  └──────────┘  ┌─────────┐                  │
│  │Dashboard│                │ Config  │ ← hot reload     │
│  │(static) │                │ snapshot│   (cache)        │
│  └─────────┘                └─────────┘                  │
│                                                          │
│  Accounting ──mpsc──> Batch writer ──> SQLite (WAL)      │
└──────────────────────────────────────────────────────────┘
```

Keputusan arsitektur:

- **Config snapshot** disimpan di state cache in-memory; hot path membaca state tanpa query DB.
- **Satu writer SQLite** (task batch) untuk log; pembaca memakai pool terpisah.
- **Admin API dan Data API dipisahkan** lewat prefix (`/api/*` vs `/v1/*`) dengan middleware dan kredensial berbeda.
- **Adapter** memakai trait dengan tipe internal kanonik (OpenAI-shaped) sehingga menambah provider tidak menyentuh pipeline.

### 7.3 Struktur repository (monorepo)

```
raprouter/
├── crates/
│   ├── server/               # binary, wiring, CLI
│   ├── engine/                # tipe kanonik, router engine, limiter
│   ├── providers/            # adapter per provider
│   ├── store/                # sqlx, migrasi, repository
│   └── crypto/               # enkripsi, hash, key format
├── web/
│   ├── landing/              # Svelte 5 + Vite, prerender marketing/docs
│   └── dashboard/            # Svelte 5 + Vite SPA
├── bench/                    # skrip benchmark reproducible + mock upstream
├── docs/
└── static/                   # hasil build dashboard + landing
```

---

## 8. Flow Request

```
Client ── POST /v1/chat/completions ─▶
 1. Terima & validasi ukuran body, content-type
 2. Auth        : hash(API key) → cache (moka) → fallback DB; cek aktif/expiry/IP
 3. Limit       : RPM/TPM (governor) + cek sisa budget (counter in-memory)
 4. Normalize   : parse ke tipe kanonik; validasi parameter terhadap spec
 5. Resolve     : alias → kandidat target; filter capability dan akses key
 6. Select      : strategi routing → urutan percobaan
 7. Attempt loop (per kandidat):
      a. cek circuit breaker
      b. adapter translate request → provider
      c. kirim; timeout connect/TTFT
      d. gagal retriable & belum ada byte ke klien → backoff → kandidat berikut
 8. Respond     :
      - non-stream : translate balik → kirim
      - stream     : passthrough SSE, translate per chunk, hitung token
 9. Disconnect  : klien putus → drop upstream future
10. Account     : usage + biaya → mpsc channel (non-blocking)
11. Persist     : batch writer insert ke SQLite tiap 1 detik atau 200 record
```

### Aturan penting

- Retry/fallback **hanya** sebelum byte pertama dikirim ke klien. Setelah stream dimulai, kegagalan dikirim sebagai event error terstruktur.
- Error dari raprouter selalu memakai skema error OpenAI (`{"error": {"message","type","code"}}`) agar SDK klien berperilaku benar.
- Error 4xx karena kesalahan klien (400, 401, 403, 404, 422) **tidak** di-retry dan tidak memicu circuit breaker.
- Buffer stream dibatasi; klien lambat diberi *backpressure*, bukan buffering tanpa batas.
- Jika channel accounting penuh, record dijatuhkan dengan metrik `accounting_dropped_total`, tidak pernah memblokir request.

---

## 9. Model Data (SQLite)

Pragma: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`.

```
-- Rancangan awal. Schema yang berlaku ada di crates/store/migrations/schema.sql.
admin_users     (id, email, password_hash, totp_secret_enc, role, created_at)
admin_sessions  (id_hash, user_id, expires_at, ip, user_agent)

projects        (id, name, budget_micro_usd, budget_period, created_at)

api_keys        (id, project_id, name, key_prefix, key_hash, rpm, tpm,
                 budget_micro_usd, budget_period, allowed_aliases_json,
                 ip_allowlist_json, expires_at, revoked_at, last_used_at, created_at)

providers       (id, kind, name, base_url, enabled, extra_json)
provider_keys   (id, provider_id, label, enc_key, key_version, weight, enabled)

aliases         (id, name, strategy, description, enabled)
alias_targets   (id, alias_id, provider_id, upstream_model, priority, weight, enabled)

model_prices    (id, provider_id, upstream_model, input_per_mtok_micro,
                 output_per_mtok_micro, cached_input_per_mtok_micro,
                 effective_from)

request_logs    (id, ts, request_id, key_id, project_id, alias, provider_id,
                 upstream_model, status, error_code, latency_ms, ttft_ms,
                 tokens_in, tokens_out, tokens_cached, usage_estimated,
                 cost_micro_usd, attempts, stream, client_ip)

usage_rollups   (bucket_ts, key_id, alias, provider_id, requests, errors,
                 tokens_in, tokens_out, cost_micro_usd)   -- per jam

audit_logs      (id, ts, severity, category, action, outcome, key_name, client_ip, client_region, method, path, details_json)
```

Catatan:

- Id memakai **UUIDv7** (terurut waktu, ramah index).
- Index: `request_logs(key_id, ts)`, `request_logs(ts)`, `usage_rollups(bucket_ts, key_id)`.
- Dashboard membaca dari `usage_rollups` untuk grafik; `request_logs` hanya untuk viewer detail.
- Retensi: `request_logs` default 30 hari, `usage_rollups` 13 bulan, dijalankan job harian.
- IP klien disimpan plaintext di `usage_logs.client_ip` untuk audit dan geolokasi opsional; retensi mengikuti `usage_retention_days`. Ini berbeda dari rancangan hash bergaram sebelumnya.

---

## 10. Spesifikasi API

### 10.1 Data plane (kompatibel OpenAI)

| Method | Path | Keterangan |
|---|---|---|
| POST | `/v1/chat/completions` | Chat, stream dan non-stream |
| POST | `/v1/embeddings` | Belum diimplementasikan; direncanakan setelah v1 |
| GET | `/v1/models` | Alias yang boleh diakses key |
| GET | `/health` | Liveness |
| GET | `/ready` | Readiness (DB dan config termuat) |
| GET | `/metrics` | Prometheus (dilindungi token atau bind internal) |

Header khusus raprouter (opsional):

| Header | Fungsi |
|---|---|
| `X-Request-Id` | Id request (di-echo jika dikirim klien, valid ULID/UUID) |
| `X-Raprouter-Route` (response) | Provider dan jumlah attempt |
| `X-Raprouter-Cache` (response) | `hit` / `miss` |
| `X-Raprouter-Tag` (request) | Label bebas untuk segmentasi analitik |

### 10.2 Admin plane

Prefix `/api`, JSON, autentikasi sesi cookie atau admin token. Resource proyek/alias pada tabel di bawah adalah target; implementasi saat ini memakai provider, model, key, harga, footer, dan prompt library.

| Resource | Operasi |
|---|---|
| `/providers`, `/providers/{id}/keys` | CRUD, tes koneksi |
| `/aliases`, `/aliases/{id}/targets` | CRUD, reorder prioritas |
| `/keys`, `/projects` | CRUD, revoke, rotate |
| `/prices` | CRUD berversi, impor harga |
| `/analytics/summary`, `/analytics/timeseries` | Agregasi dari rollup |
| `/logs` | Pencarian dan filter, paginasi kursor |
| `/config/export`, `/config/import` | GitOps |
| `/audit` | Riwayat perubahan |

Semua endpoint admin memakai paginasi kursor, validasi ketat, dan menghasilkan spesifikasi **OpenAPI** otomatis.

---

## 11. Keamanan

### 11.1 Ancaman utama dan mitigasi

| Ancaman | Mitigasi |
|---|---|
| Kebocoran API key gateway dari DB | Hanya menyimpan SHA-256 hash + prefix; key ditampilkan **sekali** saat dibuat |
| Kebocoran key provider dari DB/backup | AES-256-GCM, nonce unik per record, `key_version` untuk rotasi master key |
| Master key bocor | Dibaca dari env atau file (`0400`), di-`zeroize` dari memori; dukungan KMS di P2 |
| Brute force / timing attack | Perbandingan constant-time, lockout dan rate limit di endpoint login |
| **SSRF** lewat `base_url` provider kustom | Validasi URL, blokir IP privat/loopback/link-local dan metadata cloud secara default (dapat di-allowlist eksplisit) |
| Request smuggling / body besar | Batas ukuran body, batas header, timeout baca |
| XSS/CSRF di dashboard | CSP ketat, cookie `HttpOnly; Secure; SameSite=Strict`, token CSRF untuk mutasi |
| Kebocoran data sensitif di log | Prompt dan completion **tidak pernah** dicatat secara default; redaksi header `Authorization` |
| Penyalahgunaan key (DoS biaya) | Rate limit, budget, `max_tokens` wajib dibatasi, IP allowlist |
| Supply chain | `cargo-deny`, `cargo-audit` di CI, dependensi dikunci (`Cargo.lock`), build reproducible |
| Eskalasi akibat bug memori | Rust safe; unsafe hanya di FFI backup SQLite |

### 11.2 Praktik wajib

- TLS minimum 1.2 (disarankan 1.3) lewat Caddy; HSTS aktif.
- Header keamanan: `Content-Security-Policy`, `X-Content-Type-Options`, `Referrer-Policy`, `Permissions-Policy`.
- Admin plane default hanya bind ke `127.0.0.1` atau path terpisah dengan IP allowlist.
- Audit log immutable (append-only) untuk semua perubahan konfigurasi dan key.
- Proses berjalan sebagai user non-root, `systemd` hardening (`NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp`).
- Rahasia tidak pernah muncul di response API admin (hanya `****` dan 4 karakter terakhir).
- Halaman `SECURITY.md` dan kebijakan pelaporan kerentanan.
- Fuzz testing pada parser request/SSE dan translator adapter.

---

## 12. Presisi

"Presisi" dalam raprouter berarti lima hal konkret:

1. **Presisi biaya.** Seluruh uang dalam *micro-USD* integer (1 USD = 1.000.000). Perhitungan memakai aritmetika bilangan bulat dengan pembulatan yang terdokumentasi. Harga berversi memakai `effective_from` sehingga biaya historis tidak berubah ketika harga diperbarui.
2. **Presisi token.** Sumber kebenaran adalah `usage` dari provider. Estimasi lokal hanya fallback dan selalu ditandai.
3. **Presisi kompatibilitas.** Suite *conformance test* menjalankan SDK resmi (OpenAI Python/JS) terhadap raprouter dan memverifikasi bentuk response, urutan chunk SSE, dan skema error.
4. **Presisi routing.** Keputusan routing dapat direproduksi; setiap request mencatat daftar kandidat, alasan pemilihan, dan alasan fallback.
5. **Presisi pengukuran.** TTFT, latency total, dan overhead gateway dipisahkan agar masalah bisa ditelusuri ke sumber yang benar (klien, gateway, atau provider).

---

## 13. Dashboard

Aplikasi SPA Svelte, disajikan dari direktori static, dengan slug seperti `/ringkasan`, `/provider`, `/kunci-api`, `/playground`, dan `/pengaturan`.

| Halaman | Isi |
|---|---|
| **Overview** | Request, error rate, p50/p95 latency, TTFT, biaya hari ini/bulan ini, status provider |
| **Providers** | Daftar provider, key, status circuit breaker, tes koneksi |
| **Aliases & Routing** | Editor alias, drag-and-drop prioritas, bobot, simulasi routing ("jika provider A down, ke mana?") |
| **API Keys & Projects** | Buat/cabut key, limit, budget, scope, penggunaan per key |
| **Analytics** | Time series per alias/provider/key/tag, breakdown biaya, top error |
| **Logs** | Filter (status, key, alias, rentang waktu), detail attempt dan fallback |
| **Prices** | Tabel harga berversi, impor |
| **Settings** | Retensi, keamanan (2FA, IP allowlist), backup, impor/ekspor config |
| **Audit** | Riwayat perubahan |

Prinsip UI: padat informasi tetapi bersih, keyboard-friendly (command palette `Ctrl/Cmd+K`), mendukung dark/light mode, dapat digunakan di mobile, aksesibel (WCAG 2.2 AA). Grafik memakai `uPlot` (ringan).

---

## 14. Landing Page

### 14.1 Tujuan

Meyakinkan developer dalam kurang dari 30 detik bahwa raprouter ringan, cepat, aman, dan mudah dipasang, **dengan bukti**, bukan klaim kosong.

### 14.2 Arahan desain ("bukan AI slop")

Yang **dihindari**:

- Gradien ungu-biru generik, blob, dan efek glow berlebihan.
- Grid ikon tiga kolom dengan copy generik ("Powerful. Scalable. Secure.").
- Stok ilustrasi, mockup 3D acak, dan emoji sebagai dekorasi.
- Angka dan testimoni palsu.

Yang **dipakai**:

- Tipografi kuat sebagai identitas (satu typeface sans + satu mono; *self-host*, subset, `font-display: swap`).
- Palet terbatas (1 warna aksen), kontras tinggi, dark dan light mode.
- Konten nyata: potongan kode sungguhan, output terminal nyata, grafik benchmark dari repo `bench/`.
- Layout editorial dengan grid yang tegas, ritme spasi konsisten, mikro-interaksi seperlunya.
- Copy singkat, spesifik, dan jujur (termasuk bagian "Kapan raprouter bukan pilihan yang tepat").

### 14.3 Struktur halaman

1. **Hero**: satu kalimat nilai + snippet "ganti `base_url`" + tombol *Deploy* dan *Docs*. Menampilkan angka hidup (RAM idle, ukuran binary) yang dihasilkan saat build dari benchmark.
2. **Demo**: terminal interaktif ringan menampilkan request, fallback, dan streaming (animasi CSS/SVG, bukan video).
3. **Bukti performa**: grafik benchmark vs alternatif, lengkap dengan metodologi dan tautan skrip reproduksi.
4. **Cara kerja**: diagram alur request (SVG inline).
5. **Fitur terorganisir**: dikelompokkan (Routing, Keamanan, Akuntansi, Operasional) dengan tab, bukan dinding fitur.
6. **Keamanan**: apa yang disimpan, apa yang tidak, bagaimana key dienkripsi.
7. **Deploy dalam 60 detik**: perintah `curl | sh` atau Docker, `docker compose`, Caddy.
8. **Perbandingan jujur**: tabel vs LiteLLM, OpenRouter (hosted), dan "tanpa gateway".
9. **FAQ** dan **footer** (GitHub, lisensi, SECURITY.md, changelog).

### 14.4 Persyaratan teknis

| Aspek | Target |
|---|---|
| Rendering | Svelte 5 + Vite, **prerender** penuh untuk landing, JS minimal |
| Bobot halaman | ≤ 100 KB transfer untuk first load (tanpa font), ≤ 150 KB dengan font |
| Lighthouse | 100 untuk Performance, Accessibility, Best Practices, SEO |
| Core Web Vitals | LCP < 1,0 s, CLS < 0,02, INP < 100 ms |
| Aksesibilitas | WCAG 2.2 AA, navigasi keyboard, `prefers-reduced-motion` dihormati |
| SEO | Meta dan OG image dibuat saat build, sitemap, JSON-LD `SoftwareApplication` |
| Privasi | Tanpa cookie pelacak; analitik opsional yang ramah privasi (mis. Plausible/self-hosted) |
| Bahasa | Inggris sebagai default, Indonesia sebagai alternatif (i18n sederhana) |

---

## 15. Deployment dan Operasi

### 15.1 Target

- Satu binary `raprouter` + `raprouter.db` + direktori aset static + file konfigurasi opsional (`raprouter.toml`).
- Distribusi: binary rilis (linux x86_64/aarch64, musl statis), image Docker (`scratch`/distroless), dan unit `systemd`.
- Caddy di depan untuk TLS otomatis.

### 15.2 Konfigurasi (env / TOML)

| Variabel | Fungsi |
|---|---|
| `RAPROUTER_MASTER_KEY` (atau `_FILE`) | Master key enkripsi 32 byte |
| `RAPROUTER_DATABASE_PATH` | Lokasi SQLite |
| `RAPROUTER_HOST` / `RAPROUTER_PORT` | Alamat bind data plane (default `127.0.0.1:20128`) |
| `RAPROUTER_USAGE_RETENTION_DAYS` | Retensi log usage |
| `RAPROUTER_ALLOW_PRIVATE_UPSTREAM` | Izinkan upstream di jaringan privat (default `false`) |
| `RAPROUTER_TRUSTED_PROXIES` | Daftar CIDR proxy yang boleh mengirim header forwarded |
| `RAPROUTER_GEO_LOOKUP` | Opt-in geolokasi IP lewat ip-api.com |

### 15.3 Operasional

- CLI saat ini: `--health-check` dan `--print-dashboard-token`. `doctor` masih rencana.
- Graceful shutdown: berhenti menerima koneksi baru, selesaikan stream aktif hingga batas waktu, flush log.
- Migrasi DB otomatis dan *forward-only* dengan backup otomatis sebelum migrasi.
- Pembaruan tanpa downtime lewat `SO_REUSEPORT` atau restart cepat dengan graceful drain.

---

## 16. Kualitas dan Pengujian

| Jenis | Cakupan |
|---|---|
| Unit test | Router engine, limiter, kalkulasi biaya, translator adapter |
| Property-based test (`proptest`) | Kalkulasi biaya (tanpa overflow/pembulatan keliru), parser SSE |
| Integration test | Mock upstream: retry, fallback, circuit breaker, stream terputus |
| Conformance test | SDK OpenAI resmi (Python dan JS) terhadap raprouter |
| Contract test adapter | Rekaman respons nyata provider (di-*redact*) |
| Load test | `k6` / `oha`, skenario di `bench/`, dijalankan di CI terjadwal |
| Fuzzing | `cargo-fuzz` pada parser input |
| Keamanan | `cargo-audit`, `cargo-deny`, `clippy -D warnings`, SAST, uji SSRF |
| Frontend | Playwright E2E, uji aksesibilitas (axe), Lighthouse CI |
| CI/CD | GitHub Actions: lint → test → build → rilis binary + image bertanda tangan (cosign) + SBOM |

Standar kode: `rustfmt`, `clippy -D warnings`, unsafe dibatasi pada FFI backup SQLite, ADR untuk keputusan penting, Conventional Commits, SemVer.

---

## 17. Roadmap

| Fase | Cakupan | Kriteria selesai |
|---|---|---|
| **M0: Fondasi** | Repo, CI, skema DB, config snapshot, benchmark harness | Pipeline hijau, mock upstream siap |
| **M1: MVP Proxy** (P0) | Chat completions + streaming ke OpenAI; auth key; log batch; `/health` | SDK OpenAI berjalan; target latency tercapai |
| **M2: Multi-provider** (P0) | Adapter Anthropic dan generik; alias; fallback dan retry | Conformance test lulus untuk 3 provider |
| **M3: Kontrol** (P1) | Rate limit RPM/TPM, budget, circuit breaker, akuntansi presisi, harga berversi | Biaya cocok dengan tagihan uji |
| **M4: Dashboard** (P1) | Seluruh halaman §13, TOTP, audit log | E2E dan a11y lulus |
| **M5: Landing page & Docs** (P1) | Landing page §14, dokumentasi, benchmark publik | Lighthouse 100, benchmark reproducible |
| **M6: Hardening & v1.0** | Fuzzing, audit keamanan, metrics, hot reload, CLI, rilis | Semua target §5 terpenuhi |
| **Pasca v1.0** (P2) | Gemini/Bedrock/Azure, strategi lowest latency/cost, cache, guardrail, OTLP, multi-user, opsi PostgreSQL untuk multi-node | Sesuai prioritas pengguna |

---

## 18. Metrik Keberhasilan

**Produk**

- Waktu dari nol sampai request pertama berhasil ≤ 5 menit.
- ≥ 99,9% request lolos conformance suite.
- Selisih biaya vs tagihan provider ≤ 0,1% pada pengujian rekonsiliasi.

**Performa** (lihat §5): semua target tercapai pada rilis v1.0.

**Adopsi** (jika open source)

- Bintang GitHub, jumlah deploy (Docker pull), isu dan kontribusi komunitas.
- Waktu respons isu keamanan ≤ 72 jam.

**Landing page**

- Konversi ke "Deploy/Docs" ≥ 8% dari kunjungan unik.
- Skor Lighthouse tetap 100 pada setiap rilis.

---

## 19. Risiko dan Mitigasi

| Risiko | Dampak | Mitigasi |
|---|---|---|
| Format API provider berubah | Adapter rusak | Contract test, versi adapter, monitoring error translator |
| Harga provider berubah cepat | Biaya tidak akurat | Harga berversi, impor/pembaruan harga mudah, peringatan harga usang |
| SQLite jadi bottleneck write | Latency log | Batch writer, rollup, retensi; jalur migrasi ke PostgreSQL |
| Stream kompleks (tool call parsial, error di tengah) | Bug halus | Fuzzing, rekaman stream nyata, state machine eksplisit |
| Klaim "tercepat/teringan" dipersoalkan | Reputasi | Benchmark transparan dan reproducible, metodologi dipublikasikan |
| Master key hilang | Key provider tak terbaca | Prosedur backup/rotasi terdokumentasi, `doctor` memperingatkan |
| Scope creep karena "banyak fitur" | Rilis tertunda | Prioritas P0/P1/P2 ketat, fitur P2 tidak menghambat v1.0 |

---

## 20. Pertanyaan Terbuka

1. **Lisensi**: open source (MIT/Apache-2.0/AGPL) atau source-available? Berpengaruh pada strategi komunitas.
2. **Model bisnis**: murni self-hosted gratis, atau ada edisi hosted/berbayar?
3. **Provider prioritas MVP** selain OpenAI dan Anthropic: Gemini, OpenRouter, Groq?
4. **Multi-tenancy**: apakah v1 perlu isolasi tenant penuh, atau cukup project + key?
5. **Penyimpanan prompt**: perlu fitur opt-in untuk debugging di v1, atau ditunda ke P2?
6. **Domain dan branding**: nama domain, identitas visual, dan logo raprouter.
7. **Bahasa dokumentasi**: Inggris saja, atau dwibahasa sejak awal?

---

## Lampiran A: Contoh Penggunaan

```python
from openai import OpenAI

client = OpenAI(
    base_url="https://router.example.com/v1",
    api_key="rr_nokey_xxxxxxxxxxxxxxxx",
)

resp = client.chat.completions.create(
    model="smart",  # alias: claude-sonnet → gpt-4o → gemini-pro
    messages=[{"role": "user", "content": "Halo!"}],
    stream=True,
)
for chunk in resp:
    print(chunk.choices[0].delta.content or "", end="")
```

## Lampiran B: Contoh Konfigurasi Alias (YAML)

```yaml
aliases:
  smart:
    strategy: priority
    targets:
      - { provider: anthropic, model: claude-sonnet-4-5, priority: 1 }
      - { provider: openai,    model: gpt-4o,            priority: 2 }
      - { provider: gemini,    model: gemini-2.5-pro,    priority: 3 }
  cheap:
    strategy: weighted
    targets:
      - { provider: openai, model: gpt-4o-mini, weight: 70 }
      - { provider: groq,   model: llama-3.1-8b-instant, weight: 30 }
```

> Nama model pada contoh bersifat ilustrasi; sesuaikan dengan model yang tersedia saat implementasi.
