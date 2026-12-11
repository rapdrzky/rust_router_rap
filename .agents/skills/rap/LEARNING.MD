# LEARNING.MD

Pusat pembelajaran berkelanjutan rap. **File ini satu-satunya sumber kebenaran**:
setiap pelajaran adalah satu baris di tabel `Rekaman`. Tidak ada blok turunan dan
tidak ada file pendamping; status dihitung saat diminta, tabelnya tidak diduplikasi.

## Prinsip

- Catat hanya yang **teruji atau signifikan**; jangan menumpuk.
- Teknik berhasil di ≥ 2 sesi berbeda → pola stabil.
- Pola stabil yang terulang di ≥ 3 sesi → dipromosikan permanen ke `SKILL.md`.
- Kegagalan berulang → anti-pola yang dihindari.
- Versi skill hanya naik dengan bukti, tidak pernah tanpa bukti.
- Status dihitung, bukan diingat model.

## Cara mencatat

Tambahkan satu baris ke tabel `Rekaman` dengan enam kolom:

```
| <kind> | <skill atau -> | <id-sesi> | <DD-MM-YYYY> | <yang terbukti> | <bukti konkret> |
```

- `kind`: `lesson`, `anti-pattern`, `preference`, atau `decision`.
- `session`: id unik per sesi (mis. `2026-11-29-audit`). Pengulangan di sesi yang
  sama **tidak** dihitung sebagai bukti baru; hanya sesi berbeda yang menaikkan status.
- `date`: `DD-MM-YYYY`, harus tanggal kalender yang nyata.
- `evidence`: apa yang bisa diperiksa untuk membuktikan klaimnya.

## Siklus per tugas

1. **Serap**: catat keputusan, koreksi pemilik, dan kegagalan saat terjadi.
2. **Rekam**: tambah satu baris per pelajaran, dengan bukti yang bisa diperiksa.
3. **Periksa**: hitung ulang status dari tabel; `lesson` yang muncul di 2 sesi
   berbeda berarti `stable`, 3 sesi berarti `promote`.
4. **Promosikan**: baris berstatus `promote` dipindahkan ke `SKILL.md` terkait,
   lalu barisnya dihapus dari tabel agar tidak dipromosikan dua kali.

## Rekaman

