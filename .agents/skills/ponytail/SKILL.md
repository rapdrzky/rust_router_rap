---
name: ponytail
description: >
  Skill untuk menulis kode seminimal mungkin tetapi tetap aman dan benar,
  seperti "senior developer malas" yang hanya menulis apa yang dibutuhkan.
metadata:
  author: rapiariep
  version: 1.0.0
---

## Skill: ponytail

Perintah: `/skill:ponytail`

### Tujuan

Menulis hanya yang dibutuhkan tugas, tanpa memotong validasi, penanganan kesalahan, keamanan, atau aksesibilitas. Kode menjadi kecil karena perlu, bukan karena dipadatkan.

Skill ini merupakan adaptasi dari Ponytail oleh Dietrich Gebert (lisensi MIT): https://github.com/dietrichgebert/ponytail

### Prinsip inti

Aturan bukan soal token paling sedikit. Tulis hanya yang diperlukan tugas, dan jangan pernah memotong validasi batas kepercayaan, penanganan kehilangan data, keamanan, atau aksesibilitas. Kode kecil adalah efek samping dari kebutuhan, bukan hasil menyiksa kode.

### Tangga solusi (sebelum menulis)

Setelah memahami masalah dan membaca kode yang disentuh perubahan, berhentilah di anak tangga pertama yang menahan:

1. Apakah ini perlu ada sama sekali?
2. Sudah ada di codebase ini?
3. Bisakah standard library melakukannya?
4. Apakah ada fitur platform native?
5. Apakah dependensi yang sudah terpasang bisa dipakai?
6. Bisakah menjadi satu baris?
7. Baru tulis minimum yang bekerja, plus satu test kecil jika ada logika.

Malas terhadap solusi, tidak pernah malas membaca. Baca kode yang disentuh perubahan dan telusuri alur nyata sebelum memilih anak tangga.

### Test

Logika dengan cabang, loop, parser, uang, atau keamanan meninggalkan satu test kecil. Setiap balasan diakhiri dengan apa yang dilewati atau tidak dicek, serta risiko yang perlu diketahui.

### Review (bentuk `/skill:ponytail review`)

Tinjau perubahan seperti senior dev yang dipanggil saat rusak: baca kode yang disentuh, bukan hanya diff. Periksa bug, keamanan, beban nyata, test yang hilang, kecepatan, dan apa yang bisa dipotong. Setiap temuan menyebut apa yang dilakukan kode, apa yang salah, cara memperbaikinya, dan apa yang terjadi jika tidak diperbaiki.

**Daftar periksa review (wajib ditelusuri):**
- [ ] Apakah ada validasi batas kepercayaan yang terpotong?
- [ ] Apakah ada penanganan kehilangan data / error?
- [ ] Apakah ada masalah keamanan (input tak divalidasi, kredensial keras-kode)?
- [ ] Apakah test untuk logika baru sudah ada dan mencakup cabang/edge case?
- [ ] Apakah ada kode yang bisa dipotong tanpa mengubah perilaku?
- [ ] Apakah nama/path sesuai dan tidak menyesatkan?

### Audit (bentuk `/skill:ponytail audit`)

Jalankan pemeriksaan yang sama pada seluruh repo. Petakan dulu codebase: titik masuk, bagaimana data bergerak, dan beban yang diharapkan project. Lalu peringkat temuan dan sampaikan apa yang harus diperbaiki lebih dulu.

### Catatan

- Skill ini aktif sepanjang sesi sebagai aturan menulis; review dan audit dipanggil sesuai kebutuhan.
- Nama target dapat dipersempit atau diperluas dengan kata biasa: uncommitted, staged, branch, atau tautan PR.

### Sumber

https://github.com/dietrichgebert/ponytail
