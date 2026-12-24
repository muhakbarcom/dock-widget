#![windows_subsystem = "windows"]
//! The dock itself.
mod canvas;
mod panel;
mod picker;
mod shell;
mod status;
mod store;
mod system;
mod theme;

use canvas::Canvas;
use shell::{wide, Event, Job, WM_EVENT};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    process::Child,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};
use status::{Cell, Status};
use store::{Config, Entry, HideMode};
use system::Taskbar;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Direct2D::{Common::*, *}, DirectWrite::*, Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW, Registry::*},
        UI::{Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};
use windows_numerics::Vector2;

// Sizes are in 96-dpi units; the render target scales them.
const GAP: f32 = 10.0;
const PAD: f32 = 11.0;
const SEP: f32 = 15.0;
const MARGIN: f32 = 8.0;
const HEIGHT: f32 = 300.0;
const SIDE: f32 = 190.0;
const WM_REVEAL: u32 = WM_APP + 2;
const WM_TASKBAR: u32 = WM_APP + 3;
const WM_STATUS: u32 = WM_APP + 4;
const POLL: usize = 1;
const SCAN: usize = 2;
/// Fixed buttons after the separator, in order.
const BUTTONS: [&str; 3] = ["Start", "Pengaturan", "Tambah aplikasi"];
const START: usize = 0;
const GEAR: usize = 1;
const CLASS: PCWSTR = w!("DockWidgetRust");
const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: PCWSTR = w!("DockWidgetRust");

struct Tile {
    id: u32, entry: Entry, icon: Option<ID2D1Bitmap>, loaded: bool,
    exe: String, has_args: bool, windows: Vec<HWND>,
    slide: f32, bounce: f32,
}

/// Where things ended up in the last layout. `slots` holds the tiles, then BUTTONS, then the status cells.
#[derive(Default)]
struct Layout { slots: Vec<(f32, f32)>, separators: Vec<f32>, pill: (f32, f32) }

struct Dock {
    hwnd: HWND, config: Config, tiles: Vec<Tile>, next_id: u32,
    jobs: Sender<Job>, events: Receiver<Event>,
    canvas: Canvas, font: IDWriteTextFormat, letter: IDWriteTextFormat, guard: Option<Child>, status: Status,
    origin: POINT, scale: f32, work: RECT, screen: RECT,
    width: f32, icon: f32, layout: Layout,
    mouse_x: f32, hover: f32, visible: f32, motion: bool,
    mouse_in: bool, want_visible: bool, shown: bool, animating: bool, menu_open: bool,
    pressed: Option<usize>, dragging: bool, press_at: (f32, f32), drag_at: (f32, f32),
    last_frame: Instant, hide_at: Instant, reveal_until: Instant, last_foreground: HWND,
    error: Option<String>,
}

thread_local!(static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) });

