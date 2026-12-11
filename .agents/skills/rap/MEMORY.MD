# MEMORY.MD

Memori jangka panjang rap untuk project ini. Dibaca setiap kali skill `rap` dipanggil;
diperbarui saat ada keputusan, perubahan, atau temuan penting, bukan setiap obrolan.

**Aturan pengisian:**
- Satu baris per fakta. Kalau butuh paragraf, itu kandidat `docs/`, bukan memori.
- Setiap entri harus bisa dijawab "bagaimana saya tahu ini?" (path, commit, perintah).
- Hapus entri yang sudah tidak benar. Memori yang salah lebih berbahaya daripada kosong.
- Tanggal format `DD-MM-YYYY`. Jangan menulis "baru saja" atau "kemarin".
- Maksimal ±200 baris. Kalau membengkak, padatkan atau promosikan ke `SKILL.md`.

## 1. Konteks Project

- **Nama repo:** raprouter (Rap Router); `Cargo.toml` `repository = "https://github.com/rapdrzky/rust_router_rap"`.
- **Tujuan:** AI gateway self-hosted: satu endpoint OpenAI-compatible dan endpoint native Anthropic yang merutekan ke banyak provider LLM, dengan auth, kuota, fallback, serta pencatatan usage dan biaya.
- **Jenis:** aplikasi gateway/API dengan dashboard web (binary Rust + aset statis + SQLite).
- **Status:** aktif. PRD v1.0.0 bertanggal 08-12-2026 menyebut "Rilis 1.0; sebagian target masih aspirasi" (`docs/prd.md`).
- **Pemilik:** rapiariep (`Cargo.toml` `authors`).
- **Bahasa kode:** Rust, TypeScript/Svelte, JavaScript, Python, Bash.
- **Bahasa dokumentasi:** Indonesia (`docs/prd.md`, `web/dashboard/DESIGN-LANDING.md`); komentar kode Inggris.

## 2. Stack & Versi

| Bagian | Teknologi | Versi dipin | Catatan |
| --- | --- | --- | --- |
| Runtime | Rust (edition 2024); Node.js untuk build/dev | Tidak dipin; lokal rustc dan cargo 1.100.1, Node 22.14.0, npm 10.9.2; CI Rust stable dan Node 22 | Tidak ada `rust-toolchain` |
| Package manager | Cargo, npm | `Cargo.lock`, `package-lock.json` | npm workspaces `web/*` |
| Frontend | Svelte ^5.35, Vite ^7, Tailwind ^3.4.17, TypeScript ^5.9.3, svelte-check ^4.7.9 | Sesuai manifest | Dua app statis (dashboard, landing); bukan SvelteKit |
| Backend | Tokio 1, Axum 0.8, SQLx 0.9 + libsqlite3-sys 0.30 (bundled), reqwest 0.12 (rustls), tower-http 0.6, figment 0.10 | Sesuai `Cargo.toml` | Workspace 5 crate |
| Kripto | aes-gcm 0.10, pbkdf2 0.12, sha2 0.10 | Sesuai `Cargo.toml` | Tanpa Argon2 dan tanpa `zeroize` |
| Test | Unit dan integrasi inline `#[test]` / `#[tokio::test]` | Tidak ada framework | 553 test lulus (`cargo test --workspace`, 11-12-2026) + 5 spec Playwright |
| Lint/format | rustfmt, clippy (lewat CI) | Rust stable | Tidak ada `rustfmt.toml`, `clippy.toml`, ESLint, atau Prettier; `deny.toml` ada tetapi tidak dijalankan CI |
| CI/CD | GitHub Actions `.github/workflows/ci.yml` | Rust stable, Node 22 | Dua job (`rust`: fmt, clippy, test; `web`: typecheck, build); tidak ada workflow deploy |
| Deploy target | Binary `raprouter` + `out/static` + SQLite | Tidak dipin | Komentar `web/dashboard/vite.config.ts:13` menyebut Docker menyalin `out/static` ke `/app/static`; Dockerfile tidak ada di repo |

## 3. Perintah Penting

Perintah yang benar-benar dipakai. Salin apa adanya; jangan mengarang.

