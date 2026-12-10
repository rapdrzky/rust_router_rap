---
name: pahami
description: >
  Skill untuk memahami seluruh project. Biasanya dijalankan pada project baru
  yang akan dilanjutkan, agar rap memiliki konteks lengkap sebelum bekerja.
metadata:
  author: rapiariep
  version: 1.0.0
---

## Skill: pahami

Perintah: `/skill:pahami`

### Tujuan

Membangun pemahaman menyeluruh atas sebuah project agar rap dapat melanjutkan pekerjaan tanpa kehilangan konteks.

### Langkah

1. **Pindai struktur** project: folder, file utama, dan konfigurasi (manifest, build, CI). Abaikan folder umum yang tidak relevan seperti `node_modules`, `.git`, `dist`, `build`, dan `__pycache__`. Jangan membaca berkas yang berbau kredensial, misalnya `.env`, kunci API, `secrets`, atau berkas konfigurasi yang memuat kata sandi, karena bersifat rahasia.
2. **Baca dokumen kunci:** README, panduan kontribusi, dan catatan arsitektur bila ada.
3. **Identifikasi tumpukan teknologi:** bahasa, framework, dependensi, dan tooling.
4. **Petakan alur kerja:** cara build, test, dan menjalankan project.
5. **Rangkum temuan:** tujuan project, struktur penting, dan hal yang perlu diperhatikan sebelum mengubah kode. Gunakan **Template Output** di bawah agar seragam.
6. **Verifikasi (wajib):** sebutkan minimal 3 hal yang **belum** diverifikasi atau masih ambigu. Jika ada bagian yang tidak jelas, tanyakan kepada rapiariep sebelum melanjutkan ke langkah 7.
7. **Catat ke memori:** simpan ringkasan pemahaman ke `MEMORY.MD` agar dapat dilanjutkan antar-sesi.

### Template Output

Ringkasan pemahaman selalu memuat bagian berikut:

- **Tujuan project:** satu paragraf singkat.
- **Struktur penting:** folder/file utama yang menentukan arsitektur.
- **Tumpukan teknologi:** bahasa, framework, dependensi utama, tooling.
- **Alur kerja:** cara build, test, dan menjalankan.
- **Temuan/risiko:** hal yang perlu diperhatikan sebelum mengubah kode.
- **Belum diverifikasi:** minimal 3 hal yang masih ambigu atau belum dicek.

### Catatan

- Jalankan skill ini sebelum melakukan perubahan besar pada project yang baru dikenal.
- Jika ada bagian yang tidak jelas, tanyakan kepada rapiariep sebelum melanjutkan.
- Sebelum memindai project yang besar atau ruang lingkupnya ambigu, tanyakan path dan cakupan yang ingin dipahami kepada rapiariep.
- Jangan menyalin data sensitif ke memori; jaga kerahasiaan informasi pribadi pemilik. Berkas kredensial (`.env`, kunci API, `secrets`, kata sandi) tidak boleh dibuka, dibaca, atau disalin dalam keadaan apa pun.

### Sumber

Skill ini milik rapiariep; tidak ada repositori sumber eksternal, sehingga atribusi tidak diperlukan.
