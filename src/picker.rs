//! Searchable list of every installed app.
use crate::{shell::*, store::Entry, theme};
use std::{
    cell::RefCell,
    path::Path,
    sync::{atomic::{AtomicBool, Ordering}, mpsc::Sender, Arc},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{Controls::*, Input::KeyboardAndMouse::*, Shell::{Common::COMDLG_FILTERSPEC, *}, WindowsAndMessaging::*},
    },
};

const BG: COLORREF = COLORREF(0x222020);
const FIELD: COLORREF = COLORREF(0x302D2D);
const SELECTED: COLORREF = COLORREF(0x935A12);
const TEXT: COLORREF = COLORREF(0xF4F2F2);
const EDIT: usize = 1;
const LIST: usize = 2;
const BROWSE: usize = 3;

struct Picker {
    hwnd: HWND, edit: HWND, list: HWND, browse: HWND,
    scale: f32, font: HFONT, bg: HBRUSH, field: HBRUSH, selected: HBRUSH,
    apps: Vec<Entry>, icons: Vec<HBITMAP>, status: String, stop: Arc<AtomicBool>,
}

thread_local!(static PICKER: RefCell<Option<Picker>> = const { RefCell::new(None) });

/// None when the picker is closed, or busy in an outer call.
fn with<R>(f: impl FnOnce(&mut Picker) -> R) -> Option<R> {
    PICKER.with(|p| p.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn is_open() -> bool { PICKER.with(|p| p.try_borrow().map_or(true, |p| p.is_some())) }

pub fn open(jobs: &Sender<Job>, work: RECT, scale: f32) {
    if let Some(h) = with(|p| p.hwnd) { let _ = unsafe { SetForegroundWindow(h) }; return; }
    if let Err(e) = unsafe { create(jobs, work, scale) } { crate::store::log(&format!("picker: {e}")); }
}

unsafe fn create(jobs: &Sender<Job>, work: RECT, scale: f32) -> Result<()> {
    let px = |v: f32| (v * scale).round() as i32;
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let bg = CreateSolidBrush(BG);
    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("DockRustPicker"),
        hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default()
    });
    let (w, h) = (px(420.0), px(560.0));
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("DockRustPicker"), w!("Tambah ke dock"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        (work.left + work.right - w) / 2, (work.top + work.bottom - h) / 2, w, h, None, None, Some(inst), None)?;
    let dark = 1i32;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
    let font = CreateFontW(-px(14.0), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
    let child = |class: PCWSTR, title: PCWSTR, style: u32, id: usize| -> Result<HWND> {
        let c = CreateWindowExW(WINDOW_EX_STYLE(0), class, title, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style),
            0, 0, 0, 0, Some(hwnd), Some(HMENU(id as *mut _)), Some(inst), None)?;
        SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
        theme::darken(c);
        Ok(c)
    };
    let edit = child(w!("EDIT"), w!(""), ES_AUTOHSCROLL as u32, EDIT)?;
    let list = child(w!("LISTBOX"), w!("Aplikasi"), WS_VSCROLL.0 | (LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32, LIST)?;
    let browse = child(w!("BUTTON"), w!("Pilih file..."), 0, BROWSE)?;
    SendMessageW(list, LB_SETITEMHEIGHT, Some(WPARAM(0)), Some(LPARAM(px(44.0) as isize)));
    SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Cari aplikasi").0 as isize)));

    let stop = Arc::new(AtomicBool::new(false));
    PICKER.with(|p| *p.borrow_mut() = Some(Picker {
        hwnd, edit, list, browse, scale, font, bg, field: CreateSolidBrush(FIELD), selected: CreateSolidBrush(SELECTED),
        apps: vec![], icons: vec![], status: "Memuat daftar aplikasi...".into(), stop: stop.clone(),
    }));
    let _ = jobs.send(Job::ListApps { icon: px(32.0), stop });
    layout();
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(edit));
    Ok(())
}