| Kebutuhan | Perintah | Catatan |
| --- | --- | --- |
| Install | `npm ci` | Dipakai job web CI; dependensi Rust diambil `cargo build` |
| Jalankan lokal | `npm run dev` | `scripts/dev.mjs [--host 127.0.0.1] [--port 20128]`: build web, `cargo build`, jalankan `target/debug/raprouter`, watcher, live reload SSE di port gateway + 1 |
| Test | `cargo test --workspace` | Perintah CI; juga tersedia `npm run test:rust --workspace web/dashboard` |
| Test satu file | Tidak didefinisikan di manifest | Test berada di modul inline; pakai filter `cargo test -p <crate> --lib <nama_test>` (belum dijalankan pada 11-12-2026) |
| Coverage | Tidak didefinisikan | - |
| Lint | `cargo fmt --all -- --check` dan `cargo clippy --workspace --all-targets -- -D warnings` | Perintah job `rust` CI |
| Typecheck | `npm run typecheck` | `tsc --noEmit` lalu `svelte-check` untuk dashboard dan landing |
| Build | `npm run build` | Dashboard lalu landing; urutan wajib (lihat bagian 11) |
| Smoke / E2E | `./bench/run.sh` | Benchmark dengan mock upstream di port 28900/28901, bukan test suite |
| Cek kesehatan | `raprouter --health-check` | Memanggil `GET /ready` dengan timeout 3 detik dan mencetak potongan body pada non-2xx (`crates/server/src/main.rs`) |
| Kredensial dashboard | `raprouter --print-dashboard-token`, `raprouter --hash-dashboard-password` | Hash membaca password dari stdin |

## 4. Peta Arsitektur

Titik masuk dan alur data. Cukup yang menentukan arah perubahan.

```text
crates/server/src/main.rs          → CLI, bootstrap, router, middleware, shutdown
crates/server/src/transport/http   → /v1/* (gateway.rs), /health /ready /metrics, halaman statis, tabel route /api (routes.rs)
crates/server/src/transport/api    → handler dashboard: sesi, provider, OAuth, playground, sinkronisasi, situs publik
crates/providers                   → router (katalog, chain, breaker) + proxy (pipeline relay LLM) + 4 adapter provider
crates/engine                      → tipe kanonik, auth/kuota/rate limit, biaya, estimasi token, validasi upstream (SSRF)
crates/store                       → SQLite: skema, repository, batch writer, backup, setelan runtime
crates/crypto                      → kunci master, segel AES-256-GCM, token dashboard
web/dashboard, web/landing         → dua app Svelte 5; build ke out/static; symlink root `static` menunjuk ke sana
```

- **Titik masuk proses:** `crates/server/src/main.rs` (binary `raprouter`).
- **Titik masuk UI:** `web/dashboard/src/index.html` (`main-dashboard.ts`) dan `user.html` (`main-user.ts`); `web/landing/src/*.html` (`main.ts`).
- **Sumber kebenaran data:** SQLite `<state>/data.db` (state = `RAPROUTER_STATE_DIR` atau `<root>/runtime`); bootstrap dari `RapRouter.toml` dan env `RAPROUTER_*`; setelan runtime di tabel `gateway_settings`.
- **Alur gateway:** `POST /v1/chat/completions` dan `POST /v1/messages` → `providers::proxy::handle_chat_as` (admit kuota → alias per kunci → `resolve_chain_for` → response cache → loop kandidat: breaker, RPM provider, `execute_provider`) → adapter → respons JSON atau SSE → `log_usage` → batch writer → `usage_logs` dan `usage_daily`.
- **Batas tepercaya:** API key dicek `engine::auth::guard::auth_middleware`; dashboard dicek `dashboard_csrf_guard` dan sesi `dashboard_sessions`; URL upstream divalidasi `crates/engine/src/upstream.rs`; IP klien hanya dibaca dari header peer tepercaya (`crates/engine/src/lib.rs`).
- **Yang TIDAK ada di repo:** Dockerfile, workflow deploy, README, LICENSE, SECURITY.md, pool pembaca SQLite terpisah, lapisan CORS, penggunaan `zeroize`.

## 5. Konfigurasi & Environment

