# RJ Clipboard

Pengelola riwayat clipboard untuk Linux dan macOS, ditulis dengan Rust (tampilan macOS: SwiftUI). Terinspirasi oleh
[Ditto](https://sabrogden.github.io/Ditto/) di Windows. Proyek ini **tidak berafiliasi** dengan
Ditto dan tidak memakai kodenya.

*A local-first clipboard history manager for Linux and macOS, written in Rust (SwiftUI on macOS).
The UI and docs are in Indonesian.*

![Jendela RJ Clipboard](docs/screenshot.png)

Tanpa akun, tanpa cloud, tanpa telemetri. Jaringan hanya dipakai bila Anda menyalakan
sinkronisasi LAN.

## Fitur

- Riwayat teks, HTML, gambar, daftar file, dan format lain yang ditawarkan aplikasi.
- Cari semua kata, atau regex dengan awalan `/`.
- Tempel ke jendela sebelumnya, tempel teks polos, gabung beberapa clip.
- Tempel khusus: huruf besar/kecil, kapital, camelCase, snake_case, kebab-case, pangkas spasi,
  hapus baris baru, tambah tanggal/jam.
- Grup bertingkat, sematkan, judul, edit teks, pratinjau.
- Hapus otomatis menurut jumlah atau umur (clip tersemat dan dalam grup tidak ikut terhapus).
- Ekspor dan impor.
- Abaikan aplikasi tertentu, jeda perekaman.
- Sinkronisasi antar komputer di LAN, terenkripsi AES-256-GCM (mati secara bawaan).
- Ikon tray (bila desktop mendukung StatusNotifierItem).

## macOS

Aplikasi menu bar: tekan **⇧⌘V**, pilih, tekan Enter.

Kebutuhan: macOS 14 atau lebih baru, Rust 1.94+, dan Command Line Tools (`xcode-select --install`).
Xcode tidak diperlukan. Baru diuji di Mac Intel dengan macOS 15.

```bash
git clone https://github.com/rjnetwork212/rj-clipboard.git
```

```bash
cd rj-clipboard && macos/build.sh
```

```bash
cp -R "dist/RJ Clipboard.app" /Applications/ && open "/Applications/RJ Clipboard.app"
```

- **Tempel otomatis** butuh izin di Pengaturan Sistem > Privasi & Keamanan > Aksesibilitas.
  Tanpa izin itu clip tetap disalin; tekan ⌘V sendiri. Aplikasi ditandatangani ad-hoc, jadi
  setelah dibangun ulang izinnya mungkin harus diberikan lagi (hapus entri lama dulu).
- "Jalankan saat login" ada di Pengaturan > Umum.
- Data ada di `~/Library/Application Support/rj-clipboard/`.
- Salinan yang ditandai rahasia oleh password manager (`org.nspasteboard.ConcealedType` dan
  sejenisnya) tidak direkam. "Aplikasi yang tidak direkam" ditentukan dari aplikasi yang sedang di
  depan saat salinan terdeteksi, jadi bisa meleset.
- Belum ada di macOS: perintah baris dan tombol tempel per aplikasi.
- Copot: matikan "Jalankan saat login", keluar, lalu hapus aplikasinya.

Bagian di bawah ini tentang **Linux**, kecuali disebut lain.

## Kebutuhan (Linux)

- Linux dengan X11, atau Wayland dengan XWayland.
- Untuk membangun: Rust 1.94 atau lebih baru dan kompiler C (SQLite disertakan).
- Saat berjalan: OpenGL, libX11 dan libxkbcommon (sudah ada di hampir semua desktop).
- Pintasan global otomatis hanya untuk GNOME.

Diuji di Ubuntu 26.04, GNOME 50, Wayland. Desktop lain belum diuji.

## Pasang (Linux)

```bash
git clone https://github.com/rjnetwork212/rj-clipboard.git
```

```bash
cd rj-clipboard && cargo build --release
```

```bash
./target/release/rj-clipboard install
```

`install` menyalin program ke `~/.local/bin`, membuat entri menu dan autostart, mendaftarkan
pintasan GNOME ``Ctrl+` ``, lalu mulai merekam. Pintasan lain: `install "<Super>v"`.
Tidak butuh `sudo`.

Copot (riwayat tetap disimpan):

```bash
~/.local/bin/rj-clipboard uninstall
```

## Izin tempel di Wayland

Agar bisa menekan Ctrl+V untuk Anda, RJ Clipboard memakai portal *RemoteDesktop*. Pada tempel
pertama muncul dialog "Remote Desktop": nyalakan **Allow Remote Interaction**, lalu **Share**.
Tidak ada komputer lain yang terhubung; izin ini hanya untuk menekan tombol di komputer Anda.

- Izin disimpan di `~/.local/share/rj-clipboard/portal-token`. Hapus file itu agar ditanya lagi.
- Bila ditolak, tidak ditanya lagi sampai program dijalankan ulang; tekan Ctrl+V sendiri.
- Tidak mau memberi izin: Opsi, kosongkan "Tombol tempel". Clip hanya disalin.
- "Tutup sesi remote setelah menempel" menutup sesi 5 detik setelah tempel terakhir.

## Pakai (Linux)

Salin seperti biasa, tekan ``Ctrl+` ``, pilih, tekan Enter.

Jendela muncul di posisi mouse. Pintasan pembuka dan perilaku itu bisa diubah di Opsi
(pintasan hanya untuk GNOME; kombinasi dengan Super harus diketik, mis. `<Super>v`).

| Tombol | Fungsi |
|---|---|
| Enter / klik ganda | Tempel |
| Shift+Enter | Tempel teks polos |
| Ctrl+1 … Ctrl+0 | Tempel clip nomor 1–10 |
| ↑ ↓ | Pindah pilihan |
| Ctrl+klik, Shift+klik | Pilih beberapa |
| F3 | Pratinjau |
| Alt+Enter | Properti |
| Ctrl+E | Edit teks |
| Ctrl+P | Sematkan |
| F7 / Ctrl+F7 | Grup baru dengan / tanpa clip terpilih |
| Ctrl+M, Ctrl+B | Potong, pindahkan ke grup yang terbuka |
| Backspace (cari kosong) | Naik ke grup induk |
| Delete (cari kosong), Ctrl+Delete | Hapus |
| Ctrl+Space | Selalu di atas |
| Esc | Tutup dialog, kosongkan cari, tutup jendela |

Menu lainnya ada di tombol ☰ dan klik kanan. Baris perintah: `rj-clipboard --help`.
Pasang `rj-clipboard paste-id N` pada pintasan desktop untuk pintasan per clip.

## Sinkronisasi LAN

Di Opsi kedua komputer isi kata sandi yang sama (minimal 16 karakter, buat acak). Penerima
mencentang "Terima clip dari komputer lain"; pengirim mengisi alamat IP penerima. Port bawaan
TCP 23443. Jam kedua komputer harus selisih kurang dari 2 menit.

## Keamanan dan privasi

Yang dilakukan:

- Database, pengaturan, dan file ekspor dibuat hanya bisa dibaca pemilik (mode 0600).
- Clip yang ditandai rahasia (`x-kde-passwordManagerHint`) tidak direkam.
- Socket kontrol berada di `$XDG_RUNTIME_DIR`, hanya untuk pemilik.
- Sinkronisasi mati secara bawaan; paket diautentikasi, dibatasi ukuran, dan ditolak bila diulang.

Yang **tidak** dilakukan, harap dibaca:

- Riwayat, kata sandi sinkronisasi, dan file ekspor **tidak dienkripsi** di disk. Siapa pun yang
  bisa membaca akun Anda bisa membacanya. Pakai enkripsi disk.
- Aplikasi yang tidak menandai rahasianya tetap terekam. Pakai "Jeda perekaman" atau abaikan
  aplikasinya.
- Daftar "abaikan aplikasi" hanya mengenali jendela X11/XWayland, bukan aplikasi Wayland asli.
- Sinkronisasi memakai satu kata sandi bersama tanpa pertukaran kunci: penyadap bisa mencoba
  menebak kata sandi lemah secara offline, dan paket bisa diputar ulang ke komputer **lain**
  dalam 2 menit. Pakai hanya di jaringan yang dipercaya.
- Program lain yang berjalan sebagai pengguna yang sama bisa memerintahkan RJ Clipboard menempel
  (dan jadi menekan tombol) lewat socket kontrol, tanpa izin portalnya sendiri.
- Penerima sinkronisasi mendengarkan di semua antarmuka jaringan. Batasi dengan firewall.
- Belum ada audit keamanan independen. Kode ditinjau dan diuji dengan bantuan AI.

Melaporkan celah: lihat [SECURITY.md](SECURITY.md).

Bila `~/.config/rj-clipboard/config.json` rusak, program tidak menghapus apa pun, menjeda
perekaman, dan tidak menimpa file itu. Perbaiki atau hapus file tersebut.

## Dibanding Ditto

Belum ada: copy buffers, scripting, tema khusus, terjemahan. Database dan protokol sinkronisasi
Ditto Windows tidak kompatibel.

## Pengembangan

```bash
cargo test
```

Uji end-to-end memakai sesi GNOME headless terisolasi dengan `HOME` sementara, jadi clipboard
dan pengaturan Anda tidak disentuh. Butuh `gnome-shell`, `python3-gi`, `gir1.2-gtk-3.0`,
`python3-xlib`:

```bash
cargo build --release && tests/e2e/run.sh
```

| Yang diuji | Cara |
|---|---|
| Penyimpanan, cari, grup, hapus otomatis, ekspor/impor, transformasi | unit test |
| Enkripsi, putar ulang, kiriman lewat loopback | unit test |
| Aksi jendela lewat tombol, menu, dan dialog | `tests/ui.rs`, tanpa layar |
| Rekam teks/HTML/gambar/3 MB, rahasia, tempel, izin portal, jendela, sinkronisasi, pasang/copot | `tests/e2e/run.sh` |

Portal pada uji end-to-end adalah tiruan. Dialog izin GNOME yang asli, penekanan tombol XTest di
sesi X11, ikon tray, aplikasi Wayland asli, dan sinkronisasi antar dua mesin fisik **tidak** diuji
otomatis.

## Lisensi

[MIT](LICENSE)
