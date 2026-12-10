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

- **Nama repo:** raprouter (Rap Router).
- **Tujuan:** Gateway self-hosted untuk merutekan API chat OpenAI-compatible dan endpoint native Anthropic ke provider model, dengan dashboard serta pencatatan usage.
- **Jenis:** Aplikasi gateway/API dengan dashboard web.
- **Status:** Rilis menurut `docs/prd.md` bertanggal 08-12-2026; status deployment aktif belum diverifikasi.
- **Pemilik:** rapiariep (`Cargo.toml` authors).
- **Bahasa kode:** Rust, TypeScript/Svelte, JavaScript, Python, Bash.
- **Bahasa dokumentasi:** Indonesia.

## 2. Stack & Versi

| Bagian | Teknologi | Versi dipin | Catatan |
| --- | --- | --- | --- |
| Runtime | Rust / Node.js | Rust 1.100.1 dan Node 22.14.0 teramati lokal; bukan pin repo | Cargo edition 2024; `rustc --version`, `node --version` |
| Package manager | Cargo dan npm | npm lockfile v3; versi Cargo deps pada `Cargo.lock` | npm workspace `web/*` |
| Frontend | Svelte, Vite, Tailwind, TypeScript | manifest: Svelte ^5.35, Vite ^7, Tailwind ^3.4.17, TS ^5.9.3 | Dua app build statis; bukan SvelteKit |
| Backend | Rust, Tokio, Axum, SQLx, SQLite | manifest: Tokio 1, Axum 0.8, SQLx 0.9, SQLite bundled | Workspace 5 crate |
| Test | Cargo unit tests; Playwright dependency | Tidak ada framework versi dipin untuk backend | Test server berada di `crates/server/src/tests/`; belum ada skrip E2E |
| Lint/format | Tidak ada skrip lint/format di manifest | — | Typecheck frontend tersedia |
| CI/CD | GitHub Actions: `.github/workflows/ci.yml` | Node 22 pada job web; Rust stable | Dua job: `rust` (fmt, clippy, test) dan `web` (typecheck, build); hanya CI, tidak ada workflow deploy |
| Deploy target | Binary server + aset statis di disk + SQLite | — | CI tidak membangun atau memublikasikan artefak; `web/dashboard/vite.config.ts` menyebut Docker menyalin `out/static` ke `/app/static`, tetapi Dockerfile tidak ada di repo |

## 3. Perintah Penting

Perintah yang benar-benar dipakai. Salin apa adanya; jangan mengarang.

| Kebutuhan | Perintah | Catatan |
| --- | --- | --- |
| Install | Tidak didefinisikan | Ada `package-lock.json` dan `Cargo.lock`; tidak ada skrip install |
| Jalankan lokal | `npm run dev` | Menjalankan `scripts/dev.mjs`: build UI, build/start gateway, watcher, live reload |
| Test | `npm run test:rust --workspace web/dashboard` | Skrip menjalankan `cargo test --manifest-path ../../Cargo.toml --workspace` |
| Test satu file | Tidak didefinisikan | Sebagian besar test Rust berupa unit test inline |
| Coverage | Tidak didefinisikan | — |
| Lint | Tidak didefinisikan | — |
| Typecheck | `npm run typecheck` | TypeScript dan `svelte-check` untuk dashboard dan landing |
| Build | `npm run build` | Dashboard lalu landing; urutannya penting karena dashboard mengosongkan output |
| Smoke / E2E | `./bench/run.sh` | Benchmark end-to-end gateway vs mock; bukan test suite aplikasi |
| Hash password dashboard | `printf '%s' '…' \| ./target/debug/raprouter --hash-dashboard-password` | Verifier PBKDF2 untuk `RR_DASHBOARD_PASSWORD`; password dibaca dari stdin |

## 4. Peta Arsitektur

Titik masuk dan alur data. Cukup yang menentukan arah perubahan.

```text
crates/server/src/main.rs       → bootstrap config/state/SQLite, routes, middleware, HTTP server
crates/server/src/transport     → dashboard/admin API, gateway routes, halaman statis
crates/engine                   → domain kanonik, auth/kuota, config, validasi upstream
crates/providers                → routing chain, adapter, retry/failover, SSE, response cache
crates/store                    → SQLite schema/repository, runtime settings, usage writer/batch
crates/crypto                   → hash key dan enkripsi rahasia AES-GCM
web/dashboard + web/landing     → dua app Svelte, Vite build ke out/static
web/landing/src/{landing,bansos,status,logs}.html → empat halaman publik dari shell yang sama
crates/server/src/transport/api/public_site.rs     → endpoint baca publik: status, logs, bansos
```

- **Titik masuk proses:** `crates/server/src/main.rs`; binary Cargo `raprouter`.
- **Titik masuk UI:** `/` (Home), `/bansos`, `/status`, `/logs`, `/login` (dua mode: password owner dan kunci API), `/checkapikey` dari `web/landing/src/*.html`; dashboard `web/dashboard/src/main-dashboard.ts`, `main-user.ts`.
- **Sumber kebenaran data:** SQLite `data.db` di state dir; konfigurasi bootstrap dari `RapRouter.toml`/environment; frontend dari source `web/`.
- **Alur gateway:** `POST /v1/chat/completions`, `POST /v1/messages`, dan `GET /v1/models` → auth middleware → proxy/routing engine → adapter upstream → response/SSE → usage batch writer → SQLite.
- **Yang sengaja TIDAK ada:** layanan database/cache eksternal wajib; produksi memakai SQLite lokal; dashboard disajikan sebagai file statis, bukan Node runtime.

