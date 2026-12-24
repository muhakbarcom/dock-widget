//! The settings panel that opens above the gear button.
use crate::{canvas::Canvas, store::{log, Entry}, system::{self, Taskbar}};
use std::cell::RefCell;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::DirectWrite::IDWriteTextFormat,
        Media::Audio::Endpoints::IAudioEndpointVolume,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

const W: f32 = 324.0;
const H: f32 = 360.0;
const WHITE: u32 = 0xFFF2F2F4;
const DIM: u32 = 0xFFA9A9B2;
const ACCENT: u32 = 0xFF2F7FD6;
const SLIDER: (f32, f32) = (66.0, 254.0);
const CLASS: PCWSTR = w!("DockRustPanel");

#[derive(Clone, Copy, PartialEq)]
enum Hit { Taskbar(Taskbar), Dark, Icons, Mute, Slider, Lock, Sleep, Restart, Off, Cancel, Confirm, Settings }

#[derive(Clone, PartialEq)]
struct Status { taskbar: Taskbar, dark: bool, icons: bool, volume: Option<(f32, bool)> }

struct Panel {
    hwnd: HWND, canvas: Canvas, scale: f32, origin: POINT,
    font: IDWriteTextFormat, small: IDWriteTextFormat, glyph: IDWriteTextFormat,
    speaker: Option<IAudioEndpointVolume>, status: Status,
    hover: Option<Hit>, pressed: Option<Hit>, confirm: Option<Hit>,
}

thread_local!(static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) });

/// Same rule as the dock's `with`: None when closed or busy, and never change Windows settings inside it.
fn with<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn is_open() -> bool { PANEL.with(|p| p.try_borrow().map_or(true, |p| p.is_some())) }

pub fn close() { if let Some(h) = with(|p| p.hwnd) { let _ = unsafe { DestroyWindow(h) }; } }

pub fn toggle() {
    if is_open() { return close(); }
    if let Err(e) = unsafe { open() } { log(&format!("panel: {e}")); }
}

unsafe fn open() -> Result<()> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
    let canvas = Canvas::new()?;
    let (font, small, glyph) = (canvas.font(w!("Segoe UI"), 14.0)?, canvas.font(w!("Segoe UI"), 12.0)?, canvas.font(w!("Segoe MDL2 Assets"), 18.0)?);
    let speaker = system::speaker();
    let status = read_status(speaker.as_ref());
    let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, CLASS, w!("Pengaturan dock"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst), None)?;
    PANEL.with(|p| *p.borrow_mut() = Some(Panel {
        hwnd, canvas, scale: 1.0, origin: POINT::default(), font, small, glyph, speaker, status, hover: None, pressed: None, confirm: None,
    }));
    follow_dock();
    redraw();
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd); // so a click elsewhere closes it
    SetTimer(Some(hwnd), 1, 300, None);
    Ok(())
}

fn read_status(speaker: Option<&IAudioEndpointVolume>) -> Status {
    let volume = speaker.and_then(|s| unsafe { Some((s.GetMasterVolumeLevelScalar().ok()?, s.GetMute().ok()?.as_bool())) });
    Status { taskbar: crate::taskbar(), dark: system::dark_mode(), icons: system::desktop_icons(), volume }
}

/// Changing the taskbar moves the dock, and the panel goes along. True when it moved.
fn follow_dock() -> bool {
    let Some((x, bottom, work, scale)) = crate::gear_position() else { return false };
    with(|p| {
        let (w, h) = ((W * scale).round() as i32, (H * scale).round() as i32);
        let to = POINT { x: (x - w / 2).min(work.right - w - 8).max(work.left + 8), y: (bottom - h).max(work.top + 8) };
        if to == p.origin && scale == p.scale { return false; }
        (p.origin, p.scale) = (to, scale);
        if let Err(e) = unsafe { p.canvas.resize(w, h, scale) } { log(&format!("panel size: {e}")); }
        true
    }).unwrap_or(false)
}

fn refresh() {
    let status = read_status(with(|p| p.speaker.clone()).flatten().as_ref());
    let changed = with(|p| if p.status != status && p.pressed != Some(Hit::Slider) { p.status = status; true } else { false }) == Some(true);
    if follow_dock() || changed { redraw(); }
}

fn redraw() { with(|p| if let Err(e) = unsafe { p.draw() } { log(&format!("panel draw: {e}")); }); }

