# qris-donate

Aplikasi donasi untuk streamer: QRIS statis diubah jadi QRIS dinamis (nominal terisi otomatis), lengkap dengan panel admin dan overlay alert untuk OBS. Ditulis dengan Rust tanpa dependency.

## Isi folder
| Path | Isi |
|---|---|
| `src/` | Kode Rust (server, konversi QRIS, JSON) |
| `public/` | Halaman donasi, admin, overlay (ikut ter-embed ke binary) |
| `Dockerfile` | Build image (hasil akhir distroless, user non-root) |
| `k8s.yaml` | Semua konfigurasi Kubernetes dalam satu file (dipakai pipeline Jenkins) |

## Build & jalankan dengan Docker
```
docker build -t qris-donate .
docker run -p 3000:3000 -v qris-data:/data -e ADMIN_KEY=isi-minimal-16-karakter qris-donate
```
Buka `http://localhost:3000/admin?key=ADMIN_KEY`.

## Variabel environment
| Nama | Default di image | Fungsi |
|---|---|---|
| `HOST` | `0.0.0.0` | Alamat bind |
| `PORT` | `3000` | Port |
| `DATA_FILE` | `/data/data.json` | Penyimpanan config & riwayat donasi |
| `ADMIN_KEY` | (acak, disimpan di data file) | Kunci panel admin & overlay, minimal 16 karakter |

Health check: `GET /healthz`.

Deploy ke Kubernetes dilakukan pipeline Jenkins (Jenkinsfile terpisah dari repo ini) memakai `k8s.yaml`.