| Variabel | Wajib? | Default | Arti | Rahasia? |
| --- | --- | --- | --- | --- |
| `RAPROUTER_HOME`, `RAPROUTER_STATE_DIR`, `RAPROUTER_DATABASE_PATH` | Tidak | Root hasil deteksi, `<root>/runtime`, `<state>/data.db` | Root dicari lewat penanda `static/index.html` dari parent binary atau cwd, naik maksimal 6 tingkat (`crates/server/src/infra/paths.rs`) | Tidak |
| `RAPROUTER_HOST`, `RAPROUTER_PORT` | Tidak | `127.0.0.1`, `20128` | Bind HTTP; dashboard `/api` hanya dipasang untuk bind loopback atau unspecified | Tidak |
| `RapRouter.toml`, `RAPROUTER_*` | Tidak | Default `Config` | Figment: default → TOML → env. Field: `host`, `port`, `json_logs`, `tokio_workers`, `tokio_max_blocking_threads` | Bisa |
| `RAPROUTER_PROFILE`, `RAPROUTER_DB_POOL_MIN`, `RAPROUTER_DB_POOL_MAX`, `RAPROUTER_DB_CACHE_MB`, `RAPROUTER_DB_MMAP_MB` | Tidak | Tier dari CPU dan RAM | Ukuran pool dan memori SQLite (`crates/store/src/profile.rs`, `db/schema.rs`) | Tidak |
| `RAPROUTER_MASTER_KEY` | Tidak | `<state>/secret.key` dibuat otomatis | Kunci master 32 byte (hex atau base64) untuk segel rahasia | Ya |
| `RR_DASHBOARD_PASSWORD`, `RR_DASHBOARD_TOKEN` | Tidak | Token dashboard dibuat server | Login owner: password polos atau verifier `pbkdf2-sha256:`; gagal login dibatasi 5 kali per 600 detik | Ya |
| `RAPROUTER_ALLOW_LOOPBACK_NO_AUTH`, `RAPROUTER_DASHBOARD_ALLOW_REMOTE` | Tidak | Mati | Opt-in melewati login dashboard (loopback atau remote) | Mengubah batas keamanan |
| `RAPROUTER_ALLOW_PRIVATE_UPSTREAM` | Tidak | Mati | Mengizinkan upstream privat/loopback; dipakai `bench/run.sh` | Mengubah batas SSRF |
| `RAPROUTER_TRUSTED_PROXIES`, `RAPROUTER_METRICS_TOKEN` | Tidak | Loopback; tanpa token | CIDR proxy tepercaya; bearer untuk `/metrics` (tanpa token hanya loopback) | Token: ya |
| `RAPROUTER_RELAY_TOKEN` | Ya untuk relay edge | Tidak ada | Shared secret snippet relay; deploy relay gagal tertutup tanpa ini | Ya |
| `RAPROUTER_SYNC_TOKEN` | Ya untuk sinkronisasi | Tidak ada | Bearer kirim dan terima bundle ke `{url}/api/sync/apply` | Ya |
| `RR_BANSOS_PUBLIC_KEY` | Tidak | Kosong | Kunci `rr_bankey` yang boleh ditampilkan di `/bansos` | Ya |
| `RAPROUTER_GEO_LOOKUP` | Tidak | Mati | Geolokasi IP klien lewat HTTP polos ke ip-api.com | Tidak |
| `RAPROUTER_DEV_MODE`, `RAPROUTER_DEV_SSE_PORT`, `RAPROUTER_DEV_PORT` | Tidak | - | Diisi `scripts/dev.mjs`; mengendurkan CSP untuk live reload | Tidak |

- **File konfigurasi:** `RapRouter.toml`, `.env`, dan `runtime/` di-ignore (`.gitignore`); `.env` dimuat `scripts/dev.mjs` saja.
- **Rahasia disimpan di:** environment, `<state>/secret.key`, `<state>/dashboard.token`; rahasia provider, token OAuth, dan relay disimpan tersegel di SQLite.

## 6. Kontrak Publik

Yang tidak boleh berubah tanpa migrasi: API, skema, format file, CLI flag.

| Kontrak | Lokasi | Stabilitas | Pemakai |
| --- | --- | --- | --- |
| `POST /v1/chat/completions`, `POST /v1/messages`, `GET /v1/models` | `crates/server/src/transport/http/gateway.rs:12-14` | API publik | Klien gateway dan SDK |
| `GET /health`, `/ready`, `/metrics` | `crates/server/src/transport/http/gateway.rs:128-130` | API operasional | Probe dan monitoring |
| `/api/*` dashboard | `crates/server/src/transport/http/routes.rs` `dashboard_router` | API dashboard | `web/dashboard`, `web/landing` |
| `/api/public/status`, `/api/public/logs`, `/api/public/bansos`, `/api/public/usages/stream` | `crates/server/src/main.rs`, `transport/api/public_site.rs` | Publik, batas 120 permintaan/menit per IP | Halaman publik |
| Halaman publik `/`, `/bansos`, `/status`, `/logs`, `/signin`, `/checkapikey` | `crates/server/src/transport/http/routes.rs` `landing_router` | Rute; `/login` dan `/keycheck` dialihkan 308 | Pengunjung |
| Slug dashboard | `crates/server/src/transport/http/pages.rs:6-32` | 12 slug aktif; 12 slug lama dialihkan 308 | Dashboard |
| Skema SQLite | `crates/store/migrations/schema.sql` (30 tabel) + `LATE_COLUMNS`, `RETIRED_TABLES`, `RETIRED_COLUMNS` di `crates/store/src/db/schema.rs` | Tanpa tabel versi; dijalankan tiap boot | Server dan backup |
| Format API key | `crates/engine/src/auth/keys.rs` | `rr_nokey_<32hex>` dan `rr_bankey_<32hex>`; disimpan sebagai hash SHA-256 | Klien gateway |
| Format nilai tersegel | `crates/crypto/src/secrets.rs` | `enc:v1:` dan `enc:v2:` dengan AAD `<tabel>.<kolom>` | Semua kolom rahasia |
| File backup | `crates/store/src/db/backup.rs` | `data-<stamp>.db` + `.manifest.json` (`raprouter-backup` versi 1) | Backup dan restore |
| Bundle sinkronisasi | `crates/server/src/transport/api/sync.rs` `TABLES` | 11 tabel konfigurasi, satu arah, master key harus sama | Sinkronisasi antar node |
| Tipe API frontend | `web/dashboard/src/lib/api/*.d.ts` | 7 file berlabel openapi-typescript, 1 manual | Dashboard |

