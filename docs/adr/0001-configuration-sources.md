# ADR 0001: Sumber kebenaran konfigurasi dan hot reload

- Status: Accepted
- Tanggal: 2026-12-08

## Konteks

`raprouter` punya tiga kanal konfigurasi yang tumbuh tanpa aturan tertulis:

1. `RapRouter.toml` + variabel `RAPROUTER_*` yang dibaca `server::infra::config` lewat figment.
2. Tabel `gateway_settings` di SQLite (key/value) untuk limit runtime.
3. Env var per-setting yang dibaca langsung oleh `store::gateway_settings`
   (`RAPROUTER_REQUEST_TIMEOUT_SECS`, `RAPROUTER_BREAKER_THRESHOLD`, ...).

Akibatnya operator bisa menyimpan setting di dashboard dan tidak melihat efek apa pun
karena env menang, dan tidak ada cara mengetahui nilai efektif beserta asalnya.

## Keputusan

### Dua kelas konfigurasi, bukan tiga

| Kelas | Contoh | Sumber | Perubahan berlaku |
|---|---|---|---|
| **Bootstrap** | `host`, `port`, `json_logs`, worker count, path DB, master key | env / `RapRouter.toml` / file | hanya saat start (restart) |
| **Runtime** | `request_timeout_secs`, `stream_timeout_secs`, `breaker_*`, `cache_*`, `backup_*`, `usage_retention_days` | `gateway_settings` (SQLite) + override env | request berikutnya, tanpa restart |
| **Rahasia** | master key, dashboard token, OAuth client secret | env atau file, terenkripsi di DB bila perlu | restart / alur khusus |

Nilai runtime **tidak** disimpan di TOML. TOML hanya untuk hal yang tidak bisa berubah
saat proses hidup (bind address, jumlah worker).

### Presedensi (dari kuat ke lemah)

```
env  >  gateway_settings  >  default turunan profil server
```

- Env tetap menang supaya darurat operasional (mis. mematikan cache saat insiden) tidak
  perlu menyentuh DB.
- Nilai tersimpan yang di luar `[min, max]` **ditolak saat ditulis** lewat API
  (`invalid_setting`), tidak lagi diam-diam diabaikan saat dibaca. Data lama yang sudah
  terlanjur tidak valid tetap jatuh ke default, dan itu terlihat dari `source` = `default`.

### Hot reload

Tidak ada cache nilai setting. Setiap pembacaan runtime adalah query SQLite ber-index
primary key, sehingga perubahan yang ditulis lewat dashboard, `/api/settings/limits`,
import konfigurasi, atau sync berlaku pada request berikutnya tanpa invalidasi apa pun.

Konsekuensi yang diterima:

- 1 query per pembacaan. Jalur request hanya butuh dua timeout, dan itu sudah digabung
  menjadi satu query (`gateway_settings::timeouts`).
- Menambah cache berarti setiap penulis (`footer`, `import`, `oauth`, `sync`, `/api/settings/limits`)
  harus memanggil invalidasi; satu penulis yang lupa membuat perilaku "setting tidak
  nyambung" yang justru ingin dihapus ADR ini.

## Konsekuensi API

`GET /api/settings/limits` mengembalikan semua limit runtime:

```json
{"data":[{"key":"request_timeout_secs","env_var":"RAPROUTER_REQUEST_TIMEOUT_SECS",
          "value":300,"source":"default","default":300,"min":10,"max":3600}]}
```

`PUT /api/settings/limits` dengan `{"key":"...","value":42}` menyimpan override;
`value: null` menghapusnya. Respons mengembalikan entri efektif, sehingga klien bisa
menampilkan "nilai ini berasal dari env" tanpa menebak.

## Cara menambah setting baru

1. Tambahkan entri ke `LIMITS` di `store::gateway_settings` (`key`, `env`, `default`,
   `min`, `max`).
2. Baca lewat `resolve_i64`/`effective_one`, jangan membaca env langsung di modul lain.
3. Bila nilainya dibutuhkan jalur panas, gabungkan ke query yang sudah ada atau tambahkan
   fungsi pembaca khusus seperti `timeouts`, bukan beberapa query terpisah.
