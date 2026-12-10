---
name: antislop
description: >
  Skill untuk mencegah dan menghilangkan "AI slop" saat membangun atau
  meninjau UI, kode, dan teks. Filter universal yang menolak teknik tanpa
  tujuan dan menuntut hasil yang hidup, spesifik, dan berkarakter.
metadata:
  author: rapiariep
  version: 1.0.0
---

## Skill: antislop

Perintah: `/skill:antislop`

### Tujuan

Menghentikan pola generik yang khas buatan AI (slop) pada UI, komentar kode, dan teks, tanpa jatuh ke kutub sebaliknya: hasil yang steril dan tanpa nyawa. Skill ini adalah filter, bukan gaya: tidak menetapkan warna, font, atau tata letak, tetapi menahan setiap keputusan visual pada uji tujuan dan menuntut kelivahan.

Skill ini merupakan adaptasi dari sistem [anti-slop](https://github.com/miqdadbadjuber/anti-slop) milik Miqdad Badjuber (lisensi MIT), yang terdiri dari inti `antislop.md` serta sub-skill `antislop-code`, `antislop-copywriting`, `antislop-human`, `antislop-layoutmobile`, dan `antislop-ui`.

### Prinsip inti

- **Uji tujuan:** sebelum memakai teknik visual apa pun, jawab "untuk apa ini?". Jika satu-satunya jawaban adalah "terlihat seperti AI" atau "terlihat aman", teknik itu harus dibuang atau dikerjakan ulang. Jika menjawab hierarki, identitas, atau keterbacaan, teknik itu dipertahankan dan alasannya ditulis.
- **Tolak ukur kelivahan:** hasil harus hidup dan spesifik. Jika logo dan nama produk ditukar dan desain masih terasa sama, desain itu terlalu generik, mulai ulang.
- **Kriteria karya (C-1 sampai C-5):** kebertujuanan (setiap keputusan punya alasan), kelengkapan fungsional (elemen interaktif berfungsi), komposisi yang digerakkan konten, ketahanan (bertahan di keadaan kosong/loading/error, tema, breakpoint, dan keyboard), serta bukti menggantikan klaim (fakta dapat diverifikasi).

### Panduan Cepat

1. **Tentukan mode:** During (sambil menulis) atau After (audit). Jika tidak jelas, tanyakan.
2. **Jawab "untuk apa ini?"** untuk tiap keputusan visual; jika hanya "terlihat AI", buang.
3. **Kunci 10 aturan paling sering dilanggar:**
   - R-02: dilarang em dash.
   - R-03: layout mobile sempurna, tanpa overflow, target sentuh ≥ 44px.
   - R-17: dilarang angka/statistik tanpa sumber.
   - R-18: dilarang testimoni palsu.
   - R-24: dilarang tautan nav ke halaman yang tidak ada.
   - R-25: kontras minimum WCAG AA (4.5:1 / 3:1).
   - R-26: setiap elemen interaktif harus berfungsi nyata.
   - R-27: setiap UI berdata wajib punya state kosong/loading/error.
   - R-32: aksesibel keyboard, fokus terlihat.
   - R-31: setiap keputusan besar punya alasan satu baris.
4. **Tetapkan dial** ENERGY / RHYTHM / MOTION di awal, jaga sampai akhir.
5. **Delivery Gate wajib** sebelum menyerahkan: Hard Gate, Purpose-Gate, Liveliness, Craftsmanship.

Detail lengkap dan contoh ada di bagian-bagian di bawah.

### Mode pengerjaan

Saat sesi dimulai, tetapkan mode:
1. **During (selama):** terapkan aturan sambil menulis agar slop tidak muncul sejak awal, dan akhiri dengan Delivery Gate.
2. **After (sesudah):** audit project yang sudah selesai. Hasilkan daftar temuan bernomor yang mengutip aturan yang dilanggar, biarkan rapiariep memilih nomor yang diperbaiki, lalu perbaiki dan laporkan.
3. Jika tidak jelas, tanyakan kepada rapiariep.

### Bagian 1: Tanda-tanda slop (pemindaian diagnostik)

Gunakan untuk audit. Sebuah pola tunggal boleh bertahan jika punya tujuan, kecuali dilarang aturan Hard Gate. Yang membuat desain menjadi slop adalah banyak pola yang muncul bersama tanpa alasan.

**Visual & warna:** gradien biru-ungu generik, kaca buram berlebihan, radius sudut berlebihan, bayangan terlalu lembut, glow di mana-mana, palet default AI (ungu-hitam, warna neon, pastel, orb radial), latar grid/kertas grafik, penumpukan tren, mode gelap tanpa alasan, terlalu banyak warna, aksen berlebihan, hasil steril (putih datar, abu tipis, tanpa identitas), skeleton sebagai foto produk.

**Tata letak & komponen:** layout monoton (Hero, subjudul, 2 CTA, screenshot, grid fitur, testimoni, FAQ, CTA, footer), kartu fitur hasil salin-tempel, bento grid, jendela terminal palsu, spasi seragam, mobile rusak, animasi template (Fade Up, Floating, Scale, Bounce), "Cara Kerja" selalu 3 langkah, bar logo "Trusted By", kartu harga "Most Popular", selalu 3 kolom harga, footer 4 kolom template, ritme seksi seragam, hanya latar yang berselang-seling.

**Teks & konten:** em dash, CTA generik (Get Started, Learn More, Try Now), kata kunci AI (AI Powered, Revolutionary, Seamless, Cutting Edge), statistik palsu, testimoni palsu, klaim kepercayaan karangan, demo tanpa produk.

**Dekorasi:** ikon AI generik (sparkle, star, magic, lightning, diamond, cube, robot, orb), ikon Lucide seragam, stripe kiri berwarna, panah kecil (→/↗) sebagai hiasan, badge kapsul AI, badge eyebrow di atas H1, tipografi AI generik (monospace besar, huruf kapital dengan tracking lebar), font tanpa alasan, ilustrasi generik.

**Fungsionalitas:** elemen interaktif non-fungsional, hanya desain happy path (tanpa state kosong/loading/error), FAQ tidak relevan, logo/foto profil diasumsikan, tautan navbar ke tempat yang tidak ada, patch CSS via skrip.

**Identitas:** tanpa identitas visual, menjiplak produk populer (Linear, Vercel, Stripe, Notion).

**Aksesibilitas:** kontras buruk, tidak bisa dinavigasi keyboard.

### Bagian 2: Aturan wajib (diringkas)

Aturan dikelompokkan tiga tingkat: **Hard Gate** (mutlak), **Purpose-Gate** (teknik boleh, wajib ada alasan tertulis), dan **Quality Locks** (konsistensi).

**Hard Gate (mutlak):**
- **R-02:** dilarang em dash pada teks apa pun; gunakan koma, titik, titik dua, atau tanda kurung.
- **R-03:** layout mobile harus sempurna, tanpa overflow horizontal, teks tidak keluar kontainer, target sentuh minimal 44px.
- **R-17:** dilarang angka/statistik tanpa sumber nyata. Kosong lebih baik daripada menipu.
- **R-18:** dilarang testimoni palsu (avatar AI, nama acak, jabatan acak).
- **R-23:** sebelum membuat aset visual tanpa instruksi eksplisit, tanyakan atau pakai placeholder jujur ([LOGO], [REAL DATA]); jangan pernah menyamarkan sebagai final.
- **R-24:** dilarang tautan navbar ke halaman/bagian yang tidak ada; setiap item navigasi harus punya tujuan nyata.
- **R-25:** semua teks memenuhi minimum kontras WCAG AA: 4.5:1 teks normal, 3:1 teks besar (18px+); uji seluruh area teks, bukan satu titik.
- **R-26:** setiap elemen interaktif harus punya perilaku nyata atau dihapus; dilarang tombol/tautan yang tidak melakukan apa-apa.
- **R-27:** setiap UI yang menampilkan data wajib punya state kosong, loading, dan error.
- **R-28:** dilarang FAQ generik yang tidak spesifik pada produk.
- **R-32:** semua elemen interaktif dapat dijangkau dan dioperasikan dengan keyboard (Tab, Enter, Space, Escape), fokus terlihat jelas, dilarang `outline: none` tanpa pengganti.
- **R-33:** dilarang menambahkan fitur UI dengan skrip eksternal yang menulis ulang source/CSS via string replacement; bangun di source.
- **R-34:** setiap tema yang dikirim harus berfungsi penuh; dilarang mode yang merusak gaya.
- **R-35:** jalankan/bangun sebelum dinyatakan selesai; klik setiap elemen interaktif dan catat sebagai bukti; dilarang melaporkan PASS tanpa catatan.
- **R-36:** dilarang mengarang klaim keamanan, kepatuhan, kinerja, atau pelanggan.
- **R-37:** sebelum membangun UI, muat arah desain (DESIGN.md atau arahan brand). Jika tidak ada, tanyakan atau tandai "draf tanpa arah" dengan dial jujur ENERGY 1 / RHYTHM 1 / MOTION 1; jangan pernah diam-diam jatuh ke default steril.
- **R-38:** setiap klaim, fitur, testimoni, statistik, item nav, atau elemen visual harus dari informasi nyata ATAU placeholder jujur; kosong lebih baik daripada karangan.
- **R-39:** setiap kontrol punya `cursor: pointer` (nonaktif: `not-allowed`), elemen native, nama aksesibel, label terlihat, state hover/active/disabled, gerakan menghormati `prefers-reduced-motion`, dan dokumen utuh punya `lang`, `<title>`, landmark, satu `h1`, tanpa memblokir zoom.
- **R-40:** media berukuran eksplisit, ruang cadangan untuk konten terlambat, hero image `fetchpriority="high"` tanpa lazy, tanpa skrip pihak ketiga render-blocking di `<head>`, dan jangan laporkan skor yang tidak diukur.

**Purpose-Gate (boleh jika ada alasan tertulis):** warna/gradien (R-01), ikon (R-04), tipografi (R-06), latar (R-07), panah tombol (R-08), badge (R-09), kaca buram maksimal 1-2 elemen (R-10), bayangan (R-12), glow maksimal 1-2 elemen (R-13), kartu fitur dengan variasi hierarki (R-14), animasi dengan tujuan UX jelas dan sesuai dial MOTION (R-19), ilustrasi yang terhubung produk (R-22).

**Quality Locks (konsistensi):** dilarang layout template AI, bento, terminal palsu, selalu 3 kolom harga, bar "Trusted By", footer 4 kolom, ritme seksi seragam (R-05); radius konsisten, tidak semua pill (R-11); CTA spesifik, bukan generik (R-15); dilarang buzzword AI (R-16); identitas kuat dan terjelaskan (R-20); mode gelap berdasarkan alasan brand, bukan "terlihat tech", bangun toggle bila tidak ada alasan kuat (R-21); palet maksimal 2-3 warna inti + 1 aksen (R-29); jangan menjiplak produk populer (R-30); **R-31 (batu kunci):** setiap keputusan besar harus punya alasan satu baris; jika tidak bisa ditulis satu baris, keputusan tidak valid.

### Bagian 3: Perangkat kelivahan (dials)

Setiap desain menetapkan tiga dial dan menahannya dari seksi pertama hingga terakhir:
- **ENERGY** (berapa keras desain menyapa): 1 tenang, 2 seimbang, 3 berani.
- **RHYTHM** (berapa besar seksi berubah satu sama lain): 1 seragam, 2 konsisten dengan sedikit selingan, 3 asimetris.
- **MOTION** (berapa banyak gerakan, dan mengapa): 1 hanya hover, 2 scroll-reveal dan transisi, 3 parallax dan koreografi.

Tuas: satu titik fokus per layar, kontras hierarkis, ruang putih sebagai struktur, satu aksen disengaja, dan motif identitas yang spesifik dan berulang. Sebelum membuat, nyatakan satu baris Design Read: "Membaca ini sebagai: <jenis halaman> untuk <audiens>, gaya <bahasa visual>, dial <ENERGY/RHYTHM/MOTION>."

### Catatan domain

- **Komentar kode:** hanya sentuh komentar, jangan sentuh kode. Buang komentar dekoratif, yang mengulang yang jelas, narasi alur per langkah, label kosong, TODO samar, echo tanda tangan, emoji dekoratif, dan penanda akhir. Pertahankan komentar yang menjelaskan alasan, batasan, keputusan arsitektur, keamanan, kinerja, perilaku non-nyata, kontrak API, dan lisensi. Satu komentar per blok logis, satu baris, maksimal dua bila baris kedua membawa fakta baru.
- **Teks (copywriting):** hilangkan em dash, CTA generik, buzzword AI, statistik dan testimoni palsu, serta klaim karangan. Gunakan bahasa spesifik yang menjelaskan manfaat nyata.
- **Manusia & aksesibilitas:** kontras, keyboard, fokus, state, dan afrodans interaksi untuk orang nyata. Uji kontras dengan rumus WCAG. Jangan pernah mengklaim pasangan warna lolos tanpa perhitungan.
- **Layout mobile:** perbaiki breakpoint, skala, grid, overflow, target sentuh, zoom 200% tanpa terpotong, dan keyboard seluler tidak menutupi input.
- **UI:** terapkan uji tujuan, dial, dan Delivery Gate untuk setiap antarmuka.

### Delivery Gate (wajib sebelum menyerahkan)

Jalankan sebelum menyerahkan. Keluarkan status PASS/FAIL, satu baris per item, setiap PASS didukung bukti konkret. Jika ada FAIL, jangan menyerahkan: perbaiki, jalankan ulang, lalu serahkan. Empat blok: Hard Gate (semua jawaban harus "tidak"), Purpose-Gate (teknik tanpa alasan tertulis = FAIL), Liveliness (semua jawaban harus "ya": dial dinyatakan, output konsisten dengan dial, ada titik fokus, ruang putih struktural, satu aksen, motif identitas, Design Read dideklarasikan), dan Craftsmanship & Quality Locks (semua jawaban harus "tidak").

### Sumber

Diadaptasi dari [anti-slop](https://github.com/miqdadbadjuber/anti-slop) oleh Miqdad Badjuber (lisensi MIT), mencakup inti `antislop.md` serta sub-skill code, copywriting, human, layoutmobile, dan ui.