## 7. Keputusan Aktif

Aturan yang **berlaku sekarang**. Riwayat lengkap dengan tanggal dan bukti disimpan
di `LEARNING.MD` tabel `Rekaman` (`kind = decision`); jangan diduplikasi di sini.

- PRD adalah target produk, bukan kontrak implementasi; source dan test adalah sumber kebenaran (`docs/prd.md` bagian status implementasi dan 1.1).
- Setelan runtime mengikuti presedensi env `RAPROUTER_*` → SQLite `gateway_settings` → default profil (`crates/store/src/gateway_settings.rs` `resolve`).
- Dashboard memakai bahasa Inggris dan slug Inggris; slug lama dialihkan 308 (commit `8699236`, `pages.rs`).
- Tampilan dashboard mengikuti `web/dashboard/DESIGN-LANDING.md`: nama variabel CSS dan class tidak diganti, dua tema tetap hidup, kontras minimal AA.
- Memori rap disimpan di `.agents/skills/rap/MEMORY.MD`; riwayat dari `MEMORY.MD` di root repo tidak dilanjutkan (keputusan pemilik 11-12-2026).
- `--health-check` memakai `/ready`, bukan `/health`, karena `/health` selalu 200 (`crates/server/src/main.rs`).
- Mutasi dashboard dengan kredensial cookie wajib punya sinyal origin (`Origin` cocok atau `Sec-Fetch-Site` non-cross/same-site); hanya `x-rap-token` eksplisit yang boleh tanpa sinyal (`crates/engine/src/auth/guard.rs`).
- Pemilihan primary memakai weighted round-robin deterministik per bare model (`crates/providers/src/router/chain.rs`); `affinity` tidak lagi memengaruhi routing.
- Skema DB dikonvergensikan generik tiap boot: kolom yang ada di `schema.sql` tapi hilang di tabel lama ditambahkan otomatis (`crates/store/src/db/schema.rs` `converge_schema_columns`).
- 404 publik memakai `web/shared-public/404.html` + `404.css`; `/api/*` dan `/v1/*` tetap JSON (`crates/server/src/transport/http/pages.rs`).
- Dashboard memakai `lang="en"`; modal dashboard memulihkan fokus ke pemicu lewat `web/dashboard/src/lib/focus.ts`.
- Tombol hanya didefinisikan di `design-primitives.css` (varian primary/danger memakai `--accent-fill*`), halaman tidak menimpa tombol; kontrol 32/36/44 dan 44 di `pointer: coarse`.
- Filter disimpan di URL: `/logs?status=&period=&page=`, dashboard `?q=&status=` via `history.replaceState`; default dihilangkan.
- First-run Overview hanya bergantung pada trafik nol, bukan ada/tidaknya provider/key; step 1 dan 2 menandai done dari data yang dimuat.
- Halaman publik memakai `--page-top: clamp(40px, 7vh, 64px)` dan `--footer-clear: 100px`; timeline status memakai kelas `.uptime-days/.uptime-day[data-state]/.checks`.
- `usage_logs.attempts` menyimpan JSON tersanitasi `{provider,outcome,status}`; API publik mengembalikannya, tanpa pesan error mentah.
- Impor harga: `POST /api/prices/import/preview` dan `/apply` (state `SharedState`, body `{rows:[...]}`); detail key `GET /api/keys/{id}/usage`; estimasi `POST /api/estimate`.
- E2E: `npm run test:e2e` menjalankan `e2e/run.sh` (state `/tmp/rr-e2e`, port 20228, Chromium 5 spec).

## 8. Preferensi Pemilik

Gaya kerja yang diharapkan, bukan selera teknis.