/// Windows can call back into us in the middle of a call. Such nested messages get None and default handling,
/// so anything that runs its own message loop (menus, dialogs) must be started outside `with`.
fn with<R>(f: impl FnOnce(&mut Dock) -> R) -> Option<R> {
    DOCK.with(|d| d.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn show_error(text: &str) {
    unsafe { MessageBoxW(None, PCWSTR(wide(text).as_ptr()), w!("Dock Widget"), MB_ICONWARNING | MB_SETFOREGROUND) };
}

pub fn add_entry(e: Entry) { with(|d| { let end = d.tiles.len(); d.add(e, end) }); }

pub fn add_file(path: &Path, index: usize) {
    with(|d| match Entry::from_file(path) {
        Ok(e) => d.add(e, index),
        Err(e) => d.error = Some(format!("{} gagal ditambahkan: {e}", path.display())),
    });
}

/// Moves `v` toward `target`; true while still on the way.
fn approach(v: &mut f32, target: f32, rate: f32, dt: f32) -> bool {
    *v += (target - *v) * (1.0 - (-rate * dt).exp());
    if (*v - target).abs() > 0.004 { return true; }
    *v = target;
    false
}

impl Dock {
    unsafe fn new(hwnd: HWND) -> Result<Dock> {
        let canvas = Canvas::new()?;
        let (font, letter) = (canvas.font(w!("Segoe UI"), 13.0)?, canvas.font(w!("Segoe UI"), 20.0)?);
        let mut motion = BOOL(1);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut motion).cast()), Default::default());
        let (jobs, events) = shell::start_worker(hwnd);
        let mut config = Config::load();
        let items = std::mem::take(&mut config.items);
        let now = Instant::now();
        let mut dock = Dock {
            hwnd, config, tiles: vec![], next_id: 0, jobs, events, canvas, font, letter, guard: None, status: Status::read(),
            origin: POINT::default(), scale: 1.0,
            work: RECT::default(), screen: RECT::default(), width: 0.0, icon: 48.0, layout: Layout::default(),
            mouse_x: 0.0, hover: 0.0, visible: 1.0, motion: motion.as_bool(),
            mouse_in: false, want_visible: true, shown: false, animating: false, menu_open: false,
            pressed: None, dragging: false, press_at: (0.0, 0.0), drag_at: (0.0, 0.0),
            last_frame: now, hide_at: now, reveal_until: now, last_foreground: HWND::default(), error: None,
        };
        for e in items { let t = dock.tile(e); dock.tiles.push(t); }
        dock.place();
        dock.reveal();
        Ok(dock)
    }

    // ---- tiles ----

    fn tile(&mut self, entry: Entry) -> Tile {
        self.next_id += 1;
        let _ = self.jobs.send(Job::Load { id: self.next_id, entry: entry.clone() });
        Tile { id: self.next_id, entry, icon: None, loaded: false, exe: String::new(), has_args: false, windows: vec![], slide: 0.0, bounce: 0.0 }
    }

    fn add(&mut self, e: Entry, index: usize) {
        let t = self.tile(e);
        self.reorder(|tiles| tiles.insert(index.min(tiles.len()), t));
        self.save();
        self.place();
    }

    fn remove(&mut self, i: usize) {
        let entry = self.tiles[i].entry.clone();
        self.reorder(|tiles| { tiles.remove(i); });
        self.save();
        entry.delete_link();
        self.place();
    }

    /// Applies a change to the list and lets tiles glide to their new places.
    fn reorder(&mut self, change: impl FnOnce(&mut Vec<Tile>)) {
        let before: Vec<u32> = self.tiles.iter().map(|t| t.id).collect();
        change(&mut self.tiles);
        let step = self.icon + GAP;
        // Rest positions count from the pill's left edge, which moves too when the count changes.
        let recenter = (self.tiles.len() as f32 - before.len() as f32) * step / 2.0;
        if self.motion {
            for (i, t) in self.tiles.iter_mut().enumerate() {
                if let Some(old) = before.iter().position(|&id| id == t.id) { t.slide += (old as f32 - i as f32) * step + recenter; }
            }
        }
        self.animate();
    }

    fn save(&mut self) {
        self.config.items = self.tiles.iter().map(|t| t.entry.clone()).collect();
        if let Err(e) = self.config.save() { self.error = Some(format!("Pengaturan dock gagal disimpan: {e}")); }
    }

    fn on_events(&mut self) -> Vec<Event> {
        let mut for_picker = vec![];
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Loaded { id, icon, exe, has_args } => {
                    let bitmap = icon.and_then(|i| unsafe {
                        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: self.canvas.target.GetPixelFormat(), dpiX: 96.0, dpiY: 96.0 };
                        self.canvas.target.CreateBitmap(D2D_SIZE_U { width: i.size, height: i.size }, Some(i.px.as_ptr().cast()), i.size * 4, &props).ok()
                    });
                    if let Some(t) = self.tiles.iter_mut().find(|t| t.id == id) {
                        (t.icon, t.exe, t.has_args, t.loaded) = (bitmap, exe, has_args, true);
                    }
                    self.scan();
                    self.animate();
                }
                Event::LaunchFailed(text) => self.error = Some(text),
                e => for_picker.push(e),
            }
        }
        for_picker
    }

    // ---- layout and animation ----

    fn pill_height(&self) -> f32 { self.icon + 2.0 * PAD }
    fn pill_top(&self) -> f32 { HEIGHT - MARGIN - self.pill_height() }
    fn sep(&self) -> f32 { if self.tiles.is_empty() { 0.0 } else { SEP } }
    fn cells(&self) -> Vec<Cell> { if self.config.show_status { self.status.cells() } else { vec![] } }
    fn rest_width(&self) -> f32 {
        let cells = self.cells();
        let status: f32 = cells.iter().map(|c| c.width() * self.icon + GAP).sum();
        2.0 * PAD + (self.tiles.len() + BUTTONS.len()) as f32 * (self.icon + GAP) + self.sep() + status + if cells.is_empty() { 0.0 } else { SEP }
    }
    fn rest_left(&self) -> f32 { (self.width - self.rest_width()) / 2.0 }

    /// Reads the primary screen and sizes the window to fit above the taskbar.
    fn place(&mut self) {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
            (self.work, self.screen, self.scale) = (info.rcWork, info.rcMonitor, dpi as f32 / 96.0);
            if !self.config.hide_taskbar {
                self.work.bottom = self.work.bottom.min(self.screen.bottom - system::sliding_taskbar_height());
            }

            let area = (self.work.right - self.work.left) as f32 / self.scale;
            let cells = self.cells();
            let icons = (self.tiles.len() + BUTTONS.len()) as f32;
            let gaps = 2.0 * PAD + 2.0 * SEP + (icons + cells.len() as f32) * GAP;
            let units = icons + cells.iter().map(|c| c.width()).sum::<f32>();
            self.icon = self.config.icon_size.min((area * 0.92 - gaps) / units).max(20.0);
            let w = ((self.rest_width() + 2.0 * SIDE).min(area) * self.scale).round() as i32;
            let h = (HEIGHT * self.scale).round() as i32;
            self.width = w as f32 / self.scale;
            self.origin = POINT { x: self.work.left + (self.work.right - self.work.left - w) / 2, y: self.work.bottom - h };
            if let Err(e) = self.canvas.resize(w, h, self.scale) { store::log(&format!("bitmap: {e}")); }
        }
        self.animate();
    }

    fn animate(&mut self) {
        if !self.animating { self.animating = true; self.last_frame = Instant::now(); }
    }

    fn frame(&mut self) {
        let dt = self.last_frame.elapsed().as_secs_f32().min(0.05);
        self.last_frame = Instant::now();
        let grow = self.mouse_in && !self.dragging && !self.menu_open && self.motion;
        let mut busy = approach(&mut self.hover, grow as u8 as f32, 16.0, dt);
        busy |= approach(&mut self.visible, self.want_visible as u8 as f32, if self.motion { 14.0 } else { 1e6 }, dt);
        for t in &mut self.tiles {
            busy |= approach(&mut t.slide, 0.0, 16.0, dt);
            t.bounce = (t.bounce - dt).max(0.0);
            busy |= t.bounce > 0.0;
        }
        self.arrange();
        if let Err(e) = unsafe { self.draw() } { store::log(&format!("draw: {e}")); }
        self.animating = busy;
    }

    /// Icons grow near the cursor, and the row is shifted so the point under the cursor stays put.
    fn arrange(&mut self) {
        let (left, cell, radius, mx) = (self.rest_left(), self.icon + GAP, self.icon * 2.6, self.mouse_x);
        let (mut rest, mut grown, mut shift) = (left + PAD, left + PAD, 0.0);
        let mut advance = |rest: &mut f32, grown: &mut f32, rest_w: f32, grown_w: f32| {
            if mx >= *rest + rest_w { shift = *grown + grown_w - *rest - rest_w; }
            else if mx > *rest { shift = *grown + (mx - *rest) / rest_w * grown_w - mx; }
            *rest += rest_w;
            *grown += grown_w;
        };
        let n = self.tiles.len();
        let mut slots = std::mem::take(&mut self.layout.slots);
        slots.clear();
        let mut separators = vec![];
        for i in 0..n + BUTTONS.len() {
            if i == n && n > 0 { separators.push(grown + SEP / 2.0); advance(&mut rest, &mut grown, SEP, SEP); }
            let d = (mx - (rest + cell / 2.0)).abs();
            let near = if d < radius { (d / radius * std::f32::consts::FRAC_PI_2).cos().powi(2) } else { 0.0 };
            let size = self.icon * (1.0 + 0.55 * self.hover * near);
            slots.push((grown + GAP / 2.0, size));
            advance(&mut rest, &mut grown, cell, size + GAP);
        }
        for (i, cell) in self.cells().into_iter().enumerate() {
            if i == 0 { separators.push(grown + SEP / 2.0); advance(&mut rest, &mut grown, SEP, SEP); }
            let w = cell.width() * self.icon;
            slots.push((grown + GAP / 2.0, w));
            advance(&mut rest, &mut grown, w + GAP, w + GAP);
        }
        for s in &mut slots { s.0 -= shift; }
        for s in &mut separators { *s -= shift; }
        self.layout = Layout { slots, separators, pill: (left - shift, grown - left + PAD) };
    }

    unsafe fn draw(&mut self) -> Result<()> {
        let (c, rt) = (&self.canvas, &self.canvas.target);
        let (top, height, n) = (self.pill_top(), self.pill_height(), self.tiles.len());
        c.begin()?;
        let (x, w) = self.layout.pill;
        c.card(x, top, w, height, 20.0, 0xE61C1C1F);
        for sx in &self.layout.separators {
            let sh = self.icon * 0.7;
            c.fill(sx - 0.5, top + (height - sh) / 2.0, 1.0, sh, 0.0, 0x40FFFFFF);
        }

        let held = self.pressed.filter(|_| self.dragging);
        let place = |i: usize| {
            let (x, size) = self.layout.slots[i];
            if i >= n + BUTTONS.len() { return (x, top + PAD, size); }
            let (slide, bounce) = self.tiles.get(i).map_or((0.0, 0.0), |t| (t.slide, t.bounce));
            let y = top + PAD + self.icon - 2.0 - size - (bounce * std::f32::consts::PI / 0.4).sin().abs() * 16.0 * bounce.min(1.0);
            if held == Some(i) { (self.drag_at.0 - size / 2.0, y.min(self.drag_at.1 - size / 2.0).max(0.0), size) } else { (x + slide, y, size) }
        };
        let order = (0..n + BUTTONS.len()).filter(|&i| held != Some(i)).chain(held);
        for i in order {
            let (x, y, size) = place(i);
            let area = D2D_RECT_F { left: x, top: y, right: x + size, bottom: y + size };
            // The nearly invisible fill keeps transparent icon corners clickable.
            rt.FillRectangle(&area, c.brush(0x01000000));
            let Some(t) = self.tiles.get(i) else {
                c.fill(x, y, size, size, 12.0, 0x24FFFFFF);
                self.draw_button(i - n, x + size / 2.0, y + size / 2.0, size)?;
                continue;
            };
            if let Some(icon) = &t.icon {
                let opacity = if held == Some(i) && self.will_remove() { 0.45 } else { 1.0 };
                rt.DrawBitmap(icon, Some(&area), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            } else if t.loaded {
                c.fill(x, y, size, size, 12.0, 0x24FFFFFF);
                let first = t.entry.name.chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
                c.write(&first, &self.letter, x + size / 2.0, y + size / 2.0, 0.5, 0xFFFFFFFF)?;
            }
            if !t.windows.is_empty() && held != Some(i) {
                c.fill(x + size / 2.0 - 2.0, HEIGHT - MARGIN - 8.0, 4.0, 4.0, 2.0, 0xFFE8E8EC);
            }
        }

        let hot = self.slot_at(self.mouse_x).filter(|_| self.mouse_in && !self.menu_open && held.is_none());
        for (k, cell) in self.cells().into_iter().enumerate() {
            let i = n + BUTTONS.len() + k;
            let (x, y, w) = place(i);
            c.fill(x - 3.0, y, w + 6.0, self.icon, 8.0, if hot == Some(i) { 0x1FFFFFFF } else { 0x01000000 });
            self.draw_status(cell, x, y + self.icon / 2.0, w)?;
        }

        let labelled = held.or_else(|| if self.mouse_in && !self.menu_open && !panel::is_open() { self.slot_at(self.mouse_x) } else { None });
        if let Some(i) = labelled {
            let name = if held.is_some() && self.will_remove() { "Lepas untuk menghapus".into() }
                else if let Some(t) = self.tiles.get(i) { t.entry.name.clone() }
                else if let Some(b) = BUTTONS.get(i - n) { b.to_string() }
                else { self.cells().get(i - n - BUTTONS.len()).map_or(String::new(), |&cell| self.status.label(cell)) };
            let (l, w, h) = c.text(&name, &self.font)?;
            let (x, y, size) = place(i);
            let (bw, bh) = (w + 22.0, h + 12.0);
            let bx = (x + size / 2.0 - bw / 2.0).clamp(0.0, (self.width - bw).max(0.0)).round();
            let by = (y - bh - 8.0).max(0.0).round();
            c.card(bx, by, bw, bh, 8.0, 0xF01C1C1F);
            rt.DrawTextLayout(Vector2 { X: bx + 11.0, Y: by + 5.0 }, &l, c.brush(0xFFFFFFFF), D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let at = POINT { y: self.origin.y + ((1.0 - self.visible) * 24.0 * self.scale) as i32, ..self.origin };
        c.present(self.hwnd, at, self.visible)?;
        let show = self.visible > 0.0;
        if show != self.shown {
            self.shown = show;
            let _ = ShowWindow(self.hwnd, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        Ok(())
    }

    unsafe fn draw_button(&self, button: usize, cx: f32, cy: f32, size: f32) -> Result<()> {
        const INK: u32 = 0xFFE8E8EC;
        let (c, arm) = (&self.canvas, size * 0.18);
        match button {
            START => {
                let pane = arm - 1.0;
                for (dx, dy) in [(-arm, -arm), (1.0, -arm), (-arm, 1.0), (1.0, 1.0)] { c.fill(cx + dx, cy + dy, pane, pane, 1.0, INK); }
            }
            GEAR => c.write("\u{E713}", &c.font(w!("Segoe MDL2 Assets"), size * 0.44)?, cx, cy, 0.5, INK)?,
            _ => {
                c.fill(cx - arm, cy - 1.0, arm * 2.0, 2.0, 1.0, INK);
                c.fill(cx - 1.0, cy - arm, 2.0, arm * 2.0, 1.0, INK);
            }
        }
        Ok(())
    }

    fn draw_status(&self, cell: Cell, x: f32, cy: f32, w: f32) -> Result<()> {
        const INK: u32 = 0xFFE8E8EC;
        let (c, s, size) = (&self.canvas, &self.status, self.icon);
        let symbols = c.font(w!("Segoe MDL2 Assets"), size * 0.36)?;
        let glyph = s.glyph(cell).to_string();
        match cell {
            Cell::Network | Cell::Volume => c.write(&glyph, &symbols, x + w / 2.0, cy, 0.5, INK),
            Cell::Battery => {
                c.write(&glyph, &symbols, x, cy, 0.0, INK)?;
                c.write(&s.percent(), &c.font(w!("Segoe UI"), size * 0.25)?, x + w, cy, 1.0, INK)
            }
            Cell::Clock => {
                c.write(s.time(), &c.font(w!("Segoe UI"), size * 0.29)?, x + w / 2.0, cy - size * 0.17, 0.5, INK)?;
                c.write(s.date(), &c.font(w!("Segoe UI"), size * 0.23)?, x + w / 2.0, cy + size * 0.19, 0.5, 0xFFB4B4BC)
            }
        }
    }

    /// Picks up new status values. A battery that appears or disappears changes the dock's width.
    fn update_status(&mut self) {
        let now = Status::read();
        if now == self.status { return; }
        let resize = now.cells() != self.status.cells();
        self.status = now;
        if resize { self.place() } else { self.animate() }
    }

    fn slot_at(&self, x: f32) -> Option<usize> {
        self.layout.slots.iter().position(|&(left, size)| x >= left - GAP / 2.0 && x < left + size + GAP / 2.0)
    }

    // ---- mouse ----

    fn will_remove(&self) -> bool { self.drag_at.1 < self.pill_top() - 70.0 }

    fn on_move(&mut self, p: (f32, f32)) {
        if !self.mouse_in {
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            let _ = unsafe { TrackMouseEvent(&mut t) };
        }
        self.mouse_x = p.0;
        self.mouse_in = true;
        if let Some(from) = self.pressed.filter(|&i| i < self.tiles.len()) {
            self.drag_at = p;
            if (p.0 - self.press_at.0).hypot(p.1 - self.press_at.1) > 7.0 { self.dragging = true; }
            if self.dragging && !self.will_remove() {
                let to = ((p.0 - self.rest_left() - PAD) / (self.icon + GAP)).floor().clamp(0.0, (self.tiles.len() - 1) as f32) as usize;
                if from != to {
                    self.pressed = Some(to);
                    self.reorder(|tiles| { let t = tiles.remove(from); tiles.insert(to, t); });
                }
            }
        }
        self.animate();
    }

    fn on_down(&mut self, p: (f32, f32)) {
        self.pressed = self.slot_at(p.0);
        (self.press_at, self.drag_at) = (p, p);
        unsafe { SetCapture(self.hwnd) };
    }

    /// Returns what was clicked after the tiles: one of BUTTONS, then the status cells.
    fn on_up(&mut self, p: (f32, f32)) -> Option<usize> {
        let Some(i) = self.pressed.take() else { return None };
        let dragged = std::mem::take(&mut self.dragging);
        let _ = unsafe { ReleaseCapture() };
        self.mouse_in = p.1 >= self.pill_top() && self.slot_at(p.0).is_some();
        self.animate();
        if dragged {
            self.tiles[i].slide = 0.0;
            if self.will_remove() { self.remove(i) } else { self.save() }
        } else if self.slot_at(p.0) == Some(i) && p.1 >= self.pill_top() - self.icon {
            if i >= self.tiles.len() { return Some(i - self.tiles.len()); }
            self.open(i, unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
        }
        None
    }

    fn cancel_press(&mut self) {
        if self.pressed.take().is_none() { return; }
        if std::mem::take(&mut self.dragging) { self.save(); }
        self.mouse_in = false;
        self.animate();
    }

    fn open(&mut self, i: usize, new_window: bool) {
        self.scan();
        let (motion, last) = (self.motion, self.last_foreground);
        let t = &mut self.tiles[i];
        if let (false, Some(&first)) = (new_window, t.windows.first()) {
            unsafe {
                if t.windows.contains(&last) && !IsIconic(last).as_bool() { let _ = ShowWindowAsync(last, SW_MINIMIZE); return; }
                if IsIconic(first).as_bool() { let _ = ShowWindowAsync(first, SW_RESTORE); }
                let _ = SetForegroundWindow(first);
            }
            return;
        }
        if motion { t.bounce = 1.2; }
        let _ = self.jobs.send(Job::Launch(t.entry.clone()));
        self.animate();
    }

    // ---- showing, hiding, running apps ----

    fn reveal(&mut self) { self.reveal_until = Instant::now() + Duration::from_secs(4); }

    fn update_visibility(&mut self) {
        let now = Instant::now();
        let left = self.origin.x + (self.rest_left() * self.scale) as i32;
        let right = left + (self.rest_width() * self.scale) as i32;
        let (top, bottom) = (self.origin.y + (self.pill_top() * self.scale) as i32, self.work.bottom);
        let (mut covered, mut fullscreen, mut c) = (false, false, POINT::default());
        unsafe {
            let fg = GetForegroundWindow();
            let mut pid = 0;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if !fg.is_invalid() && pid != std::process::id() { self.last_foreground = fg; }
            let fg = self.last_foreground;
            if !fg.is_invalid() && !IsIconic(fg).as_bool() && !["", "Progman", "WorkerW", "Shell_TrayWnd"].contains(&shell::class_of(fg).as_str()) {
                let mut r = RECT::default();
                let _ = DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), size_of::<RECT>() as u32);
                covered = r.left < right && r.right > left && r.top < bottom && r.bottom > top;
                let s = self.screen;
                fullscreen = r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom;
            }
            let _ = GetCursorPos(&mut c);
        }
        let edge = self.screen.bottom;
        let in_column = !fullscreen && c.x >= left && c.x <= right && c.y < edge;
        let engaged = self.menu_open || self.dragging || picker::is_open() || panel::is_open() || now < self.reveal_until
            || (in_column && c.y >= edge - 2) // the bottom screen edge calls the dock
            || (self.want_visible && (self.mouse_in || (in_column && c.y >= top)));
        let show = engaged || !fullscreen && match self.config.mode { HideMode::Always => true, HideMode::Smart => !covered, HideMode::Auto => false };
        if show { self.hide_at = now + Duration::from_millis(350); }
        let want = show || now < self.hide_at;
        if want != self.want_visible {
            self.want_visible = want;
            if want { self.scan(); status::refresh(); self.update_status(); }
            self.animate();
        }
    }

    fn scan(&mut self) {
        let windows = shell::app_windows();
        let mut changed = false;
        for t in &mut self.tiles {
            let id = t.entry.path.strip_prefix(shell::APPS).unwrap_or("");
            let found: Vec<HWND> = windows.iter().filter(|w| {
                (!id.is_empty() && w.app_id.eq_ignore_ascii_case(id)) || (!t.exe.is_empty() && !t.has_args && w.exe.eq_ignore_ascii_case(&t.exe))
            }).map(|w| w.hwnd).collect();
            changed |= found.is_empty() != t.windows.is_empty();
            t.windows = found;
        }
        if changed { self.animate(); }
    }
}

// ---- taskbar ----

pub fn taskbar() -> Taskbar {
    if with(|d| d.config.hide_taskbar) == Some(true) { Taskbar::Hidden } else if system::taskbar_auto() { Taskbar::Auto } else { Taskbar::Shown }
}

pub fn set_taskbar(to: Taskbar) {
    let from = taskbar();
    if from == to { return; }
    if to == Taskbar::Hidden {
        with(|d| { d.config.hide_taskbar = true; d.config.taskbar_was_auto = from == Taskbar::Auto; d.save(); });
        take_taskbar();
    } else {
        let guard = with(|d| { d.config.hide_taskbar = false; d.save(); d.guard.take() }).flatten();
        if let Some(mut g) = guard { let _ = g.kill(); let _ = g.wait(); }
        system::show_taskbar(to == Taskbar::Auto);
    }
    with(|d| d.place());
}

/// Hides the taskbar if the settings say so, with a guard that gives it back once the dock is closed or dies.
/// The setting stays, so the next start hides it again.
fn take_taskbar() {
    let Some(auto) = with(|d| d.config.hide_taskbar.then_some(d.config.taskbar_was_auto)).flatten() else { return };
    let guard = system::start_guard(auto);
    if guard.is_none() { // without a guard a crash would leave the user with no taskbar
        with(|d| { d.config.hide_taskbar = false; d.save(); d.error = Some("Taskbar batal disembunyikan karena proses penjaganya gagal jalan.".into()); });
        return;
    }
    with(|d| d.guard = guard);
    system::set_taskbar_auto(true); // the timer hides it once this is done
}

/// Middle of the gear button and where a panel above it should end, in screen pixels.
pub fn gear_position() -> Option<(i32, i32, RECT, f32)> {
    with(|d| {
        let x = d.rest_left() + PAD + d.sep() + (d.tiles.len() as f32 + GEAR as f32 + 0.5) * (d.icon + GAP);
        (d.origin.x + (x * d.scale) as i32, d.origin.y + ((d.pill_top() - 14.0) * d.scale) as i32, d.work, d.scale)
    })
}

fn open_status(cell: Cell) {
    let (name, path) = match cell {
        Cell::Volume => return panel::toggle(),
        Cell::Network => ("Pengaturan jaringan", if with(|d| d.status.on_wifi()) == Some(true) { "ms-settings:network-wifi" } else { "ms-settings:network-status" }),
        Cell::Battery => ("Pengaturan baterai", "ms-settings:batterysaver"),
        Cell::Clock => ("Pusat notifikasi", "ms-actioncenter:"),
    };
    launch(Entry { name: name.into(), path: path.into() });
}

pub fn launch(e: Entry) { with(|d| { let _ = d.jobs.send(Job::Launch(e)); }); }

// ---- menu ----

fn starts_with_windows() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

fn set_startup(on: bool) -> bool {
    unsafe {
        if !on { return RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME) == ERROR_SUCCESS; }
        let Ok(exe) = std::env::current_exe() else { return false };
        let v = wide(&format!("\"{}\"", exe.display()));
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2) == ERROR_SUCCESS
    }
}

unsafe fn show_menu(x: f32) -> Result<()> {
    const SIZES: [(&str, f32); 3] = [("Kecil", 38.0), ("Sedang", 48.0), ("Besar", 60.0)];
    const MODES: [(&str, HideMode); 3] = [("Selalu tampil", HideMode::Always), ("Sembunyi saat tertutup jendela", HideMode::Smart), ("Selalu sembunyi otomatis", HideMode::Auto)];
    let Some((hwnd, tile, size, mode, status)) = with(|d| {
        d.menu_open = true;
        d.frame();
        (d.hwnd, d.slot_at(x).and_then(|i| d.tiles.get(i)).map(|t| (t.id, !t.windows.is_empty())), d.config.icon_size, d.config.mode, d.config.show_status)
    }) else { return Ok(()) };

    let menu = CreatePopupMenu()?;
    let item = |m: HMENU, id: usize, text: &str, checked: bool| AppendMenuW(m, if checked { MF_CHECKED } else { MF_STRING }, id, PCWSTR(wide(text).as_ptr()));
    if let Some((_, running)) = tile {
        item(menu, 1, if running { "Buka jendela baru" } else { "Buka" }, false)?;
        item(menu, 2, "Hapus dari dock", false)?;
        AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
    }
    item(menu, 3, "Tambah aplikasi...", false)?;
    let sizes = CreatePopupMenu()?;
    for (i, (text, px)) in SIZES.iter().enumerate() { item(sizes, 10 + i, text, *px == size)?; }
    AppendMenuW(menu, MF_POPUP, sizes.0 as usize, w!("Ukuran ikon"))?;
    let modes = CreatePopupMenu()?;
    for (i, (text, m)) in MODES.iter().enumerate() { item(modes, 20 + i, text, *m == mode)?; }
    AppendMenuW(menu, MF_POPUP, modes.0 as usize, w!("Tampilan"))?;
    item(menu, 6, "Jam dan status", status)?;
    let startup = starts_with_windows();
    item(menu, 4, "Nyala bareng Windows", startup)?;
    AppendMenuW(menu, MF_SEPARATOR, 0, None)?;
    item(menu, 5, "Tutup dock", false)?;

    let mut c = POINT::default();
    let _ = GetCursorPos(&mut c);
    let _ = SetForegroundWindow(hwnd); // otherwise the menu does not close on an outside click
    let picked = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0, c.x, c.y, hwnd, None).0 as usize;
    let _ = DestroyMenu(menu);

    with(|d| {
        d.menu_open = false;
        d.mouse_in = false; // the next mouse move turns it back on
        d.animate();
        let index = tile.and_then(|(id, _)| d.tiles.iter().position(|t| t.id == id));
        match (picked, index) {
            (1, Some(i)) => d.open(i, true),
            (2, Some(i)) => d.remove(i),
            (4, _) => if !set_startup(!startup) { d.error = Some("Pengaturan nyala bareng Windows gagal diubah.".into()); },
            (6, _) => { d.config.show_status = !status; d.save(); d.place(); }
            (10..=12, _) => { d.config.icon_size = SIZES[picked - 10].1; d.save(); d.place(); }
            (20..=22, _) => { d.config.mode = MODES[picked - 20].1; d.save(); }
            _ => {}
        }
    });
    match picked {
        3 => open_picker(),
        5 => DestroyWindow(hwnd)?,
        _ => {}
    }
    Ok(())
}

