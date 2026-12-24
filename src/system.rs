//! Windows settings the panel can change. Nothing here needs admin rights.
//! Call these outside `with`: several of them make Windows send messages back to us.
use crate::shell::wide;
use std::{
    os::windows::process::CommandExt,
    process::{Child, Command},
    sync::{atomic::{AtomicBool, AtomicI32, Ordering::Relaxed}, mpsc::{channel, Sender}, OnceLock},
    time::Duration,
};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        System::{Com::*, Power::SetSuspendState, Registry::*, Shutdown::LockWorkStation, Threading::*},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Taskbar { Shown, Auto, Hidden }

// ---- taskbar ----

/// The taskbar on every screen.
fn taskbars() -> Vec<HWND> {
    let mut found = vec![];
    unsafe {
        found.extend(FindWindowW(w!("Shell_TrayWnd"), None));
        let mut last = None;
        while let Ok(h) = FindWindowExW(None, last, w!("Shell_SecondaryTrayWnd"), None) {
            found.push(h);
            last = Some(h);
        }
    }
    found
}

fn appbar() -> APPBARDATA { APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, ..Default::default() } }

/// Asks Explorer, which can take seconds to answer while it is busy, for example changing the theme.
/// Returns NOT_AUTO, or how high the sliding taskbar is when it sits at the bottom (0 at another edge).
fn read_taskbar() -> i32 {
    let mut d = appbar();
    unsafe {
        if SHAppBarMessage(ABM_GETSTATE, &mut d) as u32 & ABS_AUTOHIDE == 0 { return NOT_AUTO; }
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut d) == 0 || d.uEdge != ABE_BOTTOM { return 0; }
    }
    d.rc.bottom - d.rc.top
}

fn write_taskbar_auto(on: bool) {
    let mut d = appbar();
    d.lParam = LPARAM(if on { ABS_AUTOHIDE } else { ABS_ALWAYSONTOP } as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut d) };
}

const NOT_AUTO: i32 = -1;
/// The last answer from Explorer, so the window thread never waits for it.
static TASKBAR: AtomicI32 = AtomicI32::new(NOT_AUTO);
static READING: AtomicBool = AtomicBool::new(false);

enum Ask { Read, Auto(bool), Reply(Sender<()>) }

/// Queues work for the one thread that talks to Explorer. The dock gets WM_TASKBAR when the answer changes.
fn explorer(ask: Ask) {
    static QUEUE: OnceLock<Sender<Ask>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (send, asks) = channel();
        std::thread::spawn(move || for ask in asks {
            match ask {
                Ask::Read => READING.store(false, Relaxed),
                Ask::Auto(on) => write_taskbar_auto(on),
                Ask::Reply(to) => { let _ = to.send(()); continue; }
            }
            let now = read_taskbar();
            if TASKBAR.swap(now, Relaxed) != now {
                if let Ok(dock) = unsafe { FindWindowW(crate::CLASS, None) } { let _ = unsafe { PostMessageW(Some(dock), crate::WM_TASKBAR, WPARAM(0), LPARAM(0)) }; }
            }
        });
        send
    });
    let _ = queue.send(ask);
}

/// Brings the cached state up to date in the background.
pub fn refresh_taskbar() { if !READING.swap(true, Relaxed) { explorer(Ask::Read); } }

/// The first read has to be right, so this one waits.
pub fn init_taskbar() { TASKBAR.store(read_taskbar(), Relaxed); }

pub fn taskbar_auto() -> bool { TASKBAR.load(Relaxed) != NOT_AUTO }

/// Height of a taskbar that slides in from the bottom, which the dock has to stay clear of.
pub fn sliding_taskbar_height() -> i32 { TASKBAR.load(Relaxed).max(0) }

pub fn set_taskbar_auto(on: bool) { explorer(Ask::Auto(on)); }

