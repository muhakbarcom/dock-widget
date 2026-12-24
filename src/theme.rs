//! Dark menus, scroll bars and buttons. These uxtheme exports have no names or docs, so every one is optional.
use windows::{
    core::*,
    Win32::{Foundation::*, System::LibraryLoader::*, UI::Controls::SetWindowTheme},
};

fn export(ordinal: usize) -> FARPROC {
    unsafe { GetProcAddress(LoadLibraryW(w!("uxtheme.dll")).ok()?, PCSTR(ordinal as *const u8)) }
}

pub fn dark_app() {
    const FORCE_DARK: i32 = 2;
    if let Some(f) = export(135) {
        unsafe { std::mem::transmute::<_, unsafe extern "system" fn(i32) -> i32>(f)(FORCE_DARK) };
    }
}

pub fn darken(h: HWND) {
    if let Some(f) = export(133) {
        unsafe { std::mem::transmute::<_, unsafe extern "system" fn(HWND, bool) -> bool>(f)(h, true) };
    }
    let _ = unsafe { SetWindowTheme(h, w!("DarkMode_Explorer"), None) };
}
