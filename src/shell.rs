//! Icons, shortcuts, installed apps and running windows. Slow shell calls run on one worker thread.
use crate::store::{log, Entry};
use std::{
    ffi::c_void,
    os::windows::process::CommandExt,
    path::Path,
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc},
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        Storage::{EnhancedStorage::*, Packaging::Appx::GetApplicationUserModelId},
        System::{Com::*, Threading::*},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

pub const APPS: &str = r"shell:AppsFolder\";
pub const WM_EVENT: u32 = WM_APP + 1;

/// Null-terminated UTF-16. Keep the Vec alive while the pointer is used.
pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }
pub fn text(buf: &[u16]) -> String { String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]) }

/// Square, premultiplied BGRA.
pub struct Icon { pub size: u32, pub px: Vec<u8> }

pub enum Job {
    Load { id: u32, entry: Entry },
    Launch(Entry),
    ListApps { icon: i32, stop: Arc<AtomicBool> },
}

pub enum Event {
    Loaded { id: u32, icon: Option<Icon>, exe: String, has_args: bool },
    LaunchFailed(String),
    Apps(Vec<Entry>),
    AppIcon(usize, Icon),
}

pub fn start_worker(target: HWND) -> (mpsc::Sender<Job>, mpsc::Receiver<Event>) {
    let (jobs, inbox) = mpsc::channel::<Job>();
    let (outbox, events) = mpsc::channel();
    let target = target.0 as isize;
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let send = |e| {
            if outbox.send(e).is_ok() {
                let _ = unsafe { PostMessageW(Some(HWND(target as *mut c_void)), WM_EVENT, WPARAM(0), LPARAM(0)) };
            }
        };
        for job in inbox {
            match job {
                Job::Load { id, entry } => {
                    let (exe, has_args) = resolve(&entry).unwrap_or_default();
                    send(Event::Loaded { id, icon: load_icon(&entry.full_path(), 96), exe, has_args });
                }
                Job::Launch(entry) => {
                    if let Err(e) = launch(&entry) { send(Event::LaunchFailed(format!("{} gagal dibuka: {e}", entry.name))); }
                }
                Job::ListApps { icon, stop } => {
                    let apps = installed_apps().unwrap_or_else(|e| { log(&format!("apps: {e}")); vec![] });
                    let paths: Vec<_> = apps.iter().map(|a| a.path.clone()).collect();
                    send(Event::Apps(apps));
                    for (i, p) in paths.iter().enumerate() {
                        if stop.load(Ordering::Relaxed) { break; }
                        if let Some(px) = load_icon(p, icon) { send(Event::AppIcon(i, px)); }
                    }
                }
            }
        }
    });
    (jobs, events)
}

/// Windows draws small icons inside a big box when a large size is asked for. Use the 48 px one then.
fn load_icon(path: &str, size: i32) -> Option<Icon> {
    let icon = load_icon_at(path, size)?;
    if size > 48 && is_boxed(&icon) { load_icon_at(path, 48) } else { Some(icon) }
}

/// True for an outline along the edge with nothing just inside it.
fn is_boxed(icon: &Icon) -> bool {
    let (w, inset) = (icon.size as usize, icon.size as usize / 10);
    let drawn = |x: usize, y: usize| icon.px[(y * w + x) * 4 + 3] > 0;
    let far = w - 1 - inset;
    (inset..w - inset).all(|i| {
        !(drawn(i, inset) || drawn(i, far) || drawn(inset, i) || drawn(far, i))
            && (0..inset).any(|k| drawn(i, k)) && (0..inset).any(|k| drawn(k, i))
    })
}

fn load_icon_at(path: &str, size: i32) -> Option<Icon> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY).ok()?;
        let mut px = vec![0u8; (size * size * 4) as usize];
        let mut info = bitmap_info(size, size);
        let dc = GetDC(None);
        let rows = GetDIBits(dc, bmp, 0, size as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if rows == 0 { return None; }
        if px.chunks(4).all(|p| p[3] == 0) { px.chunks_mut(4).for_each(|p| p[3] = 255); }
        // Some icons come with plain alpha. A color above its alpha is impossible in premultiplied data.
        if px.chunks(4).any(|p| p[..3].iter().any(|&c| c > p[3])) {
            for p in px.chunks_mut(4) {
                let a = p[3] as u16;
                p[..3].iter_mut().for_each(|c| *c = (*c as u16 * a / 255) as u8);
            }
        }
        Some(Icon { size: size as u32, px })
    }
}