fn open_picker() {
    if let Some((jobs, work, scale)) = with(|d| (d.jobs.clone(), d.work, d.scale)) { picker::open(&jobs, work, scale); }
}

// ---- window ----

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let handled = on_message(m, w, l);
    if let Some(Some(text)) = with(|d| d.error.take()) { show_error(&text); }
    if handled { LRESULT(if m == WM_MOUSEACTIVATE { MA_NOACTIVATE as isize } else { 0 }) } else { DefWindowProcW(h, m, w, l) }
}

unsafe fn on_message(m: u32, w: WPARAM, l: LPARAM) -> bool {
    let point = |d: &Dock| ((l.0 & 0xFFFF) as i16 as f32 / d.scale, ((l.0 >> 16) & 0xFFFF) as i16 as f32 / d.scale);
    match m {
        WM_MOUSEMOVE => with(|d| d.on_move(point(d))).is_some(),
        WM_MOUSELEAVE => with(|d| if d.pressed.is_none() { d.mouse_in = false; d.animate(); }).is_some(),
        WM_LBUTTONDOWN => with(|d| d.on_down(point(d))).is_some(),
        WM_LBUTTONUP => {
            match with(|d| d.on_up(point(d))).flatten() {
                Some(START) => system::open_start(),
                Some(GEAR) => panel::toggle(),
                Some(i) if i < BUTTONS.len() => open_picker(),
                Some(i) => if let Some(Some(cell)) = with(|d| d.cells().get(i - BUTTONS.len()).copied()) { open_status(cell) },
                None => {}
            }
            true
        }
        WM_MBUTTONDOWN => with(|d| if let Some(i) = d.slot_at(point(d).0).filter(|&i| i < d.tiles.len()) { d.open(i, true) }).is_some(),
        WM_RBUTTONUP => {
            if let Some(x) = with(|d| point(d).0) {
                if let Err(e) = show_menu(x) { store::log(&format!("menu: {e}")); }
            }
            true
        }
        WM_CAPTURECHANGED => with(|d| d.cancel_press()).is_some(),
        WM_MOUSEACTIVATE => true,
        WM_TIMER => with(|d| {
            if w.0 == POLL {
                d.update_visibility();
                if d.config.hide_taskbar { system::keep_taskbar_hidden(); }
            } else if d.want_visible { d.scan(); status::refresh(); d.update_status(); }
            // A menu or dialog runs its own loop, so keep things moving from here meanwhile.
            if d.animating && d.last_frame.elapsed() > Duration::from_millis(150) { d.frame(); }
        }).is_some(),
        WM_EVENT => {
            for e in with(|d| d.on_events()).unwrap_or_default() {
                match e {
                    Event::Apps(a) => picker::set_apps(a),
                    Event::AppIcon(i, icon) => picker::set_icon(i, icon),
                    _ => {}
                }
            }
            true
        }
        WM_REVEAL => with(|d| d.reveal()).is_some(),
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => { system::refresh_taskbar(); with(|d| d.place()); false }
        WM_DROPFILES => {
            let drop = HDROP(w.0 as *mut _);
            let mut p = POINT::default();
            let _ = DragQueryPoint(drop, &mut p);
            let files: Vec<PathBuf> = (0..DragQueryFileW(drop, u32::MAX, None)).map(|i| {
                let mut buf = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let n = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                String::from_utf16_lossy(&buf[..n]).into()
            }).collect();
            DragFinish(drop);
            let index = with(|d| ((p.x as f32 / d.scale - d.rest_left() - PAD) / (d.icon + GAP)).round().max(0.0) as usize).unwrap_or(usize::MAX);
            for (i, f) in files.iter().enumerate() { add_file(f, index.saturating_add(i)); }
            true
        }
        WM_ENDSESSION => {
            // Auto-hide survives a restart, so undo it now; Windows may end the guard before it can.
            if let (true, Some(Some(auto))) = (w.0 != 0, with(|d| std::mem::take(&mut d.config.hide_taskbar).then_some(d.config.taskbar_was_auto))) {
                system::show_taskbar(auto);
                system::finish_taskbar(Duration::from_secs(2));
            }
            true
        }
        WM_STATUS => with(|d| d.update_status()).is_some(),
        WM_TASKBAR => with(|d| d.place()).is_some(),
        WM_DESTROY => {
            panel::close();
            PostQuitMessage(0); true }
        _ => false,
    }
}

