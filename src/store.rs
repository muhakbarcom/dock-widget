//! Settings and shortcut copies, all kept in "data" next to the exe so the folder can be moved.
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
pub enum HideMode { Always, Smart, Auto }

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub name: String,
    /// A file or folder path, "links\<file>" inside the data folder, or "shell:AppsFolder\<app id>".
    pub path: String,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: HideMode,
    pub icon_size: f32,
    /// Network, volume, battery and clock at the right end.
    pub show_status: bool,
    pub hide_taskbar: bool,
    /// Whether the taskbar was on auto-hide before the dock hid it completely.
    pub taskbar_was_auto: bool,
    pub items: Vec<Entry>,
}

impl Default for Config {
    fn default() -> Self { Self { mode: HideMode::Smart, icon_size: 48.0, show_status: true, hide_taskbar: false, taskbar_was_auto: false, items: vec![] } }
}

fn dir() -> PathBuf {
    env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data"))).unwrap_or_else(|| "data".into())
}

impl Entry {
    pub fn full_path(&self) -> String {
        if self.path.starts_with("links\\") { dir().join(&self.path).to_string_lossy().into_owned() } else { self.path.clone() }
    }

    /// Shortcuts are copied, so the dock survives the original being deleted.
    pub fn from_file(path: &Path) -> std::io::Result<Entry> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let name = if path.is_dir() { path.file_name() } else { path.file_stem() };
        let name = name.map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned());
        if ext != "lnk" && ext != "url" {
            return Ok(Entry { name, path: path.to_string_lossy().into_owned() });
        }
        let mut stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let mut link = format!("links\\{stamp:x}.{ext}");
        while dir().join(&link).exists() { stamp += 1; link = format!("links\\{stamp:x}.{ext}"); }
        fs::copy(path, dir().join(&link))?;
        Ok(Entry { name, path: link })
    }

    /// A leftover copy is harmless, so failures are ignored.
    pub fn delete_link(&self) {
        if self.path.starts_with("links\\") { let _ = fs::remove_file(dir().join(&self.path)); }
    }
}

impl Config {
    pub fn load() -> Config {
        let _ = fs::create_dir_all(dir().join("links"));
        let file = dir().join("dock.json");
        if let Ok(text) = fs::read_to_string(&file) {
            match serde_json::from_str::<Config>(&text) {
                Ok(mut c) => { c.icon_size = c.icon_size.clamp(32.0, 72.0); return c; }
                Err(_) => { let _ = fs::copy(&file, dir().join("dock.json.rusak")); }
            }
        }
        let mut config = Config::default();
        let pinned = env::var("APPDATA").unwrap_or_default() + r"\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";
        for f in fs::read_dir(pinned).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                if let Ok(e) = Entry::from_file(&f.path()) { config.items.push(e); }
            }
        }
        if let Err(e) = config.save() { log(&format!("save: {e}")); }
        config
    }

    pub fn save(&self) -> std::io::Result<()> {
        let tmp = dir().join("dock.json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(tmp, dir().join("dock.json"))
    }
}

pub fn log(text: &str) {
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir().join("error.log")) {
        let _ = writeln!(f, "{text}");
    }
}
