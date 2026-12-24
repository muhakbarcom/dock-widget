# Dock Widget: a Mac-style dock for Windows

**English** · [Bahasa Indonesia](README.id.md)

A free macOS-style dock and app launcher for Windows, with taskbar control and system status. One small portable exe, no installer, no extra runtime. Built with Rust, Win32, and Direct2D.

**[Download for Windows](https://github.com/muhakbarcom/dock-widget/releases/latest/download/dock-widget.exe)** · [Website](https://muhakbarcom.github.io/dock-widget/)

![Dock Widget, a Mac-style dock, on a Windows desktop](docs/dock.jpg)

The dock's own menus are in Indonesian for now. This page gives each label as it appears, with its meaning.

## Install the dock on Windows

1. Put `dock-widget.exe` in a folder of its own. The dock keeps its items and settings in a `data` folder next to that file.
2. Run it. The file is not signed yet, so Windows may show a SmartScreen warning. Choose **More info**, then **Run anyway**.
3. On first start, the dock picks up the apps pinned to your taskbar.

Tested on Windows 10 64-bit. Not tested on Windows 11 yet.

## How to use it

- Click: open an app. If it is already open, switch to its window. Click again to minimize.
- Shift+click or middle-click: open a new window.
- The `+` button, or dragging a file or shortcut onto the dock: add an item.
- Drag an icon sideways: change the order. Drag it up and let go: remove it.
- Right-click an app icon: choose which window to open, including minimized ones.
- Right-click: Task Manager, icon size, hide mode, start with Windows, clock and status, close the dock.
- Open apps show in the dock even when they are not pinned, and disappear once closed. Click the icon to go back to the window. Right-click for **Simpan di dock** (keep in dock) or **Tutup** (close).
- The Start button, or the Windows key: the dock's own Start menu. Type to search, press Enter to open. Shortcuts such as Win+E still work. To get the built-in menu back, right-click the dock and turn off **Tombol Windows membuka menu dock** (Windows key opens the dock's menu).
- Gear icon: a panel with Windows settings (taskbar, dark mode, desktop icons, volume, lock, sleep, restart, shut down).
- Right end: network, volume, battery, clock. Hover for details. Click the network icon for wired connection details and the Wi-Fi list, where you can connect, disconnect, and turn Wi-Fi on or off. Click the volume icon to set the volume and choose the speaker and microphone. Click the battery to open its settings. Click the clock for a calendar and the notification center.
- When the dock is hidden: push the cursor against the very bottom edge of the main screen, near the middle. This works over fullscreen apps too.

## Hide or keep the Windows taskbar

- **Tampil** (shown) and **Otomatis** (auto-hide): the regular Windows settings, which stay in effect after the dock is closed.
- **Hilang** (hidden): kept hidden while the dock is running. A second `dock-widget.exe` process brings the taskbar back if the dock is closed or crashes. If both are killed, open the dock again and choose **Tampil**.

## Uninstall

Right-click the dock and turn off **Nyala bareng Windows** (start with Windows), close the dock with **Tutup dock**, then delete its folder.

## Build from source

You need [Rust](https://rustup.rs) with the MSVC toolchain.

    cargo build --release

The result is `target\release\dock-widget.exe`. Releases on GitHub are built automatically from `v*` tags by `.github/workflows/release.yml`.

Code in `src`: `main.rs` the dock, `picker.rs` the add-app window, `shell.rs` icons and app windows, `store.rs` settings, `theme.rs` dark theme, `panel.rs` the settings panel, `system.rs` Windows settings, `status.rs` clock and status, `popup.rs` the popup window, `start.rs` the Start menu, `sound.rs` sound, `calendar.rs` the calendar, `wifi.rs` network and Wi-Fi, `canvas.rs` drawing.
