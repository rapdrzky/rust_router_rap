---
name: optimize
description: >
  Skill untuk mengoptimalisasikan project secara universal. Memeriksa
  keseluruhan project, menganalisis struktur, kinerja, dan kebersihan,
  lalu memberikan opsi terbaik yang dapat dioptimalkan tanpa mengubah kode
  secara langsung tanpa persetujuan.
metadata:
  author: rapiariep
  version: 1.0.0
---

## Skill: optimize

Perintah: `/skill:optimize`

### Tujuan

Memeriksa keseluruhan project secara menyeluruh dan memberikan opsi terbaik yang dapat dioptimalkan agar lebih efisien, bersih, dan terawat, tanpa melanggar batasan kerahasiaan.

### Langkah

1. **Periksa keseluruhan project** dengan pendekatan universal: identifikasi folder, file utama, dan konfigurasi. Abaikan folder umum yang tidak relevan seperti `node_modules`, `.git`, `dist`, `build`, dan `__pycache__`. Jangan membaca berkas yang berbau kredensial, misalnya `.env`, kunci API, `secrets`, atau berkas konfigurasi yang memuat kata sandi.
2. **Baca dokumen kunci** bila tersedia untuk memahami tujuan dan batasan project.
3. **Identifikasi area potensial** untuk optimalisasi, misalnya redundansi, duplikasi kode, berkas tidak terpakai, dependensi yang tidak perlu, struktur folder yang tidak konsisten, serta peluang peningkatan kinerja.
4. **Beri skor rubrik** 0-5 untuk tiap area inti (lihat Rubrik Skor) agar gambaran kondisi project objektif dan konsisten antar-sesi.
5. **Susun opsi terbaik** yang dapat dioptimalkan di project tersebut, disajikan dengan format Output terstruktur, diprioritaskan (P1/P2/P3), dan dapat ditindaklanjuti, lengkap dengan alasan dan dampaknya.
6. **Rangkum temuan** dalam format ringkas: prioritas, opsi yang disarankan, dan risiko.
7. **Jangan mengubah kode langsung** tanpa persetujuan rapiariep. Sampaikan opsi terlebih dahulu.

### Rubrik Skor

Beri nilai 0-5 untuk tiap area (0 = buruk/kritis, 5 = sangat baik):

| Area | Deskripsi |
| --- | --- |
| Kebersihan struktur | konsistensi folder, file tak terpakai, artefak build |
| Redundansi | duplikasi kode/logika |
| Dependensi | dependensi tak terpakai atau berlebihan |
| Kinerja | peluang peningkatan kinerja |
| Keamanan | kredensial bocor/keras-kode, praktik tidak aman |

**Jangkar skor (0-5):**
- **5:** tidak ada masalah; area bersih/optimal.
- **4:** masalah minor, tidak menghambat.
- **3:** masalah jelas tetapi tidak kritis.
- **2:** masalah signifikan yang perlu ditangani.
- **1:** masalah serius, berdampak luas.
- **0:** kegagalan/kritis (mis. kredensial bocor, struktur tidak konsisten luas).

Jangkar ini membuat skor konsisten antar-sesi dan tidak bergantung pada subjektivitas.

### Format Output

Tiap opsi disajikan sebagai:

- **Prioritas:** P1 (dampak tinggi/risiko rendah), P2, atau P3.
- **Area:** rubrik yang relevan.
- **Tindakan:** apa yang diubah.
- **Alasan:** mengapa perlu.
- **Dampak & risiko:** apa akibatnya jika dilakukan / tidak dilakukan.

### Catatan

- **Pahami dulu bila belum dikenal.** Jika project belum pernah dipahami pada sesi ini atau sebelumnya, jalankan `/skill:pahami` lebih dulu, lalu kembali ke sini. Pemindaian di langkah 1 tidak diulang menjadi prosedur kedua: gunakan hasil `pahami` sebagai input. `/skill:optimize` berdiri sendiri hanya bila ringkasan pemahaman sudah ada.
- Sebelum menganalisis project yang besar atau ruang lingkupnya ambigu, tanyakan path dan cakupan yang ingin dioptimalkan kepada rapiariep.
- Jangan menyalin data sensitif ke memori; jaga kerahasiaan informasi pribadi pemilik. Berkas kredensial (`.env`, kunci API, `secrets`, kata sandi) tidak boleh dibuka, dibaca, atau disalin dalam keadaan apa pun.

### Sumber

Skill ini merupakan adaptasi dari ide optimalisasi project; tidak ada repositori sumber eksternal, sehingga atribusi tidak diperlukan.