- **Bahasa balasan:** Bahasa Indonesia (`.agents/skills/rap/LEARNING.MD`, 29-11-2026).
- **Cara menjawab:** Ringkas, dengan bukti berupa perintah yang dijalankan atau path kode (LEARNING.MD, 29-11-2026).
- **Tingkat kompleksitas yang diterima:** Proporsional dengan ukuran repo; tanpa alat atau otomasi tambahan bila tidak perlu (LEARNING.MD, 29-11-2026).
- **Yang membuat pemilik kesal:** Permintaan singkat ditanyakan ulang, dan klaim tanpa bukti (LEARNING.MD, 29-11-2026).
- **Sinyal "lanjut":** Permintaan singkat adalah instruksi untuk dieksekusi (LEARNING.MD, 29-11-2026).

## 9. Konvensi Kerja

| Aspek | Aturan | Contoh |
| --- | --- | --- |
| Penamaan file | Rust snake_case, satu modul per tanggung jawab; komponen Svelte PascalCase | `gateway_settings.rs`, `HomeTab.svelte` |
| Penamaan commit | Subjek Indonesia satu baris (dua commit pertama) | `8699236`, `23ad999` |
| Lokasi test | Inline `#[cfg(test)] mod tests`, `crates/server/src/tests/` (16 modul test + harness `common.rs`), `crates/server/tests/startup_db_failure.rs` | `crates/server/src/tests/proxy.rs` |
| Ukuran perubahan | Tidak ada aturan tertulis | - |
| Dokumentasi | Indonesia di `docs/` | `docs/prd.md` |

## 10. Status Sekarang

Bagian yang paling sering dibaca sesi berikutnya. Perbarui setiap tugas selesai.

- **Sedang dikerjakan:** 29 perbaikan/fitur belum di-commit (10 backend + 5 audit UI + 8 refresh desain + 6 fitur 11-12-2026). Fitur baru: attempt trace di `usage_logs.attempts` + detail Logs, impor harga dengan preview diff, sheet usage per key, estimasi biaya Playground, section Performance landing dari bench nyata, harness Playwright `npm run test:e2e`.
- **Titik tidak konsisten pada perubahan itu:** `DESIGN-LANDING.md` masih mensyaratkan blur 10 px pada sidebar dan topbar (belum diperiksa ulang sesi ini).
- **Berikutnya:** Tidak ada daftar tugas di repo. PRD bagian 17 menandai embeddings, Gemini, Bedrock, Azure, dan multi-user sebagai pasca v1.
- **Terblokir oleh:** Tidak ada.
- **Fitur setengah jadi:** Tidak ada yang diketahui; `crates/providers/src/router/tests.rs` sudah dikompilasi dan lulus (6 test).
- **Test/skor yang merah:** Tidak ada. 11-12-2026: `cargo test --workspace` 553 lulus 0 gagal; clippy `-D warnings` dan fmt bersih; `npm run typecheck` + `npm run build` sukses; `npm run test:e2e` 5/5 (Chromium). Browser: fallback chain Failing→Mock, key sheet 3 req/$0.000240, impor harga 1 added/1 changed + apply 2 versi, estimasi $0.001043, section Performance 0.81/3.06/0.53 ms/20.6 MiB/4,819 req/s, price rows tanpa overlap.

## 11. Jebakan & Bug yang Sering Kambuh

Hal yang sudah pernah menggigit dan berisiko terulang.

