---
name: superpower
description: >
  Skill untuk menerapkan metodologi pengembangan perangkat lunak yang lengkap:
  brainstorming, rencana, eksekusi berbasis subagent, TDD, review, dan
  penyelesaian branch.
hide: true
metadata:
  author: rapiariep
  version: 1.0.0
---

## Skill: superpower

Perintah: `/skill:superpower`

### Tujuan

Menerapkan metodologi pengembangan yang sistematis untuk agen coding agar setiap pekerjaan dimulai dari pemahaman yang benar, direncanakan, dieksekusi dengan test, dan diverifikasi sebelum selesai.

Skill ini merupakan adaptasi dari Superpowers oleh Jesse Vincent dan Prime Radiant (lisensi MIT): https://github.com/obra/superpowers

### Alur kerja dasar

1. **Brainstorming.** Sebelum membangun apa pun, tarik apa yang sebenarnya diinginkan dan mengapa melalui pertanyaan. Putar ulang pemahaman untuk dikoreksi. Ubah kecil disepakati di chat; project besar mendapat dokumen desain tertulis.
2. **Worktree git.** Setelah desain disetujui, buat ruang kerja terisolasi di branch baru, jalankan setup project, dan verifikasi baseline test bersih.
3. **Menulis rencana.** Pecah pekerjaan menjadi tugas kecil (2-5 menit). Setiap tugas memuat path file yang tepat, kode lengkap, dan langkah verifikasi.
4. **Eksekusi.** Baik dispatch subagent segar per tugas dengan review setelah masing-masing (paling teliti), atau implementasi inline semua tugas lalu satu review segar seluruh branch (paling hemat).
5. **TDD.** Terapkan RED-GREEN-REFACTOR: tulis test yang gagal, lihat gagalnya, tulis kode minimal, lihat lulusnya, commit. Hapus kode yang ditulis sebelum test.
6. **Review kode.** Tinjau terhadap rencana, laporkan isu menurut tingkat keparahan. Isu kritis memblokir kemajuan.
7. **Menyelesaikan branch.** Saat tugas selesai, verifikasi test, sajikan opsi (merge, PR, keep, discard), dan bersihkan worktree.

### Saat ada yang salah

Jika sesi tidak berperilaku baik, gunakan pendekatan diagnosis: baca transkrip sesi, laporkan apa yang terjadi dengan bukti level baris, dan ringkas untuk laporan bug.

### Filosofi

- **Pembangunan berbasis test:** tulis test lebih dulu, selalu.
- **Sistematis alih-alih ad-hoc:** proses menggantikan menebak.
- **Reduksi kompleksitas:** kesederhanaan sebagai tujuan utama.
- **Bukti menggantikan klaim:** verifikasi sebelum menyatakan berhasil.

### Definition of Done (DoD)

Sebuah tugas dianggap selesai hanya jika semua ini terpenuhi:

- [ ] Test yang relevan ditulis duluan (RED), gagal, lalu lulus setelah implementasi (GREEN), dan di-refactor (REFACTOR).
- [ ] Seluruh test baseline bersih (tidak ada yang gagal).
- [ ] Kode direview terhadap rencana; tidak ada isu kritis yang terbuka.
- [ ] Kode mengikuti baseline penulisan (ponytail + antislop).
- [ ] Hasil divertifikasi dengan bukti nyata (bukan klaim).

### Studi kasus mini (contoh alur)

Contoh untuk `fitur_a`:

1. **Brainstorming:** tanyakan: apa yang diinginkan, mengapa, siapa pengguna, dan apa yang "selesai". Putar ulang pemahaman.
2. **Worktree git:** buat branch baru dan jalankan setup; verifikasi baseline test bersih.
3. **Rencana:** pecah menjadi tugas 2-5 menit, tiap tugas berisi path, kode, dan langkah verifikasi.
4. **TDD:** untuk tiap tugas: tulis test yang gagal → lihat gagal → tulis kode minimal → lihat lulus → commit.
5. **Review:** review terhadap rencana; isu kritis memblokir.
6. **Selesai:** verifikasi DoD, sajikan opsi (merge/PR/keep/discard), bersihkan worktree. Sertakan bukti konkret per item DoD (mis. output test, hasil build), bukan pernyataan "berhasil" tanpa dukungan.

### Catatan

- Periksa skill yang relevan sebelum tugas apa pun; alur wajib, bukan saran.

### Sumber

https://github.com/obra/superpowers