/// Clickable areas: x, y, width, height.
fn areas(confirm: bool) -> Vec<(Hit, [f32; 4])> {
    let mut v = vec![
        (Hit::Taskbar(Taskbar::Shown), [16.0, 40.0, 97.0, 34.0]),
        (Hit::Taskbar(Taskbar::Auto), [113.0, 40.0, 98.0, 34.0]),
        (Hit::Taskbar(Taskbar::Hidden), [211.0, 40.0, 97.0, 34.0]),
        (Hit::Dark, [8.0, 86.0, 308.0, 42.0]),
        (Hit::Icons, [8.0, 128.0, 308.0, 42.0]),
        (Hit::Mute, [14.0, 176.0, 38.0, 38.0]),
        (Hit::Slider, [SLIDER.0 - 8.0, 176.0, SLIDER.1 - SLIDER.0 + 16.0, 38.0]),
        (Hit::Settings, [8.0, 312.0, 308.0, 40.0]),
    ];
    if confirm {
        v.push((Hit::Cancel, [16.0, 264.0, 142.0, 34.0]));
        v.push((Hit::Confirm, [166.0, 264.0, 142.0, 34.0]));
    } else {
        for (i, h) in [Hit::Lock, Hit::Sleep, Hit::Restart, Hit::Off].into_iter().enumerate() { v.push((h, [16.0 + 74.0 * i as f32, 236.0, 70.0, 62.0])); }
    }
    v
}

impl Panel {
    unsafe fn draw(&self) -> Result<()> {
        let c = &self.canvas;
        let s = &self.status;
        c.begin()?;
        c.card(0.0, 0.0, W, H, 16.0, 0xF71C1C1F);
        c.write("Taskbar Windows", &self.small, 18.0, 25.0, 0.0, DIM)?;
        c.fill(16.0, 40.0, 292.0, 34.0, 8.0, 0x1AFFFFFF);

        for (hit, [x, y, w, h]) in areas(self.confirm.is_some()) {
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            let hot = self.hover == Some(hit);
            let toggle = |label: &str, on: bool| -> Result<()> {
                c.write(label, &self.font, 18.0, cy, 0.0, WHITE)?;
                c.fill(268.0, cy - 10.0, 40.0, 20.0, 10.0, if on { ACCENT } else { 0x40FFFFFF });
                c.fill(if on { 291.0 } else { 271.0 }, cy - 7.0, 14.0, 14.0, 7.0, 0xFFFFFFFF);
                Ok(())
            };
            let button = |glyph: &str, label: &str| -> Result<()> {
                c.write(glyph, &self.glyph, cx, y + 22.0, 0.5, WHITE)?;
                c.write(label, &self.small, cx, y + 46.0, 0.5, WHITE)
            };
            match hit {
                Hit::Taskbar(t) if t == s.taskbar => c.fill(x + 2.0, y + 2.0, w - 4.0, h - 4.0, 6.0, ACCENT),
                Hit::Slider | Hit::Cancel | Hit::Confirm => {}
                _ if hot => c.fill(x, y, w, h, 8.0, 0x14FFFFFF),
                _ => {}
            }
            match hit {
                Hit::Taskbar(Taskbar::Shown) => c.write("Tampil", &self.small, cx, cy, 0.5, WHITE)?,
                Hit::Taskbar(Taskbar::Auto) => c.write("Otomatis", &self.small, cx, cy, 0.5, WHITE)?,
                Hit::Taskbar(Taskbar::Hidden) => c.write("Hilang", &self.small, cx, cy, 0.5, WHITE)?,
                Hit::Dark => toggle("Mode gelap", s.dark)?,
                Hit::Icons => toggle("Ikon desktop", s.icons)?,
                Hit::Mute => c.write(if s.volume.is_some_and(|v| !v.1) { "\u{E767}" } else { "\u{E74F}" }, &self.glyph, cx, cy, 0.5, WHITE)?,
                Hit::Slider => match s.volume {
                    Some((level, muted)) => {
                        let at = SLIDER.0 + (SLIDER.1 - SLIDER.0) * level;
                        c.fill(SLIDER.0, cy - 2.0, SLIDER.1 - SLIDER.0, 4.0, 2.0, 0x40FFFFFF);
                        c.fill(SLIDER.0, cy - 2.0, at - SLIDER.0, 4.0, 2.0, if muted { DIM } else { ACCENT });
                        c.fill(at - 8.0, cy - 8.0, 16.0, 16.0, 8.0, 0xFFFFFFFF);
                        c.write(&format!("{}%", (level * 100.0).round()), &self.small, 306.0, cy, 1.0, WHITE)?;
                    }
                    None => c.write("Perangkat suara tidak ditemukan", &self.small, SLIDER.0, cy, 0.0, DIM)?,
                },
                Hit::Lock => button("\u{E72E}", "Kunci")?,
                Hit::Sleep => button("\u{E708}", "Sleep")?,
                Hit::Restart => button("\u{E72C}", "Restart")?,
                Hit::Off => button("\u{E7E8}", "Matikan")?,
                Hit::Cancel => { c.fill(x, y, w, h, 8.0, if hot { 0x3DFFFFFF } else { 0x24FFFFFF }); c.write("Batal", &self.font, cx, cy, 0.5, WHITE)?; }
                Hit::Confirm => {
                    c.fill(x, y, w, h, 8.0, if hot { 0xFFD64545 } else { 0xFFC03636 });
                    c.write(if self.confirm == Some(Hit::Restart) { "Restart" } else { "Matikan" }, &self.font, cx, cy, 0.5, 0xFFFFFFFF)?;
                }
                Hit::Settings => { c.write("Buka Settings Windows", &self.font, 18.0, cy, 0.0, WHITE)?; c.write("\u{E8A7}", &self.small_glyph()?, 306.0, cy, 1.0, DIM)?; }
            }
        }
        if let Some(what) = self.confirm {
            c.write(if what == Hit::Restart { "Restart laptop sekarang?" } else { "Matikan laptop sekarang?" }, &self.font, W / 2.0, 246.0, 0.5, WHITE)?;
        }
        c.fill(16.0, 224.0, 292.0, 1.0, 0.0, 0x24FFFFFF);
        c.fill(16.0, 306.0, 292.0, 1.0, 0.0, 0x24FFFFFF);
        c.present(self.hwnd, self.origin, 1.0)
    }