fn layout() {
    let Some((hwnd, edit, list, browse, s)) = with(|p| (p.hwnd, p.edit, p.list, p.browse, p.scale)) else { return };
    let px = |v: f32| (v * s).round() as i32;
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
        let _ = MoveWindow(edit, px(26.0), px(25.0), r.right - px(52.0), px(22.0), true);
        let _ = MoveWindow(list, px(16.0), px(66.0), r.right - px(32.0), (r.bottom - px(126.0)).max(0), true);
        let _ = MoveWindow(browse, r.right - px(116.0), r.bottom - px(46.0), px(100.0), px(30.0), true);
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

pub fn set_apps(apps: Vec<Entry>) {
    let failed = apps.is_empty();
    with(|p| { p.icons = vec![HBITMAP::default(); apps.len()]; p.apps = apps; });
    filter();
    if failed { set_status("Daftar aplikasi gagal dimuat. Pakai tombol Pilih file.".into()); }
}

pub fn set_icon(i: usize, icon: Icon) {
    with(|p| unsafe {
        let Some(slot) = p.icons.get_mut(i) else { return };
        let mut bits = std::ptr::null_mut();
        let info = bitmap_info(icon.size as i32, icon.size as i32);
        if let Ok(b) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            std::ptr::copy_nonoverlapping(icon.px.as_ptr(), bits.cast(), icon.px.len());
            if !slot.is_invalid() { let _ = DeleteObject((*slot).into()); }
            *slot = b;
            let _ = InvalidateRect(Some(p.list), None, false);
        }
    });
}

fn set_status(s: String) {
    if let Some((h, list)) = with(|p| { p.status = s; (p.hwnd, p.list) }) {
        let empty = with(|p| p.status.is_empty()).unwrap_or(true);
        unsafe {
            let _ = ShowWindow(list, if empty { SW_SHOWNA } else { SW_HIDE });
            let _ = InvalidateRect(Some(h), None, true);
        }
    }
}

fn filter() {
    let Some((edit, list, loaded)) = with(|p| (p.edit, p.list, !p.apps.is_empty())) else { return };
    if !loaded { return; }
    unsafe {
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(edit, &mut buf) as usize;
        let query = String::from_utf16_lossy(&buf[..n]).trim().to_string();
        let q = query.to_lowercase();
        let hits = with(|p| p.apps.iter().enumerate().filter(|(_, a)| a.name.to_lowercase().contains(&q))
            .map(|(i, a)| (i, wide(&a.name))).collect::<Vec<_>>()).unwrap_or_default();
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(0)), None);
        SendMessageW(list, LB_RESETCONTENT, None, None);
        for (i, name) in &hits {
            let at = SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(name.as_ptr() as isize)));
            SendMessageW(list, LB_SETITEMDATA, Some(WPARAM(at.0 as usize)), Some(LPARAM(*i as isize)));
        }
        SendMessageW(list, LB_SETCURSEL, Some(WPARAM(0)), None);
        SendMessageW(list, WM_SETREDRAW, Some(WPARAM(1)), None);
        let _ = InvalidateRect(Some(list), None, true);
        set_status(if hits.is_empty() { format!("Tidak ada aplikasi bernama \"{query}\".") } else { String::new() });
    }
}

fn close() { if let Some(h) = with(|p| p.hwnd) { let _ = unsafe { DestroyWindow(h) }; } }

fn choose() {
    let Some(list) = with(|p| p.list) else { return };
    let at = unsafe { SendMessageW(list, LB_GETCURSEL, None, None).0 };
    if at < 0 { return; }
    let i = unsafe { SendMessageW(list, LB_GETITEMDATA, Some(WPARAM(at as usize)), None).0 } as usize;
    if let Some(Some(e)) = with(|p| p.apps.get(i).cloned()) { crate::add_entry(e); }
    close();
}

fn browse() {
    let Some(hwnd) = with(|p| p.hwnd) else { return };
    let pick = || -> Result<Vec<String>> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(FOS_ALLOWMULTISELECT | FOS_NODEREFERENCELINKS | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
            d.SetFileTypes(&[
                COMDLG_FILTERSPEC { pszName: w!("Aplikasi"), pszSpec: w!("*.exe;*.lnk;*.bat;*.cmd") },
                COMDLG_FILTERSPEC { pszName: w!("Semua file"), pszSpec: w!("*.*") },
            ])?;
            d.Show(Some(hwnd))?;
            let items = d.GetResults()?;
            (0..items.GetCount()?).map(|i| {
                let p = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const _));
                Ok(s)
            }).collect()
        }
    };
    match pick() {
        Ok(files) => {
            for f in files { crate::add_file(Path::new(&f), usize::MAX); }
            close();
        }
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => {}
        Err(e) => crate::show_error(&format!("Jendela pilih file gagal dibuka: {e}")),
    }
}