/// 32-bit, top row first.
pub fn bitmap_info(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32,
            biCompression: BI_RGB.0, ..Default::default()
        },
        ..Default::default()
    }
}

unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    s
}

fn installed_apps() -> Result<Vec<Entry>> {
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(w!("shell:AppsFolder"), None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut apps = vec![];
        loop {
            let mut item = [None];
            let mut got = 0;
            if items.Next(&mut item, Some(&mut got)).is_err() || got == 0 { break; }
            let Some(item) = item[0].take() else { break };
            if let (Ok(name), Ok(id)) = (item.GetDisplayName(SIGDN_NORMALDISPLAY), item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)) {
                apps.push(Entry { name: take(name), path: format!("{APPS}{}", take(id)) });
            }
        }
        apps.sort_by_cached_key(|a| a.name.to_lowercase());
        Ok(apps)
    }
}

/// The exe behind an entry. The flag marks things like web apps, whose exe also belongs to another app.
fn resolve(e: &Entry) -> Result<(String, bool)> {
    let path = e.full_path();
    let lower = path.to_lowercase();
    unsafe {
        if path.starts_with(APPS) {
            let item: IShellItem2 = SHCreateItemFromParsingName(PCWSTR(wide(&path).as_ptr()), None)?;
            let get = |key| item.GetString(key).map(|p| take(p)).unwrap_or_default();
            return Ok((get(&PKEY_Link_TargetParsingPath), !get(&PKEY_Link_Arguments).trim().is_empty()));
        }
        if lower.ends_with(".lnk") {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.cast::<IPersistFile>()?.Load(PCWSTR(wide(&path).as_ptr()), STGM_READ)?;
            let (mut target, mut args) = ([0u16; 1024], [0u16; 1024]);
            let _ = link.GetPath(&mut target, std::ptr::null_mut(), 0);
            let _ = link.GetArguments(&mut args);
            let mut target = text(&target);
            if target.is_empty() && e.name == "File Explorer" {
                target = std::env::var("WINDIR").unwrap_or_default() + r"\explorer.exe";
            }
            return Ok((target, !text(&args).trim().is_empty()));
        }
    }
    Ok((if lower.ends_with(".exe") { path } else { String::new() }, false))
}

fn launch(e: &Entry) -> Result<()> {
    let path = e.full_path();
    if path.starts_with(APPS) {
        std::process::Command::new("explorer.exe").raw_arg(format!("\"{path}\"")).spawn()?;
        return Ok(());
    }
    let file = wide(&path);
    let folder = Path::new(&path).parent().filter(|_| !path.to_lowercase().ends_with(".lnk") && Path::new(&path).is_file());
    let folder = folder.map(|d| wide(&d.to_string_lossy()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: folder.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()), // user said no to the admin prompt
        r => r,
    }
}

pub struct AppWindow { pub hwnd: HWND, pub exe: String, pub app_id: String }

pub fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    unsafe { GetClassNameW(h, &mut buf) };
    text(&buf)
}

/// Real app windows, topmost first.
pub fn app_windows() -> Vec<AppWindow> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        let out = &mut *(out.0 as *mut Vec<AppWindow>);
        if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 { return TRUE; }
        if GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 { return TRUE; }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if cloaked != 0 || class_of(h) == "Progman" { return TRUE; }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return TRUE };
        let (mut exe, mut n) = ([0u16; 1024], 1024);
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(exe.as_mut_ptr()), &mut n).is_ok();
        let (mut id, mut n) = ([0u16; 256], 256);
        let packaged = GetApplicationUserModelId(process, &mut n, Some(PWSTR(id.as_mut_ptr()))) == ERROR_SUCCESS;
        let _ = CloseHandle(process);
        if ok { out.push(AppWindow { hwnd: h, exe: text(&exe), app_id: if packaged { text(&id) } else { String::new() } }); }
        TRUE
    }
    let mut out = vec![];
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut out as isize)) };
    out
}
