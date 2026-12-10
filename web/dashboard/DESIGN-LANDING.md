# Kontrak Desain: Dashboard memakai bahasa desain Landing

Sumber kebenaran gaya: `web/landing/src/public.css` (1033 baris) dan halaman
`web/landing/src/pages/*.svelte`. Kontrak ini menerjemahkannya ke dashboard.
Baca file ini sebelum mengubah apa pun. Jika kontrak dan selera pribadi bentrok,
ikuti kontrak.

## Design Read

Membaca ini sebagai: konsol operasional gateway untuk owner, memakai bahasa
visual landing (espresso/crimson/ivory), dial ENERGY 2 / RHYTHM 2 / MOTION 1.
Fungsinya tetap alat kerja padat data: identitas landing masuk lewat warna,
tipografi, tekstur, dan komponen, bukan lewat struktur marketing (hero, CTA).

## Aturan keras (semua agent)

1. **Jangan mengganti nama** variabel CSS (`--surface-1`, `--accent`, dst),
   nama class, nama file, atau selector Tailwind. Yang diubah hanya NILAI dan
   penampilan. Semua file lain memakai nama var yang sama.
2. **Jangan mengubah logika**: tidak ada perubahan pada fetch, state, event,
   aria, struktur DOM yang membawa perilaku. Perombakan = visual.
3. **Dua tema tetap hidup**: `dark` (espresso, tema default produk) dan `light`
   (kertas ivory). Jangan menghapus atau menonaktifkan salah satunya.
4. **Kontras WCAG AA**: 4.5:1 teks normal, 3:1 teks besar. Hitung, jangan
   menebak. Angka pasangan meragukan turunkan/gelapkan warnanya.
5. Target sentuh tetap ≥ 44 px, `prefers-reduced-motion` dihormati, fokus
   keyboard tetap terlihat (ring crimson, bukan `outline: none`).
6. Tanpa em dash, tanpa dependensi baru, tanpa font baru di luar
   `/vendor/fonts/fonts.css`.
7. Kerjakan HANYA file pada tugasmu. Jangan menyentuh file agent lain.
8. Jangan menjalankan `npm run build`/`typecheck`/test; integrasi dan build
   dikerjakan oleh orkestrator setelah semua agent selesai.

## Palet (nilai literal)

| Peran | Nilai | Catatan |
| --- | --- | --- |
| Kanvas espresso | `#0c0809` | latar halaman dark |
| Panel 1 | `#140e10` | kartu/topbar/sidebar |
| Panel 2 | `#191214` | hover, well, inset |
| Panel 3 | `#22171a` | hover kuat |
| Tinta ivory | `#f5ebe6` | teks utama |
| Ivory redup | `rgb(245 235 230 / 0.64)` | teks sekunder |
| Crimson | `#e0242e` | aksen tunggal |
| Crimson hover gradien | `#d41d27` → `#bd141d` | tombol solid |
| Garis | `rgb(245 235 230 / 0.13)` | hairline |
| Garis kuat | `rgb(245 235 230 / 0.28)` | border input/kartu aktif |
| Aksen lembut | `rgb(224 36 46 / 0.14)` | latar chip/badge aktif |

Tema light = kertas ivory: kanvas `#f7efe9`, panel `#fffaf7`, panel inset
`#f2e7e0`, teks espresso `#221113`, garis `rgb(34 17 19 / 0.14)`, aksen crimson
digelapkan untuk teks (`#c3111c`) agar 4.5:1 di atas ivory; crimson `#e0242e`
tetap dipakai untuk isian (fill) dengan teks putih.

## Tipografi

- Sans: `Geist, Hanken Grotesk, system-ui, sans-serif` (`--font-ui`,
  `--font-display`). Mono: `Space Mono` (tetap).
- Judul/kartu: weight 600–650, `letter-spacing: -0.025em`, `text-wrap: balance`.
- Kicker/label: mono uppercase 10–10.5 px, `letter-spacing: 0.09–0.11em`,
  warna teks sekunder.
- Angka metrik: `font-variant-numeric: tabular-nums`, nilai besar
  (28–30 px, weight 650, tracking -0.02em), label uppercase di atasnya.

## Komponen (bahasa landing)

- **Tombol solid**: gradien vertikal `#e0242e` → `#cf1a24`, border
  `rgb(255 255 255 / 0.08)`, `box-shadow: inset 0 1px 0 rgb(255 255 255 / 0.22),
  0 10px 22px -14px rgb(224 36 46 / 0.55)`.
- **Tombol outline**: gradien ivory `rgb(245 235 230 / 0.055)` →
  `rgb(245 235 230 / 0.015)`, border `--line-strong`, hover 0.09/0.03.
- **Kartu/panel**: latar `#140e10`, radius 14 px, border hairline 0.13;
  head kartu memisah judul (16 px, 600) dan subjudul (12.5 px, muted) dari
  body (padding 20 px).
- **Metric tile**: padding 20 px, label uppercase mono di atas, nilai besar
  tabular di bawah, sub 12 px muted.
- **Tabel**: kartu tanpa padding (`table-card`), baris dipisah hairline,
  angka mono tabular, state kosong "table-empty" tengah, pager chip.
- **Chip/filter**: pill hairline; aktif = latar `--accent-soft`, teks ivory,
  ring crimson 0.45; status ok/warn/err masing-masing satu hue lembut.
- **Dot status**: 7 px, lingkar glow `rgb(224 36 46 / 0.16)`; mati = muted
  tanpa glow. Error = dot kosong berborder ivory (seperti `status-cell.err`).
- **Input**: latar `rgb(245 235 230 / 0.04)`, border `--line-strong`,
  radius 10 px, tinggi kontrol tetap dari token; label uppercase mono.
- **Panel melayang** (dropdown, modal, sheet): latar `#140e10`, border kuat,
  `box-shadow: 0 18px 44px rgb(0 0 0 / 0.55)` — satu-satunya elevasi besar.
- **Sidebar/topbar**: latar `#140e10` transparan ke kanvas, blur 10 px,
  garis bawah hairline plus **satu hairline gradien crimson**
  (`linear-gradient(90deg, transparent 8%, rgb(224 36 46 / 0.5) 32%,
  rgb(245 235 230 / 0.16) 50%, rgb(224 36 46 / 0.5) 68%, transparent 92%)`,
  opacity 0.7) sebagai motif identitas, dipakai maksimal di dua tempat
  (topbar dan sidebar aktif). Item nav aktif: teks ivory, inset 2 px crimson
  di kiri (pola `.mnav nav > a.on`), bukan blok warna penuh.

## Tekstur kanvas

- Grid halus 64 px (`linear-gradient` 1 px ivory 0.035, dua arah) +
  checkerboard conic 0.016, di-mask radial dari atas
  (`radial-gradient(ellipse 88% 72% at 50% 0%, #000 34%, transparent 84%)`).
- Noise SVG `feTurbulence` opacity 0.045 + satu bloom crimson radial
  (`rgb(224 36 46 / 0.1)`) di atas kanvas, `pointer-events: none`.
- Tekstur hanya di latar aplikasi, tidak pernah di dalam kartu/tabel.
- Ekspor: satu bloom, satu aksen, tanpa glow tambahan di tempat lain.