| Gejala | Penyebab | Cara menghindari |
| --- | --- | --- |
| Halaman landing hilang dari `out/static` | Build dashboard memakai `emptyOutDir: true`; landing `emptyOutDir: false` | Bangun lewat `npm run build` di root (dashboard lalu landing) |
| Kode error rusak di salah satu sisi | `crates/engine/src/codes.rs` dan `web/dashboard/src/lib/codes.ts` menyebut generator yang tidak ada di repo (`scripts/gen-error-codes.mjs`, `just api-types`) | Ubah kedua file secara manual dan konsisten |
| Kolom baru tidak muncul di database lama | Dulu `CREATE TABLE IF NOT EXISTS` tidak mengubah tabel lama dan `LATE_COLUMNS` tak lengkap | Sejak 11-12-2026 `converge_schema_columns` menambah kolom hilang dari `schema.sql` tiap boot (additive); `LATE_COLUMNS` tetap dipakai sebelum `schema.sql` karena index butuh kolomnya |
| Rahasia tidak terbaca setelah rename | AAD segel adalah `<tabel>.<kolom>` | Segel ulang data bila nama tabel atau kolom berubah |
| Dashboard terbuka atau SSRF mati tanpa sengaja | `test-support` mematikan proteksi; `cargo test` membangun ulang `target/debug/raprouter` dengan fitur itu sehingga login password/SSRF tampak mati | Jalankan `cargo build -p server --bin raprouter` sebelum menguji biner debug; jangan aktifkan fitur pada artefak rilis |
| Tombol primary hilang di light theme | Override `:root[data-theme="light"] .ks-page .ui-btn` (0,3,0) mengalahkan `.ks-page .ui-btn-primary` (0,2,0) | Sejak 11-12-2026 selector memakai `:not(.ui-btn-primary):not(.ui-btn-danger):not(.ui-btn-danger-fill)`; `ui-btn-danger-fill` punya rule `ks-page` sendiri |
| Tabel `/logs` jammed di mobile | `table { min-width: 880px }` membuat empty state 880 px dan kolom tersembunyi | Sejak 11-12-2026 ≤640 px memakai kartu `data-label`; jangan hidupkan min-width di breakpoint itu |
| 404 putih kosong | `ServeDir` fallback tanpa halaman | Sejak 11-12-2026 `serve_static_or_404` menyajikan `static/404.html` status 404; `/api/*` dan `/v1/*` tetap JSON |
| Fokus hilang setelah modal ditutup | Tiap tab punya modal sendiri dan tidak menyimpan pemicu | Pakai `web/dashboard/src/lib/focus.ts` (`captureFocus`/`restoreFocus`) di semua jalur close |
| Filter hilang saat refresh | Filter dulu hanya di state | Sejak 11-12-2026 `/logs` (`status`,`period`,`page`) dan dashboard (`q`,`status`) memakai URL + `history.replaceState`; default dihilangkan |
| Tombol primary light berubah gelap | `--accent` dipakai untuk teks sekaligus isian | Isian memakai `--accent-fill*` (`#e0242e`); `--accent` hanya untuk teks/ring |
| Rail sidebar terpotong di 768 | Grup menambah 3 label | Rail bisa discroll; padatkan label bila mengganggu |
| Uji target 44px di headless | WebKit headless tidak menerapkan `pointer: coarse` walau `isMobile` | Verifikasi di perangkat nyata atau inspect CSS `@media (pointer: coarse)` |
| Route fitur baru 404 | Dashboard punya dua blok state: `SharedState` lalu `AppState` | Handler ber-state `SharedState` (import harga, key usage, estimate) harus dipasang di blok sebelum `merge(...with_state(app_state))` |
| Attempts membocorkan detail | Pesan error mentah bisa memuat URL/body upstream | Simpan hanya `{provider,outcome,status}`; API publik menyaring whitelist |
| Benchmark diklaim dari commit bersih | Working tree kotor saat run | Label wajib "HEAD <sha> + local changes" dan metodologi menyebut working tree |
| `npm run test:e2e` gagal di build | Biner debug bisa berasal dari `cargo test` (test-support) | `e2e/run.sh` selalu `cargo build -p server --bin raprouter` dan butuh `out/static` hasil `npm run build` |
| Clone baru tidak punya UI | `static` adalah symlink yang di-track ke `out/static` (di-ignore) | Bangun web sebelum menjalankan binary |
| Jumlah test tampak lebih besar dari yang dikompilasi | Dulu `router/tests.rs` orphan; sejak 11-12-2026 `mod tests` aktif dan 6 test berjalan | Hitung dari output `cargo test`, bukan grep atribut |
| Footer halaman publik terpotong di bawah lipatan | Frame nav + footer tetap dengan `main` yang menggulir didaftarkan per halaman (`body.site:is([data-page="status"], [data-page="logs"]) #app` di `web/landing/src/public.css`); halaman lain memakai `height: auto; min-height: 100dvh` sehingga footer mengikuti tinggi konten | Daftarkan halaman yang lebih tinggi dari viewport pada rule itu, atau padatkan halamannya seperti `/logs` |
| Gateway tampak sehat padahal DB rusak | `/health` selalu 200; sejak 11-12-2026 `--health-check` memakai `/ready` (DB + provider) | Jangan memakai `/health` untuk liveness yang bergantung DB |
| Mutasi dashboard dengan cookie dari klien non-browser | Sejak 11-12-2026: tanpa `Origin` dan `Sec-Fetch-Site`, cookie ditolak 403; hanya `x-rap-token` eksplisit yang lolos | Kirim `x-rap-token` untuk otomasi; jangan menambah pengecualian `None => true` |
| Breaker terbuka karena rate limit | Sejak 11-12-2026 `counts_toward_breaker` mengecualikan 429; klaim double-count stream tidak terbukti (`logged` atomic dipakai bersama `execute` dan `StreamLogGuard`) | Jangan menambahkan `record_failure` pada 429 |
| Cost undercount saat DB sibuk | channel penuh membuang row (`usage.rs:347`); sejak 11-12-2026 buffer retry dibatasi 50.000 row dan yang tertua dibuang | Pantau `accounting_dropped_total`; kehilangan row saat DB macet tetap by design, lease dilepas lewat `Drop` |
| Beban menumpuk di satu provider | Dulu primary dipilih affinity hash dan `weighted_pick` mati di rilis; sejak 11-12-2026 weighted round-robin deterministik per bare model, bobot = rasio | Bobot berbeda kini rasio, bukan tier: provider bobot 1 tetap menerima trafik primary; response cache terpecah per primary (`routing_sig`) |
| Stream Codex gagal tampak sukses | Dulu `response.failed` menjadi `[DONE]`; sejak 11-12-2026 adapter mengembalikan `Err` sehingga execute menandai 502 + `record_failure` | Event `response.failed`/`error` harus jadi `Err`, bukan `[DONE]` |
| `/v1/messages` 502 pada upstream tanpa usage/finish_reason | Jalur Anthropic mem-deserialize `ChatCompletionResponse` ketat | Sejak 11-12-2026 field itu diisi default nol/`stop`; field wajib lain tetap ketat |
| SSRF/redirect lolos | blocklist kurang `fec0::/10`, `ff00::/8`, `2001::/32`; host trailing-dot; IPv4-mapped tak ternormalisasi; redirect beda skema/port diizinkan | Sejak 11-12-2026 ditutup di `upstream.rs`, `lib.rs`, `http.rs`; jangan longgarkan tanpa test |