| Kind | Skill | Session | Date | Text | Evidence |
| --- | --- | --- | --- | --- | --- |
| preference | rap | 2026-11-29-growth | 29-11-2026 | Fungsi CLI sebaiknya mengembalikan exit code, bukan memanggil process.exit, agar perilaku error bisa diuji tanpa spawn proses. | Pengalaman 29-11-2026: alat internal dengan pola ini bisa diuji lewat unit test; tetap berlaku sebagai pedoman meski alatnya sudah dihapus. |
| preference | rap | 2026-11-29-growth | 29-11-2026 | Lebih baik menghapus duplikasi daripada menyinkronkannya: satu sumber kebenaran mengalahkan dua salinan yang harus dijaga konsisten. | Pengalaman 29-11-2026: blok turunan 4,6 KB yang menduplikasi tabel dihapus, bukan disinkronkan. |
| preference | rap | 2026-11-29-audit | 29-11-2026 | Jangan menambah alat atau otomasi untuk memelihara catatan; catatan harus bisa dipelihara tanpa perintah tambahan. | Pengalaman 29-11-2026: alat rap.mjs dihapus karena tidak dipakai CI/build dan tabel bisa dirawat langsung. |
| lesson | rap | 2026-11-29-growth | 29-11-2026 | Format tanggal di ledger dan memory harus sama DD-MM-YYYY, dan validator harus menolak tanggal yang tidak ada di kalender. | Parser menerima DD-MM-YYYY, menolak 31-02-2026; 25 baris dikonversi. |
| preference | rap | 2026-11-29-growth | 29-11-2026 | Jangan memakai file sidecar seperti JSONL untuk data yang bisa hidup di markdown; satu file yang terbaca manusia lebih disukai. | Pemilik meminta experience.jsonl dihapus; sumber kebenaran dipindah ke tabel Rekaman di LEARNING.MD. |
| anti-pattern | rap | 2026-11-29-growth | 29-11-2026 | Memverifikasi ambang promosi tanpa membersihkan rekaman simulasi akan menggelembungkan status secara permanen. | Rekaman session s2-sim membuat anti-pola menjadi stable; dihapus lalu ledger diregenerasi. |
| lesson | rap | 2026-11-29-growth | 29-11-2026 | Aturan pertumbuhan yang hanya ditulis di SKILL.md tidak menambah kompetensi; harus ada ledger berbasis file yang bisa diperiksa dan status yang dihitung mesin. | autolearn=false dan memory.backend=off; LEARNING.MD sebelumnya template kosong, sehingga klaim 'selalu belajar' tidak punya mekanisme. |
| decision | - | 2026-11-29-audit | 29-11-2026 | Skill pihak ketiga yang filenya diregenerasi disembunyikan lewat skills.manualSkills, bukan lewat frontmatter SKILL.md. | tiga stub Orca tetap tidak terlihat setelah config global diubah. |
| decision | - | 2026-11-29-audit | 29-11-2026 | graphify dihapus karena tidak ada input yang memicunya di repo ini. | Tanpa PDF, korpus besar, atau tree-sitter; 29 KB murni biaya konteks. |
| decision | - | 2026-11-29-audit | 29-11-2026 | Skill bawaan rap disimpan di .agents/skills/<nama>/SKILL.md; lokasi lama .omp/skills/rap/ (custom directory) sudah tidak berlaku sejak migrasi. | Glob .agents/skills/*/SKILL.md menemukan 7 skill pada 09-12-2026; direktori .omp sudah tidak ada. |
| decision | - | 2026-11-29-audit | 29-11-2026 | Folder deploy/ dihapus karena duplikat mati dari composite action. | Grep menunjukkan hanya komentar usage yang menyebutnya. |
| decision | - | 2026-11-29-audit | 29-11-2026 | TARGET_REF dipakai di job image dan deploy agar checkout tidak memakai refs/pull/<n>/merge. | Kedua job memakai actions/checkout ref: env.TARGET_REF. (Verifikasi 09-12-2026: tak ada TARGET_REF di working tree, HEAD, maupun riwayat — bukti lama tak diperiksa-bisa; artefak sebelum restructure 08-12-2026.) |
| decision | - | 2026-11-29-audit | 29-11-2026 | Production hanya deploy dari pull request yang di-merge ke main, ditambah approval environment. | cd.yml resolve guard merged == true + environment production. (Verifikasi 09-12-2026: cd.yml tak pernah ada di repo — `git log --all -- '*cd.yml'` kosong; bukti lama tak diperiksa-bisa.) |
| preference | - | 2026-11-29-audit | 29-11-2026 | Verifikasi harus berbasis bukti yang dijalankan, bukan klaim. | Setiap perubahan diverifikasi dengan lint, test, dan skill list. |
| preference | - | 2026-11-29-audit | 29-11-2026 | Tidak mau kompleksitas berlebih untuk proyek kecil; solusi harus proporsional dengan ukuran repo. | Dependabot, lcov reporter, dan provenance dibatalkan atas permintaan pemilik. |
| preference | - | 2026-11-29-audit | 29-11-2026 | Bahasa Indonesia; permintaan singkat adalah instruksi untuk dieksekusi, bukan untuk ditanyakan ulang. | Berlaku konsisten sepanjang sesi. |
| lesson | superpower | 2026-11-29-audit | 29-11-2026 | Berguna untuk pekerjaan multi-langkah, tetapi biaya konteksnya tidak sepadan di repo kecil sehingga cukup dipanggil manual. | Diberi hide: true; tidak dipanggil pada sesi ini. |
| lesson | ponytail | 2026-11-29-audit | 29-11-2026 | Larangan eksplisit memotong validasi atau keamanan mencegah tafsir minimalis yang berbahaya. | Dipakai saat memangkas dead code .catch(() => {}) di index.js. |
| lesson | antislop | 2026-11-29-audit | 29-11-2026 | Aturan bernomor membuat larangan bisa dirujuk dari skill lain sehingga tidak perlu diulang. | humanize mendelegasikan R-02/R-15/R-16/R-17/R-18 ke antislop. |
| lesson | humanize | 2026-11-29-audit | 29-11-2026 | Cakupan humanize tidak bisa dipangkas menjadi ringkasan antislop karena pola sintaksis dan retorisnya mayoritas tidak punya padanan. | Perbandingan aturan: 4 kelompok beririsan (R-02; R-15; R-16; pasangan R-17/R-18), mencakup 5 ID antislop dari 26 pola humanize. |
| lesson | optimize | 2026-11-29-audit | 29-11-2026 | Rubrik 0-5 dengan jangkar membuat penilaian bisa dibandingkan antar sesi, tetapi harus didahului pemindaian pahami agar tidak ada dua prosedur paralel. | Aturan berdiri sendiri dihapus, diganti rujukan ke pahami. |
| lesson | pahami | 2026-11-29-audit | 29-11-2026 | Memaksa menyebut minimal tiga hal yang belum diverifikasi mencegah laporan pemahaman yang terlalu percaya diri. | Struktur repo dipetakan tanpa klaim berlebih. |
| anti-pattern | - | 2026-11-29-audit | 29-11-2026 | Menganggap scanner skill menemukan folder bersarang tanpa mendaftarkan path induknya. | Saat masih memakai .omp/config.yml, skill di rap/<nama>/ tidak terdeteksi sampai skills.customDirectories diisi; kini .agents/skills dipindai langsung. |
| anti-pattern | - | 2026-11-29-audit | 29-11-2026 | Mengedit file yang diregenerasi tool lain seolah file itu milik sendiri. | hide: true pada stub skill Orca hilang sendiri; harus pakai skills.manualSkills. |
| anti-pattern | - | 2026-11-29-audit | 29-11-2026 | Menyatakan dua skill duplikat tanpa membandingkan daftar aturannya lebih dulu. | Klaim humanize duplikat antislop salah; hanya 4 kelompok beririsan (R-02, R-15, R-16, pasangan R-17/R-18), mencakup 5 ID dari 26 pola humanize. |
| anti-pattern | - | 2026-11-29-audit | 29-11-2026 | Mengganti teks dengan node -e "...s.replace(...$1...)": backslash di dalam double-quote shell termakan dan pola \\. bisa mencocokkan backtick atau slash. | Dua file skill (rap/SKILL.md, LEARNING.MD) rusak dan harus ditulis ulang dari isi asli. |
| lesson | pahami | 2026-11-29-pahami | 29-11-2026 | Catatan sesi basi (catatan lint, daftar modul, jumlah test) harus dikoreksi saat pemahaman, bukan dibiarkan; status working tree termasuk fakta yang perlu dicatat. | MEMORY menyebut jumlah test backend 54 padahal nyata 37; eslint mencatat mengabaikan qa/deploy yang sudah tidak ada. |
| lesson | pahami | 2026-12-09-pahami | 09-12-2026 | PRD adalah aspirasi, bukan fakta repo: rekonsiliasikan klaim §7/§11/§16/§17 dengan manifest sebelum dipakai sebagai konteks, dan catat semua simpangan. | PRD menyebut SvelteKit/rust-embed/moka/governor/argon2/cd.yml/deploy/; realita: Svelte5+Vite, serve dari disk, cache+ratelimit buatan sendiri, pbkdf2, hanya ci.yml, deploy/ dihapus (git log 00d4cd9). |
| lesson | pahami | 2026-12-09-pahami | 09-12-2026 | Benchmark repo (docs/benchmarks.md) adalah bukti performa yang jauh lebih tepercaya daripada tabel target PRD: selalu rujuk hasil terukur + batasannya. | docs/benchmarks.md commit 4634a67 08-12-2026 (entri lama menulis "f244ddc" — salah tulis, dikoreksi 09-12-2026; f244ddc tidak menyentuh benchmarks.md): overhead p99 2,09 ms, RSS idle 20,9 MiB, binary 21,13 MiB; lewati saja tabel target PRD §5. |
| lesson | rap | 2026-12-09-audit | 09-12-2026 | Untracked di root repo (favicon.ico, rr-shot.tmp.mjs) hampir selalu sampah proses: build membaca aset dari web/shared-public, bukan root; cek dulu siapa yang merujuk sebelum ikut meng-commit. | favicon.ico root berbeda md5 dari web/shared-public/favicon.ico; tidak ada rujukan; rr-shot.tmp.mjs skrip screenshot ad-hoc dengan path /tmp. |
| lesson | - | 2026-12-09-audit | 09-12-2026 | Daftar perintah di memori wajib diverifikasi ke manifest sebelum dipercaya: perintah test yang dirujuk tanpa target ([[test]] tak ada) dan path test keliru lolos beberapa sesi tanpa pernah dijalankan. | `cargo test -p server --test proxy` gagal karena tak ada [[test]]; test sebenarnya unit test di crates/server/src/tests/ (17 file via #[cfg(test)] lib.rs). |
| lesson | - | 2026-12-09-pahami | 09-12-2026 | Rujukan lokasi kode di memori harus dicek silang ke grep sebelum dipakai sebagai petunjuk debugging. | Guard SSRF tertulis di providers/src/proxy/guards.rs, aktual di crates/engine/src/upstream.rs:82; guards.rs tak memuat logika SSRF. |
| lesson | - | 2026-12-09-perbaikan | 09-12-2026 | Fingerprint master key untuk manifest backup harus mengikuti kunci per direktori fixture di test; memakai kunci proses membuat restore test saling menimpa dan gagal flaky. | `cargo test -p server` gagal 3 test backup dua kali; setelah `key_fingerprint` membaca `secret.key` per direktori (kecuali env eksplisit), `cargo test --workspace` hijau. |
| decision | - | 2026-12-09-perbaikan | 09-12-2026 | Relay bersifat fail-closed dan memakai shared token terpisah dari token deployer; token disimpan terenkripsi per proxy dan tidak pernah dikirim ke upstream. | `proxies.relay_token_sealed` + `x-relay-token` pada `send_with_retry`; test `generated_relays_fail_closed...` dan `send_with_retry_sends_relay_token...` lulus. |
| lesson | - | 2026-12-09-perbaikan | 09-12-2026 | Akses `localStorage` di module scope frontend wajib dibungkus try/catch; `SecurityError` membuat modul gagal dimuat dan dasbor blank. | `dash.svelte.ts` memakai helper `storedPreference`; dasbor tetap render di Chromium dengan `Storage.prototype.getItem` yang melempar error. |
| anti-pattern | - | 2026-12-10-audit-gateway | 10-12-2026 | Subagent audit dengan cakupan 20 file atau lebih gagal sebelum menulis jawaban karena retry budget model habis; pecah audit menjadi irisan 3 sampai 5 file dan minta laporan segera setelah selesai membaca. | `AdminSurfaceAudit` berjalan 38m54s (70 read) dan `AdapterFidelityReview` gagal dua kali dengan `Retry budget exhausted`; tidak ada temuan yang kembali ke sesi induk. |
| lesson | - | 2026-12-10-cta-kunci | 10-12-2026 | Perubahan yang hanya menyentuh `web/landing` cukup diverifikasi dengan perintah per-workspace (`npm run typecheck` dan `npm run build` dengan `--workspace web/landing`); build landing memakai `emptyOutDir: false` sehingga aset dashboard di `out/static` tidak terhapus. | Typecheck 0 error dan build 1,46 detik; `index.html`, `login.html`, `user.html` milik dashboard tetap ada setelah build landing. |
| decision | rap | 2026-12-11-pahami-raprouter | 11-12-2026 | Memori rap disimpan di `.agents/skills/rap/MEMORY.MD`; riwayat dari `MEMORY.MD` di root repo tidak dilanjutkan. | Pemilik memilih mulai bersih saat `/skill:pahami` 11-12-2026; file root sudah terhapus di working tree dan masih ada di commit `23ad999`. |
| decision | - | 2026-12-11-logs-footer | 11-12-2026 | Footer halaman publik yang lebih tinggi dari viewport dipinkan dengan frame nav + footer tetap dan `main` yang menggulir; `/logs` masuk frame itu dan dipadatkan, bukan membiarkan dokumen menggulir. | `body.site:is([data-page="status"], [data-page="logs"])` di `web/landing/src/public.css`; WebKit 1365x768: tinggi dokumen `/logs` 1179 px sebelum, 768 px (tinggi viewport) sesudah. |
| lesson | rap | 2026-12-11-pahami-2 | 11-12-2026 | HEAD bisa bergerak di tengah sesi karena commit dari sesi lain; baca ulang `git log`/`git status` sebelum melaporkan jumlah perubahan atau memakai laporan diff dari subagent sebagai fakta. | Sesi 11-12-2026: `git status` awal 112 entri di HEAD `23ad999`; beberapa menit kemudian HEAD `5bf8600` dan hanya `web/landing/src/public.css` (+12) kotor, sehingga laporan scout yang membaca diff saling bertentangan. |
| lesson | rap | 2026-12-11-sqlite | 11-12-2026 | Test berbasis waktu (`settings_changed` 20 ms, uptime detik) bisa merah saat suite penuh berjalan paralel tetapi hijau saat diulang sendiri; ulangi test tunggal sebelum menyalahkan perubahan. | `cargo test -p store --lib` gagal 1 (`writing_a_limit_wakes_a_waiter`) dan `cargo test -p server --lib` gagal 1 (`status_reports_server_uptime_and_run_history`, 3601 vs 3600); keduanya lulus 5x/3x saat difilter, lalu suite penuh server hijau 270. |
| decision | - | 2026-12-11-cek-diff | 11-12-2026 | Section Performance dan footer nav landing dihapus dengan sengaja dan tidak dipulihkan; catatan lama di memori yang menyebut keduanya "sudah dipulihkan" sudah tidak berlaku. | Pemilik menegaskan penghapusan disengaja pada 11-12-2026; `web/landing/src/components/SiteFooter.svelte` hanya berisi brand dan "Made in Indonesia"; grep `performance` di `web/landing/src` kosong pada working tree dan `5ffb6e7`, dan `Ryzen` tidak ada di `web/`. |
| lesson | - | 2026-12-11-cek-diff | 11-12-2026 | Aturan pada selector elemen (`body`) kalah dari kelas utilitas pada tag yang sama bila Tailwind 3 dipakai tanpa `@layer`; ukuran shell dashboard punya satu sumber, yaitu `global-app.css`. | `body { height: 100dvh }` di `web/dashboard/src/global-app.css` dikalahkan `.h-screen{height:100vh}` di CSS hasil build; setelah kelas dihapus dari `index.html` dan `user.html`, CSSOM di `/overview` hanya mencantumkan `body -> 100dvh`. |
| anti-pattern | - | 2026-12-11-landing-audit | 11-12-2026 | Audit 5 slice paralel tetap bisa mati bersamaan saat router kehabisan provider (503 `circuit_open`); jangan spawn ulang buta, selamatkan artefak `/tmp`, lalu ukur ulang di induk. | CopyTruth, FunctionLinks, A11yResponsive, VisualAntislop, DeliveryPerf gagal setelah 10-16 menit dengan retry 10/10; screenshot, curl, dead-CSS, dan log `cargo check` tetap terpakai. |