/// Hides the taskbar completely, which Windows has no setting for. Auto-hide has to be on first: it lets maximized
/// windows use the space, and hiding the taskbar before Explorer has switched makes the Start menu pop open.
/// Explorer brings the taskbar back now and then, so this runs regularly.
pub fn keep_taskbar_hidden() {
    if !taskbar_auto() { return; }
    for h in taskbars() {
        unsafe { if IsWindowVisible(h).as_bool() { let _ = ShowWindowAsync(h, SW_HIDE); } }
    }
}
pub fn show_taskbar(auto: bool) {
    for h in taskbars() { let _ = unsafe { ShowWindowAsync(h, SW_SHOWNA) }; }
    set_taskbar_auto(auto);
}

/// Waits until Explorer has done everything asked so far.
pub fn finish_taskbar(limit: Duration) {
    let (send, done) = channel();
    explorer(Ask::Reply(send));
    let _ = done.recv_timeout(limit);
}

/// Starts a second, windowless copy of this program that restores the taskbar when the dock is gone, however that happened.
pub fn start_guard(auto: bool) -> Option<Child> {
    let exe = std::env::current_exe().ok()?;
    let args = ["--guard".to_string(), std::process::id().to_string(), auto.to_string()];
    Command::new(exe).args(args).spawn().map_err(|e| crate::store::log(&format!("guard: {e}"))).ok()
}

pub fn run_guard(pid: u32, auto: bool) {
    unsafe {
        if let Ok(dock) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) { WaitForSingleObject(dock, INFINITE); }
    }
    show_taskbar(auto);
    finish_taskbar(Duration::from_secs(30));
}

// ---- start menu, theme, desktop ----

pub fn open_start() {
    let key = |flags| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_LWIN, dwFlags: flags, ..Default::default() } } };
    unsafe { SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32) };
}

const THEME: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");

pub fn dark_mode() -> bool {
    let (mut light, mut size) = (1u32, 4u32);
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, THEME, w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&raw mut light).cast()), Some(&mut size)); }
    light == 0
}

pub fn set_dark_mode(on: bool) {
    let light = !on as u32;
    unsafe {
        for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, THEME, name, REG_DWORD.0, Some((&raw const light).cast()), 4);
        }
    }
    // Waits for every open window in turn, which can take seconds.
    std::thread::spawn(|| unsafe {
        let topic = wide("ImmersiveColorSet");
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(topic.as_ptr() as isize), SMTO_ABORTIFHUNG, 100, None);
    });
}

/// The desktop's icon view. It moves to another parent once Windows has shown a wallpaper slideshow or Task View.
fn desktop_view() -> Option<HWND> {
    unsafe {
        let view = |parent| FindWindowExW(Some(parent), None, w!("SHELLDLL_DefView"), None).ok();
        if let Some(v) = FindWindowW(w!("Progman"), None).ok().and_then(view) { return Some(v); }
        let mut last = None;
        while let Ok(h) = FindWindowExW(None, last, w!("WorkerW"), None) {
            if let Some(v) = view(h) { return Some(v); }
            last = Some(h);
        }
        None
    }
}

pub fn desktop_icons() -> bool {
    unsafe {
        desktop_view().and_then(|v| FindWindowExW(Some(v), None, w!("SysListView32"), None).ok()).is_some_and(|l| IsWindowVisible(l).as_bool())
    }
}

/// The same command as "Show desktop icons" in the desktop's right-click menu.
pub fn toggle_desktop_icons() {
    const TOGGLE: usize = 0x7402;
    if let Some(v) = desktop_view() { let _ = unsafe { PostMessageW(Some(v), WM_COMMAND, WPARAM(TOGGLE), LPARAM(0)) }; }
}

// ---- sound ----

/// The current output device. None when there is no speaker.
pub fn speaker() -> Option<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok()
    }
}

// ---- power ----

pub fn lock() { let _ = unsafe { LockWorkStation() }; }

/// Returns only after waking up, so it gets its own thread.
pub fn sleep() { std::thread::spawn(|| unsafe { SetSuspendState(false, false, false) }); }

/// Not forced: an app with unsaved work can still stop it.
pub fn shut_down(restart: bool) -> std::io::Result<()> {
    Command::new("shutdown.exe").args([if restart { "/r" } else { "/s" }, "/t", "0"]).creation_flags(CREATE_NO_WINDOW.0).spawn().map(|_| ())
}