    fn small_glyph(&self) -> Result<IDWriteTextFormat> { self.canvas.font(w!("Segoe MDL2 Assets"), 14.0) }

    fn hit(&self, (x, y): (f32, f32)) -> Option<Hit> {
        areas(self.confirm.is_some()).into_iter().find(|(_, [l, t, w, h])| x >= *l && x < l + w && y >= *t && y < t + h).map(|a| a.0)
    }

    fn set_volume(&mut self, level: f32) {
        let (Some(s), Some(v)) = (&self.speaker, &mut self.status.volume) else { return };
        *v = (level.clamp(0.0, 1.0), false);
        unsafe {
            let _ = s.SetMasterVolumeLevelScalar(v.0, std::ptr::null());
            let _ = s.SetMute(false, std::ptr::null());
        }
    }

    fn drag_slider(&mut self, x: f32) { self.set_volume((x - SLIDER.0) / (SLIDER.1 - SLIDER.0)); }
}

fn act(hit: Hit) {
    let Some(status) = with(|p| p.status.clone()) else { return };
    match hit {
        Hit::Taskbar(t) => crate::set_taskbar(t),
        Hit::Dark => system::set_dark_mode(!status.dark),
        Hit::Icons => system::toggle_desktop_icons(),
        Hit::Mute => {
            if let (Some(Some(s)), Some((_, muted))) = (with(|p| p.speaker.clone()), status.volume) { let _ = unsafe { s.SetMute(!muted, std::ptr::null()) }; }
        }
        Hit::Slider => {}
        Hit::Lock => { close(); system::lock(); }
        Hit::Sleep => { close(); system::sleep(); }
        Hit::Restart | Hit::Off => { with(|p| p.confirm = Some(hit)); }
        Hit::Cancel => { with(|p| p.confirm = None); }
        Hit::Confirm => {
            let restart = with(|p| p.confirm) == Some(Some(Hit::Restart));
            close();
            if let Err(e) = system::shut_down(restart) { crate::show_error(&format!("Perintah gagal dijalankan: {e}")); }
        }
        Hit::Settings => { close(); crate::launch(Entry { name: "Settings".into(), path: "ms-settings:".into() }); }
    }
    refresh();
    redraw();
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let point = |p: &Panel| ((l.0 & 0xFFFF) as i16 as f32 / p.scale, ((l.0 >> 16) & 0xFFFF) as i16 as f32 / p.scale);
    match m {
        WM_MOUSEMOVE => {
            let changed = with(|p| {
                let at = point(p);
                if p.pressed == Some(Hit::Slider) { p.drag_slider(at.0); return true; }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                let hit = p.hit(at);
                std::mem::replace(&mut p.hover, hit) != hit
            });
            if changed == Some(true) { redraw(); }
        }
        WM_MOUSELEAVE => { with(|p| p.hover = None); redraw(); }
        WM_LBUTTONDOWN => {
            with(|p| {
                let at = point(p);
                p.pressed = p.hit(at);
                SetCapture(h);
                if p.pressed == Some(Hit::Slider) { p.drag_slider(at.0); }
            });
            redraw();
        }
        WM_LBUTTONUP => {
            let hit = with(|p| { let _ = ReleaseCapture(); let at = point(p); p.pressed.take().filter(|&x| p.hit(at) == Some(x)) });
            if let Some(Some(hit)) = hit { act(hit); }
        }
        WM_CAPTURECHANGED => { with(|p| p.pressed = None); }
        WM_MOUSEWHEEL => {
            let step = (w.0 >> 16) as i16 as f32 / 120.0 * 0.02;
            with(|p| if let Some((v, _)) = p.status.volume { p.set_volume(v + step) });
            redraw();
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => close(),
        WM_ACTIVATE if w.0 & 0xFFFF == WA_INACTIVE as usize => { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        WM_TIMER => { system::refresh_taskbar(); refresh(); }
        WM_NCDESTROY => {
            let panel = PANEL.with(|p| p.borrow_mut().take());
            drop(panel);
            return DefWindowProcW(h, m, w, l);
        }
        _ => return DefWindowProcW(h, m, w, l),
    }
    LRESULT(0)
}