## 5. Konfigurasi & Environment

| Variabel | Wajib? | Default | Arti | Rahasia? |
| --- | --- | --- | --- | --- |
| `RAPROUTER_HOME` / `RAPROUTER_STATE_DIR` | Tidak | Root hasil deteksi / `<root>/runtime` | Root aset dan lokasi state | Tidak |
| `RAPROUTER_HOST` / `RAPROUTER_PORT` | Tidak | `127.0.0.1` / `20128` | Bind HTTP server | Tidak |
| `RapRouter.toml`, `RAPROUTER_*` | Tidak | Default config | Bootstrap; Figment membaca TOML lalu env | Dapat memuat rahasia |
| `RAPROUTER_MASTER_KEY` / `secret.key` | Tidak | Kunci file dibuat saat startup | Kunci master rahasia terenkripsi | Ya |
| `RR_DASHBOARD_PASSWORD`, `RR_DASHBOARD_TOKEN` | Tidak | Login dapat memakai token dashboard yang dikelola server | Kredensial dashboard; password menerima plaintext (memunculkan peringatan saat startup) atau verifier `pbkdf2-sha256:` dari `raprouter --hash-dashboard-password` (baca stdin) | Ya |
| `gateway_settings` + env override runtime | Tidak | Nilai profil/default di `crates/store/src/gateway_settings.rs` | Timeout, breaker, cache, backup, retensi; env > SQLite > default | Biasanya tidak |
| `RAPROUTER_ALLOW_PRIVATE_UPSTREAM` | Tidak | Private/loopback upstream ditolak | Opt-in akses upstream internal | Mengubah batas keamanan |
| `RAPROUTER_RELAY_TOKEN` | Ya untuk relay | Tidak ada; relay fail-closed | Shared secret di platform relay; nilai sama disimpan terenkripsi per proxy | Ya |
| `RR_BANSOS_PUBLIC_KEY` | Tidak | Tidak ada key publik | Key bansos yang boleh ditampilkan di halaman `/bansos`; nilainya tidak disimpan di repo | Ya |

- **File konfigurasi:** `RapRouter.toml` opsional (tidak ada saat pemetaan); `.env` ada dan tidak dibaca; `runtime/` memuat state lokal yang tidak boleh disalin ke memori.
- **Rahasia disimpan di:** environment atau file master key/token; rahasia provider/OAuth disimpan terenkripsi di SQLite bila master key tersedia. Jangan menulis nilainya ke memori.

## 6. Kontrak Publik

Yang tidak boleh berubah tanpa migrasi: API, skema, format file, CLI flag.

| Kontrak | Lokasi | Stabilitas | Pemakai |
| --- | --- | --- | --- |
| `POST /v1/chat/completions`, `/v1/messages`, `GET /v1/models` | `crates/server/src/transport/http/gateway.rs` | API publik | Klien gateway |
| `/api/*` dashboard/admin, `/health`, `/ready`, `/metrics` | `crates/server/src/transport/http/` | API dashboard/ops | UI dan operator |
| `GET /api/public/status`, `/api/public/logs`, `/api/public/bansos` | `crates/server/src/transport/api/public_site.rs` | Publik, read-only, rate limit 120/menit per IP | Halaman publik |
| Schema SQLite | `crates/store/migrations/schema.sql` + evolusi `db/schema.rs` | Data persisten; migrasikan perubahan | Server, backup, operator |
| API type declarations | `web/dashboard/src/lib/api/*.d.ts` | Kontrak compile-time; file berlabel generated | Dashboard; perintah regenerasi belum ditemukan |
| File config bundle | `server::infra::config_bundle` | Format versioned (`raprouter-config`, versi 1) | Import/export dashboard |

## 7. Keputusan Aktif

Aturan yang **berlaku sekarang**. Riwayat lengkap dengan tanggal dan bukti disimpan
di `LEARNING.MD` tabel `Rekaman` (`kind = decision`); jangan diduplikasi di sini.

- Runtime settings efektif mengikuti presedensi env > `gateway_settings` SQLite > default profil (`docs/adr/0001-configuration-sources.md`).
- UI build output dipakai dari disk (`static` menunjuk ke `out/static` pada workspace ini); backend mengandalkan `static/index.html` untuk deteksi root (`crates/server/src/infra/paths.rs`).
- Benchmark yang tercatat adalah bukti mesin workstation, bukan bukti target VPS 2 vCPU/2 GB (`docs/benchmarks.md`).

## 8. Preferensi Pemilik

Gaya kerja yang diharapkan, bukan selera teknis.

- **Bahasa balasan:** Bahasa Indonesia.
- **Cara menjawab:** Ringkas, bukti/path konkret.
- **Tingkat kompleksitas yang diterima:** Proporsional, tidak berlebihan.
- **Yang membuat pemilik kesal:** Pertanyaan ulang yang tidak perlu dan klaim tanpa bukti.
- **Sinyal "lanjut":** Permintaan singkat dianggap instruksi langsung.