/// Keyboard handling for the whole window. True when the message is used up.
pub fn pre_translate(m: &MSG) -> bool {
    let Some((hwnd, edit, list, button)) = with(|p| (p.hwnd, p.edit, p.list, p.browse)) else { return false };
    unsafe {
        if m.hwnd != hwnd && !IsChild(hwnd, m.hwnd).as_bool() { return false; }
        if m.message == WM_KEYDOWN {
            match VIRTUAL_KEY(m.wParam.0 as u16) {
                VK_ESCAPE => { close(); return true; }
                VK_RETURN => { if m.hwnd == button { browse() } else { choose() } return true; }
                k @ (VK_DOWN | VK_UP) if m.hwnd == edit => {
                    let count = SendMessageW(list, LB_GETCOUNT, None, None).0;
                    let at = SendMessageW(list, LB_GETCURSEL, None, None).0 + if k == VK_DOWN { 1 } else { -1 };
                    if count > 0 { SendMessageW(list, LB_SETCURSEL, Some(WPARAM(at.clamp(0, count - 1) as usize)), None); }
                    return true;
                }
                _ => {}
            }
        }
        IsDialogMessageW(hwnd, m).as_bool()
    }
}

unsafe fn draw_item(p: &Picker, d: &DRAWITEMSTRUCT) {
    let px = |v: f32| (v * p.scale).round() as i32;
    FillRect(d.hDC, &d.rcItem, if d.itemState.0 & ODS_SELECTED.0 != 0 { p.selected } else { p.field });
    let Some(app) = p.apps.get(d.itemData) else { return };
    if d.itemID == u32::MAX { return; }
    if let Some(icon) = p.icons.get(d.itemData).filter(|b| !b.is_invalid()) {
        let dc = CreateCompatibleDC(Some(d.hDC));
        let old = SelectObject(dc, (*icon).into());
        let n = px(32.0);
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        let _ = GdiAlphaBlend(d.hDC, d.rcItem.left + px(10.0), d.rcItem.top + px(6.0), n, n, dc, 0, 0, n, n, blend);
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
    }
    SetBkMode(d.hDC, TRANSPARENT);
    SetTextColor(d.hDC, TEXT);
    let mut r = RECT { left: d.rcItem.left + px(54.0), right: d.rcItem.right - px(8.0), ..d.rcItem };
    DrawTextW(d.hDC, &mut app.name.encode_utf16().collect::<Vec<_>>(), &mut r, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
}

unsafe fn paint(p: &Picker) {
    let px = |v: f32| (v * p.scale).round() as i32;
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(p.hwnd, &mut ps);
    let mut r = RECT::default();
    let _ = GetClientRect(p.hwnd, &mut r);
    FillRect(dc, &r, p.bg);
    let field = RECT { left: px(16.0), top: px(16.0), right: r.right - px(16.0), bottom: px(56.0) };
    FillRect(dc, &field, p.field);
    FillRect(dc, &RECT { top: field.bottom - px(2.0), ..field }, p.selected);
    SelectObject(dc, p.font.into());
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, TEXT);
    let line = |s: &str, top: i32, right: i32| {
        let mut b = RECT { left: px(18.0), top, right, bottom: top + px(30.0) };
        DrawTextW(dc, &mut s.encode_utf16().collect::<Vec<_>>(), &mut b, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
    };
    if !p.status.is_empty() { line(&p.status, px(66.0), r.right - px(18.0)); }
    line("Klik dua kali atau tekan Enter", r.bottom - px(46.0), r.right - px(124.0));
    let _ = EndPaint(p.hwnd, &ps);
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => if with(|p| paint(p)).is_some() { return LRESULT(0); },
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => { layout(); return LRESULT(0); }
        WM_DRAWITEM => { with(|p| draw_item(p, &*(l.0 as *const DRAWITEMSTRUCT))); return LRESULT(1); }
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let dc = HDC(w.0 as *mut _);
            SetTextColor(dc, TEXT);
            SetBkColor(dc, FIELD);
            if let Some(b) = with(|p| if m == WM_CTLCOLORBTN { p.bg } else { p.field }) { return LRESULT(b.0 as isize); }
        }
        WM_COMMAND => {
            match (w.0 & 0xFFFF, (w.0 >> 16) as u32) {
                (EDIT, EN_CHANGE) => filter(),
                (LIST, LBN_DBLCLK) => choose(),
                (BROWSE, BN_CLICKED) => browse(),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if let Some(p) = PICKER.with(|p| p.borrow_mut().take()) {
                p.stop.store(true, Ordering::Relaxed);
                for b in p.icons.iter().filter(|b| !b.is_invalid()) { let _ = DeleteObject((*b).into()); }
                for o in [p.font.into(), p.bg.into(), p.field.into(), p.selected.into()] as [HGDIOBJ; 4] { let _ = DeleteObject(o); }
            }
        }
        _ => {}
    }
    DefWindowProcW(h, m, w, l)
}