fn main() -> Result<()> {
    std::panic::set_hook(Box::new(|p| store::log(&p.to_string())));
    let args: Vec<String> = std::env::args().collect();
    if let [_, flag, pid, auto] = &args[..] {
        if flag == "--guard" { system::run_guard(pid.parse().unwrap_or(0), auto == "true"); return Ok(()); }
    }
    unsafe {
        if let Ok(running) = FindWindowW(CLASS, None) { return PostMessageW(Some(running), WM_REVEAL, WPARAM(0), LPARAM(0)); }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        theme::dark_app();
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        let hwnd = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, CLASS, w!("Dock Widget (Rust)"), WS_POPUP,
            0, 0, 0, 0, None, None, Some(inst), None)?;
        let on = 1i32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, (&raw const on).cast(), 4); // stay visible while a taskbar preview peeks at a window
        DragAcceptFiles(hwnd, true);
        system::init_taskbar();
        let dock = Dock::new(hwnd)?;
        DOCK.with(|d| *d.borrow_mut() = Some(dock));
        SetTimer(Some(hwnd), POLL, 100, None);
        SetTimer(Some(hwnd), SCAN, 1000, None);

        take_taskbar();
        with(|d| d.place());

        loop {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT {
                    // Release COM objects now: at thread exit Windows holds the loader lock and this can hang.
                    let dock = DOCK.with(|d| d.borrow_mut().take());
                    drop(dock);
                    return Ok(());
                }
                if picker::pre_translate(&m) { continue; }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            if with(|d| { if d.animating { d.frame(); } d.animating }) == Some(true) {
                if DwmFlush().is_err() { std::thread::sleep(Duration::from_millis(8)); } // waits for the next screen refresh
            } else {
                let _ = WaitMessage();
            }
        }
    }
}