## 9. Konvensi Kerja

| Aspek | Aturan | Contoh |
| --- | --- | --- |
| Penamaan file | Sumber Rust snake_case; komponen Svelte PascalCase | `gateway_settings.rs`, `HomeTab.svelte` |
| Penamaan commit | Satu baris subjek ringkas Indonesia + body poin | Repo git diinisialisasi 10-12-2026 |
| Lokasi test | Inline test Rust dan `crates/server/src/tests/` | `crates/store/src/db/tests.rs` |
| Ukuran perubahan | Belum ada aturan repo yang ditemukan | — |
| Dokumentasi | Indonesia | `docs/prd.md`, `docs/adr/0001-configuration-sources.md` |

## 10. Status Sekarang

Bagian yang paling sering dibaca sesi berikutnya. Perbarui setiap tugas selesai.

- **Sedang dikerjakan:** Shell dasbor baru: rail flat + appbar (`design-chrome.css`) 10-12-2026. Dashboard berbahasa Inggris + route Inggris 10-12-2026 (legacy 308). Desain dashboard disatukan dengan landing 10-12-2026 (kontrak `web/dashboard/DESIGN-LANDING.md`; dua tema tetap; audit kontras selesai). Login owner 10-12-2026: lima temuan sudah diperbaiki (verifier PBKDF2 + CLI hash, reset throttle saat password benar, `Retry-After` 600 detik, logout 500 saat revoke gagal, pengalihan tanpa sesi ke `/login`) dan `login.html` dashboard dihapus; `/login` kini dua mode (password owner + kunci API). Pusat notifikasi in-app 10-12-2026 sudah jalan: tabel `notifications`, event bus `NotificationEvent`, SSE `/api/notifications/stream`, trigger audit/usage gagal/breaker/startup, lonceng topbar dengan filter dan status baca, serta notifikasi desktop opsional saat tab tersembunyi. Revisi P1 dan P2 audit gateway 10-12-2026 juga sudah selesai. P1: buffer UTF-8 lintas chunk, jendela WIB, ejaan `max_completion_tokens`, cache hanya temperature 0 dengan TTL 0 mati, geo lookup opt-in. P2: header `x-ratelimit-*` dan `x-raprouter-route`, PRD embeddings ditandai belum, parameter Anthropic yang tidak bisa diterjemahkan ditolak 400, serta CI GitHub untuk fmt/clippy/test/typecheck/build. Sebelumnya lease kuota, scheduler backup, cache-control, dan `RAPROUTER_DATABASE_PATH` juga selesai.
- **Berikutnya:** P3 selesai: PRD kini punya tabel selisih implementasi (admin `/api`, key `rr_nokey`/`rr_bankey`, PBKDF2, Svelte 5 + Vite, static non-embed, cache/rate in-memory, IP plaintext, CLI) dan klaim hash IP dihapus. Sisa satu pekerjaan: verifikasi target VPS. HSTS bersyarat sudah diverifikasi bukan kerentanan.
- **Terblokir oleh:** Tidak ada. Repo kini punya git (branch `main`, commit pertama `8699236` 10-12-2026, 365 file); `.gitignore` mengecualikan runtime/, .env, target/, node_modules/, out/.
- **Fitur setengah jadi:** Tidak ada pada redesign publik; halaman status belum punya riwayat uptime historis (hanya uptime proses dan riwayat permintaan).
- **Test/skor yang merah:** Tidak ada. `cargo test --workspace` 477 lulus pada 10-12-2026 setelah helper tes dashboard diberi ConnectInfo loopback dan flag loopback direset; `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `npm run typecheck`, dan `npm run build` hijau.

## 11. Jebakan & Bug yang Sering Kambuh

Hal yang sudah pernah menggigit dan berisiko terulang.

| Gejala | Penyebab | Cara menghindari |
| --- | --- | --- |
| Aset frontend hilang sesudah build gabungan | Build dashboard membersihkan `out/static`; landing harus build sesudahnya | Pertahankan urutan `npm run build` di root `package.json` |
| Prerender landing gagal saat komponen dipecah | Script prerender lama mengompilasi satu file dan mengimpornya langsung dari Node; impor komponen Svelte/TS tidak bisa di-resolve | Prerender memakai `createViteServer` + `ssrLoadModule('/Landing.svelte')` di `web/landing/vite.config.ts` |
| Halaman publik menampilkan angka karangan | Spesifikasi desain memuat contoh metrik seperti 99,99% uptime dan 18,4K req/s | Semua angka diambil dari `/api/public/*`; bila kosong tampilkan state kosong, bukan angka contoh |
| Form login publik punya field email | Backend hanya memverifikasi `RR_DASHBOARD_PASSWORD`; email tidak dipakai | Jangan tampilkan input yang tidak memengaruhi autentikasi; cukup field password |
| Login dashboard lambat beberapa detik di build debug | PBKDF2 600k iterasi dengan SHA-256 tanpa optimasi di profil dev | `[profile.dev.package.sha2/hmac/pbkdf2] opt-level = 3` sudah dipasang di `Cargo.toml` |
| Raster ikon dari SVG gradien buram | ImageMagick merender gradien SVG dengan blur pekat pada ukuran kecil | Simbol brand `icon.svg` memakai warna solid, raster dihasilkan dari render Chromium lalu diturunkan dengan Lanczos |
| Footer tidak menempel bawah walau body 100dvh | Grid dipasang di body, padahal seluruh mount ada di dalam `#app` | Pasang grid `auto 1fr auto` pada `#app`, dan batasi ke `body[data-page="home"]` agar halaman lain tetap scroll normal |
| Headline pecah jadi tiga baris di ponsel | Ukuran font lama lebih lebar dari kontainer; baris pertama tidak mungkin muat | `white-space: nowrap` pada span baris dan font ponsel `clamp(1.25rem, 6.5vw, 2.05rem)`; ukur lebar teks bila mengubahnya |
| Komponen Svelte tanpa `<script>` gagal typecheck | File `.svelte` tanpa blok skrip tidak punya tipe untuk `svelte-check` | Sertakan `<script lang="ts">` kosong atau berisi pada setiap komponen yang diimpor berkas bertipe |
| Menganggap deskripsi PRD sama dengan implementasi | PRD memuat arsitektur aspiratif yang berbeda dari dependency/source saat ini | Cek manifest dan route/source aktual; tandai perbedaan eksplisit |
| Menganggap PRD sama dengan kontrak kode | Route yang dibaca tidak menyediakan `/v1/embeddings`; password dashboard memakai PBKDF2-SHA256, API dashboard berada di `/api/*`, dan key baru memakai `rr_nokey`/`rr_bankey` | Verifikasi route dan implementasi sebelum menyimpulkan fitur atau kontrak (`gateway.rs`, `session.rs`, `keys.rs`, `routes.rs`) |
| Menganggap hasil benchmark workstation membuktikan target produksi | Pengukuran `docs/benchmarks.md` menggunakan Ryzen 5 3500/6 vCPU, 15,5 GiB | Uji terpisah pada VPS target sebelum mengklaim target tercapai |
| Mengasumsikan repo memuat proses deploy | `.github/workflows/ci.yml` hanya menjalankan fmt, clippy, test, typecheck, dan build; tidak ada Dockerfile atau workflow deploy di repo | Perubahan `out/static` lokal (mis. CTA kunci 10-12-2026) hanya berlaku di instance lokal sampai pipeline deploy eksternal membangun ulang; konfirmasi sumber deployment sebelum mengubah proses rilis |
| Relay selalu 403 setelah hardening | Snippet relay fail-closed tanpa `RAPROUTER_RELAY_TOKEN`; token deployer berbeda dari shared token | Isi token bersama saat registrasi/deploy; token disimpan terenkripsi di `proxies.relay_token_sealed` |
| Test backup/restore gagal hanya saat suite paralel | Fingerprint memakai master key proses, bukan `secret.key` per direktori fixture | `key_fingerprint` memakai file per direktori di test kecuali env `RAPROUTER_MASTER_KEY` eksplisit |

## 12. Jangan Dilakukan

Larangan keras. Tulis alasannya singkat supaya tidak dilanggar orang berikutnya.

- **Jangan** membuka atau menyalin `.env`, `runtime/`, key/token, database, atau log rahasia ke memori karena dapat membocorkan kredensial/data pribadi.
- **Jangan** mengaktifkan private upstream tanpa kebutuhan eksplisit karena membuka SSRF ke jaringan internal.
- **Jangan** mengubah kontrak SQLite/API tanpa menilai migrasi dan pemakai.

## 13. Log Sesi

Terbaru di atas. Maksimal 10 entri; yang lebih lama dipadatkan atau dihapus.

| Tanggal | Sesi | Yang dikerjakan | Hasil / verifikasi |
| --- | --- | --- | --- |
| 10-12-2026 | `2026-12-10-hapus-menu-logs` | Entri Logs dihapus dari menu navigasi landing (`links` di `web/landing/src/components/SiteNav.svelte`), sehingga desktop dan menu seluler menampilkan Home, Bansos, Status. Halaman `/logs` dan route-nya tidak dihapus, masih bisa dibuka lewat URL langsung | `npm run typecheck --workspace web/landing` 0 error; build lulus; WebKit 1365 dan 375: nav tanpa link `/logs`, overflow 0, tanpa error console; buka `/logs` langsung: halaman tetap merender (periode 24 jam kosong) |
| 10-12-2026 | `2026-12-10-live-logs` | `/logs` dibatasi 10 baris per halaman (`LIMIT=10`) dan memantau `/api/public/usages/stream` (EventSource): setiap event `usage.row` memicu muat ulang halaman 1 dengan throttle 1,5 detik dan trailing refresh, sehingga baris baru langsung muncul paling atas; polling 5 detik tetap sebagai cadangan, tombol Resume langsung memuat ulang | `npm run typecheck --workspace web/landing` 0 error; build lulus; WebKit 1365: 10 baris, footer "Showing 1 to 10 of 102 requests"; stream `/api/public/usages/stream` terbuka (200, text/event-stream); baris uji yang disisipkan ke DB muncul sebagai baris teratas tanpa interaksi (total 103 -> 103), TTFT "555 ms" dan token "11 + 22 + 33" terender; baris uji dihapus lagi (total 102). Event SSE sungguhan (usage dari gateway) tidak dipicu karena butuh key aktif |
| 10-12-2026 | `2026-12-10-ttft-format` | Kolom Time to first token di `/logs` memakai `fmtDuration`: di bawah 1 detik tampil "N ms", di bawah 60 detik "N sec", di atasnya "N min" (satu desimal, nol desimal dibuang) di `web/landing/src/lib/public-api.ts` dan `LogsPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus; output fungsi diuji langsung: 432→"432 ms", 1000→"1 sec", 1500→"1.5 sec", 12500→"12.5 sec", 59999→"1 min", 90000→"1.5 min", 185432→"3.1 min"; WebKit 1365: kolom tampil "—" karena seluruh baris lama non-stream (`ttft_ms` NULL), overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-shell-css-commit` | design-shell.css dipangkas 866->592 baris (hapus `.dash-app .topbar*`, `.dash-app .band*`, sheet-head, menu akordeon; tick-sub retarget ke `.band-nav .tick-sub`); git init + commit pertama 365 file dengan .gitignore aman (runtime/.env/target/node_modules/out tidak masuk) | typecheck 0 error, build lulus; WebKit: rail 248px, item aktif crimson, appbar 56, overflow 0, 0 error console; `git status` bersih |
| 10-12-2026 | `2026-12-10-shell-rombak` | Rombak total header+sidebar dasbor (pilihan owner: rail flat tanpa grup): `design-chrome.css` baru (rail 248px brand+versi+search+11 item flat 42px+endpoint card+Theme/Sign out; collapse 72px; sheet mobile modal), Topbar jadi appbar 56px (toggle, kicker Console+judul, status, search, notif); `dash.submenu` dihapus, label toggle viewport-aware, toast tema ke Inggris | typecheck 0 error, build lulus; WebKit: desktop/collapse 72px/sheet 375px (fokus masuk, Esc tutup, klik item tutup+navigate), rail item & focus ring crimson 2px, dua tema overflow 0, palette & notifikasi jalan, 0 error console |
| 10-12-2026 | `2026-12-10-dash-english` | Dashboard owner+user dialihkan ke bahasa Inggris penuh dan route dashboard jadi slug Inggris (overview, providers, fetching, proxies, prices, api-keys, prompt, footer, playground, settings, audit, rapiariep); slug Indonesia/legacy 308-redirect; label notifikasi backend, judul notifikasi lama di DB (backfill di startup), format angka en-US, nama bulan/hari | 9 subagent terjemahan; `npm run typecheck` 0 error, `npm run build` lulus; `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace` hijau; WebKit+Chromium: 11 tab berbahasa Inggris, URL/menu/title benar, `/ringkasan`->`/overview` 308, notifikasi lama ikut Inggris |
| 10-12-2026 | `2026-12-10-desain-dash-landing` | Rombak total desain dashboard memakai bahasa landing (espresso/crimson/ivory): 10 subagent + 1 reviewer; kontrak di `web/dashboard/DESIGN-LANDING.md`; token (dark+light), tekstur kanvas, shell, primitives, overview, keys, providers/fetching, playground, user, misc tabs; perbaikan pasca-audit: `--accent-ink` untuk teks crimson kecil, `--shadow-float` adaptif light, radius kontrol 10px, kalender & flow-count kontras | `npm run typecheck` 0 error, `npm run build` lulus; WebKit: /ringkasan dark+light overflow 0 tanpa error console (kecuali SSE cancelled saat navigasi); audit mobile 375px ke-11 tab: overflow horizontal 0, tak ada elemen di luar viewport; badge `openai_compatible` di kartu provider tak lagi terpotong keras dan endpoint panjang dibungkus penuh di ≤640px; ikon brand dashboard (sidebar desktop, rail terlipat, sheet mobile, mode user) memakai `/brand-mark.png` yang sama dengan landing, bukan SVG placeholder |
| 10-12-2026 | `2026-12-10-format-logs` | Format sel tabel `/logs`: Timestamp menjadi "DD-MM-YYYY, HH:MM:SS" (koma antara tanggal dan jam) dan Tokens menjadi "in + out + cached" (tanda plus, bukan slash) di `web/landing/src/pages/LogsPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus; WebKit 1365: baris terbaca "08-12-2026, 01:07:06" dan "898 + 457 + 314", overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-kolom-logs` | Tabel `/logs` disusun ulang menjadi enam kolom: Timestamp, Model, Status, Latency, Time to first token, Tokens (in + out + cached). Kolom Request ID dihapus, begitu pula Provider dan Mode; `GET /api/public/logs` kini mengembalikan `timestamp, model, status_code, latency_ms, ttft_ms, prompt_tokens, completion_tokens, cached_tokens` tanpa `id`/`key_masked`/`provider`/`tokens`/`is_stream`. CSS `td.id` mati dihapus | `cargo fmt --check`, `clippy -p server -D warnings`, `cargo test -p server --lib` 244 lulus (test logs diperbarui: ttft null, token split, id/key tidak ada), build landing + typecheck lulus; gateway restart; API `period=all` mengembalikan field baru; WebKit 1365: 25 baris, header tepat enam kolom, "08-12-2026 01:07:06", TTFT "—" untuk baris non-stream, token "898 / 457 / 314"; overflow 0, tanpa error console; 375: tabel tetap bisa digeser horizontal (min-width 880 bawaan) |
| 10-12-2026 | `2026-12-10-placeholder-kunci` | Placeholder key diganti: `/checkapikey` menjadi "Enter your apikey here" (sebelumnya "Enter your Rap Router API key") di `web/landing/src/pages/KeyCheckPage.svelte`, dan mode API key di `/login` menjadi "rr_nokey_xxx" (sebelumnya "rr_nokey_…") di `web/landing/src/pages/OwnerLoginPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus, teks lama hilang dari bundle; WebKit 1365: kedua halaman menampilkan placeholder baru, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-badge-inspect` | Badge halaman `/checkapikey` menjadi "RAP ROUTER • CHECK FOR INSPECT" (sebelumnya "RAP ROUTER • CHECK API KEY") di `web/landing/src/pages/KeyCheckPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus, teks lama hilang; WebKit 1365 dan 320: badge terbaca "RAP ROUTER • CHECK FOR INSPECT", tidak terpotong, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-label-inspect` | Label kolom input di `/checkapikey` menjadi "Paste to inspect" (sebelumnya "API Key to Inspect"); CSS `.field > span` menampilkannya sebagai "PASTE TO INSPECT" | `npm run typecheck --workspace web/landing` 0 error; build lulus, label lama hilang; WebKit 1365 dan 320: label terender "PASTE TO INSPECT", tidak terpotong, placeholder "Enter your Rap Router API key" tetap, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-hapus-judul-keycheck` | Menghapus h1 "Check API Key" dan lede "Inspect real-time quota, rate limits, and model permissions for a gateway key." di `web/landing/src/pages/KeyCheckPage.svelte`, sehingga kartu inspector langsung di bawah badge | `npm run typecheck --workspace web/landing` 0 error; build lulus, kedua teks hilang dari bundle; WebKit 1365 dan 320: h1 null, lede hilang, jarak badge ke kartu 36 px, overflow 0, input tetap tampil, tanpa error console. Catatan: halaman kini tanpa h1 (judul tab tetap "Check API Key | Rap Router") |
| 10-12-2026 | `2026-12-10-badge-keycheck` | Badge halaman `/checkapikey` menjadi "RAP ROUTER • CHECK API KEY" (sebelumnya "KEY INSPECTOR • VIRTUAL CREDENTIALS") di `web/landing/src/pages/KeyCheckPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus, "VIRTUAL CREDENTIALS" hilang dari bundle; WebKit 1365 dan 320: badge terbaca "RAP ROUTER • CHECK API KEY", tidak terpotong, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-hint-login-user` | Hint ganti mode di halaman `/login` pada mode Password (owner) menjadi "Use apikey for user login" (sebelumnya "Have an API key? Sign in as a user.") di `web/landing/src/pages/OwnerLoginPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; build lulus, teks lama hilang; di WebKit: mode key menampilkan "Use password for owner login", klik hint berpindah ke mode Password dengan hint "Use apikey for user login", klik lagi kembali; kedua hint tidak terpotong, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-hint-login` | Hint ganti mode di halaman `/login` pada mode API key menjadi "Use password for owner login" (sebelumnya "Gateway owner? Use the admin password.") di `web/landing/src/pages/OwnerLoginPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; `npm run build --workspace web/landing` lulus; di WebKit `http://127.0.0.1:20128/login`: hint terbaca "Use password for owner login", klik hint berpindah ke mode Password dengan hint "Have an API key? Sign in as a user.", overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-resource-status` | Menambah pemakaian CPU dan RAM server di halaman Status: sampler `/proc` di `crates/server/src/infra/sysinfo.rs` (5 detik; CPU = delta 8 field `cpu`, RAM = `MemTotal - MemAvailable`; non-Linux tidak menampilkan tile), field `resources` di `/api/public/status`, dua tile baru, grid metrik jadi 3 kolom | `cargo fmt --check`, `clippy -p server -D warnings`, `cargo test -p server --lib` 244 lulus (termasuk 3 test parser), typecheck dan build landing lulus; restart gateway: `resources` `{cpu_percent 34.4, cpu_cores 6, mem 7.93/16.69 GB}` cocok dengan `/proc` (RAM 47,1% vs tile 48,5%); WebKit 1365/375: 6 tile, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-uptime-status` | Halaman Status diubah jadi status uptime server: tabel `server_runs` (satu baris per proses, heartbeat 60 detik, diakhiri end_run saat shutdown), `store::uptime` (collapse/day_buckets), `/api/public/status` diganti (`status`, `uptime_secs`, `started_at`, `server_latency_ms`, `days` 30 hari WIB); metrik request dipindah ke halaman Logs; StatusPage + public-api + meta status.html ditulis ulang | `cargo fmt --check`, `clippy -D warnings`, `cargo test -p store --lib uptime` 5 lulus, `cargo test -p server --lib public_site` 3 lulus, `cargo test -p store -p server --lib` 241+60 lulus; typecheck dan build landing lulus; gateway di-restart, API mengembalikan `days` 30 dengan 29 hari no-data; halaman diverifikasi WebKit 1365/375: judul, empat tile, 30 bar, subsistem Server/Database, overflow 0, tanpa error console |
| 10-12-2026 | `2026-12-10-judul-bansos` | Halaman Bansos: judul menjadi "Bansos Daily." (sebelumnya "Bansos API access.") dan paragraf pengantar "Public community credentials provided by the platform owner..." dihapus, sehingga kartu langsung di bawah judul; keduanya di `web/landing/src/pages/BansosPage.svelte` | `npm run typecheck --workspace web/landing` 0 error; `npm run build --workspace web/landing` lulus; di WebKit pada lebar 1365 dan 320 judul terbaca, pengantar hilang, jarak judul ke kartu 41 px dan 38 px, overflow 0, tanpa error console; CTA kunci halaman Home tetap ada |
| 10-12-2026 | `2026-12-10-perbaikan-login-owner` | Memperbaiki lima temuan login owner: verifier PBKDF2 dengan `--hash-dashboard-password` (plaintext masih diterima, diberi peringatan), reset throttle saat password benar, `Retry-After` mengikuti jendela 600 detik, logout 500 saat revoke gagal, pengalihan tanpa sesi ke `/login`; `login.html` dashboard dihapus (diarsipkan di `.backup/`) dan `/login` jadi dua mode | `cargo test -p engine --lib auth` 12 lulus; `cargo test -p server --lib` filter pages/proxies/routes 32 lulus; `npm run typecheck` dan `npm run build` lulus; smoke instance: `/ringkasan` 302 ke `/login`, lima gagal 401 lalu 429 `retry-after: 600`, reset lewat unified sign-in, logout mencabut cookie, env plaintext memunculkan WARN; Chromium memuat dua mode dan logout kembali ke `/login`; hardening dari review subagent: verifier rusak fail-closed, PBKDF2 lewat `spawn_blocking` + semaphore 2, guard fail-closed tanpa ConnectInfo, redirect `/login` hanya saat password aktif |
| 10-12-2026 | `2026-12-10-notifikasi` | Menambah pusat notifikasi in-app: tabel `notifications`, SSE live, trigger audit/usage gagal/breaker/startup, panel lonceng topbar, filter baca, notifikasi desktop opsional | `cargo test -p store` 55 lulus, `cargo test -p providers breaker` 5 lulus, `npm run typecheck` dan `npm run build` lulus; API, SSE, filter, tandai baca, navigasi, dan layout mobile 375px diverifikasi di Chromium |
| 10-12-2026 | `2026-12-10-cta-kunci` | CTA kunci di kartu kode halaman Home menjadi "Need a Key? Get your Key Here →" dan diarahkan ke `https://t.me/raproutercommunity` (sebelumnya `/checkapikey`) | `npm run typecheck --workspace web/landing` 0 error; `npm run build --workspace web/landing` lulus; tautan terbaca di WebKit dan Chromium pada lebar 320 sampai 1920, 1 baris, overflow 0, tab Rust/Python berfungsi; `t.me/raproutercommunity` menjawab 200 |
| 10-12-2026 | `2026-12-10-audit-gateway` | Audit menyeluruh gateway dengan membaca kode: hot path `proxy/`, auth, router, store, crypto, middleware, PRD | Tanpa build/test/benchmark. Temuan: 4 adapter streaming memakai `from_utf8_lossy` per chunk, jendela waktu UTC vs WIB di halaman publik, `max_completion_tokens` dilipat ke `max_tokens`, cache tanpa gate temperature, geo lookup ke ip-api.com, HSTS tanpa syarat. Dua subagent audit (permukaan admin, fidelity adapter) gagal karena error transport model dan tidak mengembalikan laporan |
| 10-12-2026 | `2026-12-10-inspeksi-login-owner` | Memeriksa login owner (`POST /api/login`, `dashboard_login`, session cookie `rap_dash`, guard, dua form login, cakupan test) dengan 4 subagent; 3 gagal karena error transport model, 1 (cakupan test) selesai | Hanya membaca kode, tanpa build/test. Temuan terverifikasi: throttle login tidak direset saat sukses dan `Retry-After: 300` tidak cocok dengan jendela 600 detik; `serve_dashboard` mengalihkan ke `/` bukan `/login`; `login.html` (dashboard) tidak tertaut dari mana pun; cakupan test 12 teruji, 4 parsial, 16 tidak ada dari 32 perilaku. Belum ada kode yang diubah |
| 09-12-2026 | `2026-12-09-hero-two` | Headline final 2 baris: One Endpoint Smart Routing / High Speed Upstream; ukuran font kembali penuh dan override tinggi dirapikan | Typecheck dan build lulus; 2 baris, overflow 0, satu layar di 320x480 sampai 1920x1080 |
| 09-12-2026 | `2026-12-09-hero-revisi` | Revisi headline: One Endpoint. / Smart Routing. / High Speed Upstream; escape kurawal `use async_openai::{...}` yang mematahkan build | Typecheck dan build lulus; 3 baris, overflow 0, satu layar di 320x480 sampai 1920x1080 |
| 09-12-2026 | `2026-12-09-hero-three` | Headline menjadi 3 baris: One Endpoint / Smart Routing / High Speed Upstream; kompensasi tinggi font dan kartu kode | Typecheck dan build lulus; 3 baris, overflow 0, satu layar di 320x480 sampai 1920x1080 |
| 09-12-2026 | `2026-12-09-hero-upstream` | Mengganti badge menjadi UNIFIED MULTIPLE MODERN MODELS dan headline menjadi One Endpoint x Smart Routing x Faster Upstream; meng-escape kurawal contoh Rust agar build lolos | Typecheck dan build lulus; 2 baris, overflow 0, dan satu layar terverifikasi di 320 sampai 1920 |
| 09-12-2026 | `2026-12-09-badge-models` | Mengganti badge hero menjadi RAP ROUTER • HAVE MULTI MODERN MODELS (tanpa versi) | Typecheck dan build lulus; badge terverifikasi di 320 sampai 1920; headline tetap 2 baris dan satu layar |
| 09-12-2026 | `2026-12-09-footer-stack` | Mengganti baris metrik footer menjadi teks statis Svelte, Rust, Brain di semua halaman publik | Typecheck dan build lulus; teks terbaca sama di enam halaman; satu layar Home tetap 0 diff di 375x812 dan 1365x900 |
| 09-12-2026 | `2026-12-09-hero-copy` | Mengganti badge menjadi MULTI MODELS ROUTER dan headline menjadi dua baris: One Endpoint. Smart Routing. / Zero Downtime. | Typecheck dan build lulus; 2 baris tanpa overflow di 320 sampai 1920; satu layar tetap 0 diff |
| 09-12-2026 | `2026-12-09-landing-fold` | Membuat landing satu layar: hero flex, footer ringkas untuk Home, kartu kode mini, grid `#app`, dan media query tinggi | `npm run build` dan `npm run typecheck` lulus; scrollHeight = clientHeight dan footer di dasar viewport pada 320x480 sampai 1920x1080; halaman lain tetap scroll normal |
| 09-12-2026 | `2026-12-09-responsive-landing` | Memperbaiki responsive landing (breakpoint 980/880/720/640/560/420/360), membangun footer terpadu dengan status bar dan kolom nav, mengekstrak ikon `Sharingan.svelte` | `npm run build` dan `npm run typecheck` lulus; overflow 0 di keenam halaman pada 320/375/768/1024/1365; target sentuh menu 44 px; footer muncul konsisten di semua halaman |
| 09-12-2026 | `2026-12-09-auth-publik` | Menambah halaman Owner Login dan Check API Key pada site publik; route `/login` dan `/keycheck`; tautan nav diarahkan ke halaman baru | Typecheck dan build lulus; login salah ditolak, login benar mengarah ke `/ringkasan` dengan cookie; inspector menampilkan kuota, RPM, dan model dari key nyata; overflow mobile 0 |
| 09-12-2026 | `2026-12-09-perbaikan` | Memperbaiki fingerprint backup, exit startup, kuota token UI, storage fallback, expiry key sesi, endpoint Codex OAuth, dan relay token end-to-end | `cargo test --workspace` hijau; `npm run typecheck` dan `npm run build` hijau; UI kuota diverifikasi di browser |
| 09-12-2026 | `2026-12-09-redesign-publik` | Redesign Home, Bansos, Status, Logs dengan palet espresso/crimson/ivory; menambah endpoint publik status/logs/bansos; route `/bansos`, `/status`, `/logs` | `npm run build` dan `npm run typecheck` lulus; `cargo test -p server --lib` 226 lulus; visual diverifikasi di Chromium/WebKit termasuk mobile, state kosong/loading/error, filter, pagination, copy key |
| 09-12-2026 | `2026-12-09-pahami-raprouter` | Membaca skill rap/pahami dan memetakan backend, frontend, route/security, SQLite, konfigurasi, tooling, serta gap PRD | Source, manifest, dan docs dibaca; tidak menjalankan build, typecheck, test, atau benchmark; deployment/CI eksternal belum diverifikasi |

## 14. Istilah

Hanya istilah yang tidak jelas dari namanya.

| Istilah | Arti |
| --- | --- |
| `micro-USD` | Unit biaya integer yang dicatat gateway, bukan floating point (`engine/src/money.rs`) |
| `gateway_settings` | Tabel SQLite untuk setting runtime yang dapat diubah tanpa restart |
| `Bansos` | Kelas API key komunitas (`rr_bankey`); halaman `/bansos` menampilkannya hanya bila `RR_BANSOS_PUBLIC_KEY` diisi |

## 15. Rujukan

- Dokumen di repo: `docs/prd.md`, `docs/benchmarks.md`, `docs/adr/0001-configuration-sources.md`.
- Peta implementasi: `crates/server/src/main.rs`, `crates/server/src/transport/http/`, `crates/engine/`, `crates/providers/`, `crates/store/`, `crates/crypto/`, `web/dashboard/`, `web/landing/`.
- Skill terkait: `.agents/skills/rap/SKILL.md`, `.agents/skills/pahami/SKILL.md`.
- Tautan luar: Tidak diperlukan untuk pemetaan ini.