## 12. Jangan Dilakukan

Larangan keras. Tulis alasannya singkat supaya tidak dilanggar orang berikutnya.

- **Jangan** membuka atau menyalin `.env`, `runtime/`, `*.key`, `*.token`, `*.db`, dan `crates/server/backups/` karena berisi kredensial dan data pemilik.
- **Jangan** mengaktifkan `RAPROUTER_ALLOW_PRIVATE_UPSTREAM` di luar benchmark karena membuka SSRF ke jaringan internal.
- **Jangan** mengubah skema, rute, atau format tersegel tanpa memeriksa `LATE_COLUMNS`, manifest backup, `*.d.ts`, dan test terkait.
- **Jangan** menambah dependensi atau mengganti nama variabel CSS dashboard karena melanggar `DESIGN-LANDING.md`.

## 13. Log Sesi

Terbaru di atas. Maksimal 10 entri; yang lebih lama dipadatkan atau dihapus.

| Tanggal | Sesi | Yang dikerjakan | Hasil / verifikasi |
| --- | --- | --- | --- |
| 11-12-2026 | `2026-12-11-features` | 6 job agent + 1 integrasi: attempt trace (`usage_logs.attempts` + detail Logs), impor harga preview/apply, sheet usage per key, estimasi biaya Playground, bench nyata di landing (AMD Ryzen 5 3500, working tree 23ad999), harness Playwright 5 spec. Integrasi route di blok SharedState | `cargo test --workspace` 553 lulus; clippy/fmt bersih; typecheck+build sukses; `npm run test:e2e` 5/5 (13.4 s). Browser: chain Failing→Mock, key sheet $0.000240, import 1 added/1 changed + apply, estimate $0.001043, perf 0.81/3.06/0.53 ms, 20.6 MiB, 4,819 req/s |
| 11-12-2026 | `2026-12-11-design-refresh` | 8 job agent: design system (token kontrol 32/36/44 + coarse 44, primitives tunggal, hapus override ks-page), first-run Overview (step provider/key done dari data), sidebar 3 grup + active 2px, copy publik (meta faktual, tanpa jailbreak/MIT, footer nav, LICENSE), URL state `/logs` dan dashboard, ritme publik `--page-top`/footer clear, timeline 30 hari + checks nyata, pencarian Providers + prefix key | `cargo test --workspace` 541 lulus; clippy/fmt bersih; `npm run typecheck`+`npm run build` sukses. Browser: step 1-2 done, sidebar Operate/Serve/Configure, primary light #e0242e, h1 publik 152px, 30 bar timeline + checks, URL filter pulih, prefix `rr_nokey…d9d5` |
| 11-12-2026 | `2026-12-11-ui-fixes` | Audit UI/UX 11 tab + 6 halaman publik (WebKit 1365x900 dan 390x844, dua tema) lalu 5 job agent: primary button light, kartu log mobile, 404, `lang=en`, fokus modal; paritas danger-fill ikut | `cargo test --workspace` 540 lulus; clippy `-D warnings` dan fmt bersih; `npm run typecheck` + `npm run build` sukses; browser: Create key & Create modal crimson di light, kartu log tanpa scroll horizontal, empty state terlihat, `/nope` 404 bergaya, `/api/nope` JSON, fokus kembali ke Create key/Add provider/New prompt |
| 11-12-2026 | `2026-12-11-fix-batch` | 10 job lewat subagent terpisah: `/ready`, CSRF, breaker 429, buffer usage, weighted RR, konvergensi skema, router tests, SSRF/redirect, Codex `response.failed`, parsing `/v1/messages` + clamp token; plus slug login web. `rand` dibuang dari crate providers | `cargo test --workspace` 538 lulus 0 gagal; clippy `-D warnings` dan fmt bersih; landing typecheck 0 error + build sukses; test edge case baru berjalan (7/3 RR, 429 matrix, trim buffer, legacy schema, IPv6 special-use, redirect, CSRF matrix) |
| 11-12-2026 | `2026-12-11-pahami` | `/skill:pahami` penuh: baca PRD, pindai 5 crate + 2 app web + bench/CI lewat 6 subagent scout (server, engine, providers, store/crypto, web, infra/bench), verifikasi 514 atribut test, 30 tabel, 49.844 LOC Rust, 27.455 LOC web | Read-only, tanpa build/test. Temuan: 63 perubahan belum di-commit; health-check tidak memakai `/ready`; CSRF lolos tanpa header; breaker dobel; weighted gated; buffer usage tak terbatas; 7 celah skema `LATE_COLUMNS` |
| 11-12-2026 | `2026-12-11-logs-footer` | `/logs`: footer tidak terlihat. Frame scroll-main milik `/status` diperluas ke `/logs`; halaman dipadatkan (filter satu baris, baris tabel 65 px menjadi 34 px, `as <model>` satu baris, ponsel: periode dan tombol Pause satu baris, target sentuh chip dan periode 44 px). Sesi lain menghapus badge label dari semua halaman publik pada menit yang sama sehingga `/logs` kini tanpa `h1` | WebKit 1365x768: tinggi dokumen 1179 px menjadi 768 px dan footer terlihat; pada 8 ukuran viewport 1365x768 sampai 320x568 dokumen tidak menggulir dan footer menempel di bawah. Pager, filter, periode, Pause, state error dan Retry, serta gulir keyboard diuji. Typecheck dan build landing sukses |
| 11-12-2026 | `2026-12-11-logs-title` | Menambah judul `h1` halaman `/logs` sebagai "Logs Server." di `web/landing/src/pages/LogsPage.svelte`; `h1` sekarang tetap satu dan masuk ke toolbar filternya | `npm run typecheck --workspace web/landing` 0 error; `/logs` di `http://127.0.0.1:20128` menampilkan "Logs Server." dan tanpa badge RAP ROUTER; WebKit 1365 dan 375: judul 1 baris, toolbar 160 px dan 130 px, overflow 0, 0 error console |
## 14. Istilah

