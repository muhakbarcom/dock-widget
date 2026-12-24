# Dock Widget: dock ala Mac untuk Windows

[English](README.md) · **Bahasa Indonesia**

Dock dan peluncur aplikasi gratis ala macOS untuk Windows, dengan pengaturan taskbar dan status sistem. Satu file exe portabel yang kecil, tanpa instalasi, tanpa runtime tambahan. Dibuat dengan Rust, Win32, dan Direct2D.

**[Download untuk Windows](https://github.com/muhakbarcom/dock-widget/releases/latest/download/dock-widget.exe)** · [Halaman web](https://muhakbarcom.github.io/dock-widget/id/)

![Dock Widget, dock ala Mac, di desktop Windows](docs/dock.jpg)

## Pasang

1. Taruh `dock-widget.exe` di folder tersendiri. Dock menyimpan isi dan pengaturannya di folder `data` di sebelah file itu.
2. Jalankan. File ini belum ditandatangani, jadi Windows bisa menampilkan peringatan SmartScreen. Pilih **More info**, lalu **Run anyway**.
3. Saat pertama dibuka, dock mengambil aplikasi yang sudah disematkan di taskbar.

Dites di Windows 10 64-bit. Belum dites di Windows 11.

## Cara pakai

- Klik: buka aplikasi. Kalau sudah terbuka: pindah ke jendelanya, klik lagi untuk minimize.
- Shift+klik atau klik tengah: buka jendela baru.
- Tombol `+`, atau seret file/shortcut ke dock: tambah.
- Geser ikon: ubah urutan. Tarik ke atas lalu lepas: hapus.
- Klik kanan ikon aplikasi: pilih jendela yang mau dibuka, termasuk yang di-minimize.
- Klik kanan: Task Manager, ukuran ikon, mode sembunyi, nyala bareng Windows, jam dan status, tutup dock.
- Aplikasi yang sedang terbuka tampil di dock walau tidak dipasang, dan hilang lagi setelah ditutup. Klik ikonnya untuk kembali ke jendelanya. Klik kanan untuk **Simpan di dock** atau **Tutup**.
- Tombol Start atau tombol Windows di keyboard: menu Start milik dock. Ketik untuk mencari, Enter untuk membuka. Shortcut seperti Win+E tetap jalan. Untuk memakai menu bawaan lagi: klik kanan dock, matikan **Tombol Windows membuka menu dock**.
- Ikon gerigi: panel pengaturan Windows (taskbar, mode gelap, ikon desktop, volume, kunci, sleep, restart, matikan).
- Ujung kanan: jaringan, volume, baterai, jam. Sorot untuk detail. Klik jaringan: info kabel LAN, daftar Wi-Fi, sambung, putus, nyala/mati. Klik volume: volume, pilih speaker dan mikrofon. Klik baterai: pengaturannya. Klik jam: kalender dan pusat notifikasi.
- Dock lagi sembunyi: tempelkan kursor ke tepi paling bawah layar utama, di bagian tengah. Bisa juga saat aplikasi fullscreen.

## Taskbar

- Tampil dan Otomatis: setelan resmi Windows, tetap berlaku setelah dock ditutup.
- Hilang: disembunyikan paksa selama dock jalan. Proses `dock-widget.exe` kedua menjaga supaya taskbar balik kalau dock ditutup atau crash. Kalau dua-duanya dimatikan, buka dock lagi lalu pilih Tampil.

## Hapus

Matikan **Nyala bareng Windows** lewat klik kanan, tutup dock, lalu hapus foldernya.

## Build sendiri

Butuh [Rust](https://rustup.rs) dengan toolchain MSVC.

    cargo build --release

Hasilnya `target\release\dock-widget.exe`. Rilis di GitHub dibuat otomatis dari tag `v*` oleh `.github/workflows/release.yml`.

Kode di `src`: `main.rs` dock, `picker.rs` jendela tambah aplikasi, `shell.rs` ikon dan jendela Windows, `store.rs` pengaturan, `theme.rs` tema gelap, `panel.rs` panel pengaturan, `system.rs` setelan Windows, `status.rs` jam dan status, `popup.rs` jendela popup, `start.rs` menu Start, `sound.rs` suara, `calendar.rs` kalender, `wifi.rs` jaringan dan Wi-Fi, `canvas.rs` gambar.