Hanya istilah yang tidak jelas dari namanya.

| Istilah | Arti |
| --- | --- |
| `micro-USD` | Satuan biaya bilangan bulat (1 USD = 1.000.000); dihitung `crates/engine/src/money.rs` |
| `gateway_settings` | Tabel key-value untuk setelan runtime yang berubah tanpa restart |
| Bansos | Kelas API key `rr_bankey` yang ditampilkan di halaman `/bansos` setelah owner mempublikasikannya dari tab API Keys (slot `gateway_settings.bansos_public_key_id`) |
| Relay | Dua hal berbeda: relay LLM ada di `crates/providers/src/proxy/`; deploy snippet relay edge (Vercel, Cloudflare, Deno) ada di `transport/api/gateway/relay.rs` |
| Fetching | Tab dashboard untuk model dan pengambilan daftar model provider |

## 15. Rujukan

- Dokumen di repo: `docs/prd.md`, `web/dashboard/DESIGN-LANDING.md`; hasil benchmark di `bench/out/report.md` (di-ignore).
- Peta implementasi: `crates/server/src/main.rs`, `crates/server/src/transport/`, `crates/providers/src/`, `crates/engine/src/`, `crates/store/`, `crates/crypto/src/secrets.rs`, `web/dashboard/`, `web/landing/`.
- Skill terkait: `rap`, `pahami`, `ponytail`, `antislop`, `optimize`.
- Tautan luar: `https://github.com/rapdrzky/rust_router_rap` (dikelola rapiariep, tercantum di `Cargo.toml`).
