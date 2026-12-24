//! Clock, battery, network and volume for the right end of the dock.
use crate::{shell::text, system};
use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc::{channel, Sender}, Mutex, OnceLock};
use windows::{
    Win32::{
        Foundation::*,
        Globalization::*,
        NetworkManagement::WiFi::*,
        Networking::NetworkListManager::*,
        System::{Com::*, Power::*},
        UI::WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cell { Network, Volume, Battery, Clock }

impl Cell {
    /// Width compared to an app icon.
    pub fn width(self) -> f32 {
        match self { Cell::Network | Cell::Volume => 0.5, Cell::Battery => 1.15, Cell::Clock => 1.4 }
    }
}

#[derive(Clone, PartialEq, Default)]
pub enum Network { #[default] Offline, Wired, Wifi { name: String, signal: u32 } }

/// Read on a background thread, because these answers can be slow.
#[derive(Clone, PartialEq, Default)]
struct Slow { network: Network, volume: Option<(f32, bool)> }

static SLOW: Mutex<Slow> = Mutex::new(Slow { network: Network::Offline, volume: None });

#[derive(Clone, PartialEq, Default)]
pub struct Status { slow: Slow, battery: Option<(u8, bool)>, time: String, date: String, long_date: String }

/// Asks for fresh network and volume values. The dock gets WM_STATUS when they changed.
pub fn refresh() {
    static QUEUE: OnceLock<Sender<()>> = OnceLock::new();
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Relaxed) { return; }
    let queue = QUEUE.get_or_init(|| {
        let (send, asks) = channel();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut wlan = HANDLE::default();
            unsafe { WlanOpenHandle(2, None, &mut 0, &mut wlan) };
            let networks: Option<INetworkListManager> = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }.ok();
            for () in asks {
                let network = wifi(wlan).unwrap_or_else(|| {
                    let online = networks.as_ref().is_some_and(|n| unsafe { n.IsConnectedToInternet() }.is_ok_and(|b| b.as_bool()));
                    if online { Network::Wired } else { Network::Offline }
                });
                let volume = system::speaker().and_then(|s| unsafe { Some((s.GetMasterVolumeLevelScalar().ok()?, s.GetMute().ok()?.as_bool())) });
                let now = Slow { network, volume };
                BUSY.store(false, Relaxed);
                let changed = { let mut old = SLOW.lock().unwrap(); let c = *old != now; *old = now; c };
                if changed {
                    if let Ok(dock) = unsafe { FindWindowW(crate::CLASS, None) } { let _ = unsafe { PostMessageW(Some(dock), crate::WM_STATUS, WPARAM(0), LPARAM(0)) }; }
                }
            }
        });
        send
    });
    let _ = queue.send(());
}

/// The connected Wi-Fi network, if any. Windows can refuse to tell the name; the connection still shows then.
fn wifi(wlan: HANDLE) -> Option<Network> {
    if wlan.is_invalid() { return None; }
    unsafe {
        let mut list = std::ptr::null_mut();
        if WlanEnumInterfaces(wlan, None, &mut list) != 0 || list.is_null() { return None; }
        let cards = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), (*list).dwNumberOfItems as usize);
        let card = cards.iter().find(|c| c.isState == wlan_interface_state_connected).map(|c| c.InterfaceGuid);
        WlanFreeMemory(list.cast());
        let card = card?;
        let (mut size, mut data) = (0, std::ptr::null_mut());
        if WlanQueryInterface(wlan, &card, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) != 0 || data.is_null() {
            return Some(Network::Wifi { name: "Wi-Fi".into(), signal: 100 });
        }
        let a = &(*(data as *const WLAN_CONNECTION_ATTRIBUTES)).wlanAssociationAttributes;
        let name = String::from_utf8_lossy(&a.dot11Ssid.ucSSID[..(a.dot11Ssid.uSSIDLength as usize).min(32)]).into_owned();
        let signal = a.wlanSignalQuality;
        WlanFreeMemory(data);
        Some(Network::Wifi { name: if name.is_empty() { "Wi-Fi".into() } else { name }, signal })
    }
}

impl Status {
    /// Quick: uses the last background values.
    pub fn read() -> Status {
        let (mut time, mut date, mut long) = ([0u16; 64], [0u16; 64], [0u16; 128]);
        let mut power = SYSTEM_POWER_STATUS::default();
        unsafe {
            GetTimeFormatEx(None, TIME_NOSECONDS, None, None, Some(&mut time));
            GetDateFormatEx(None, DATE_SHORTDATE, None, None, Some(&mut date), None);
            GetDateFormatEx(None, DATE_LONGDATE, None, None, Some(&mut long), None);
            let _ = GetSystemPowerStatus(&mut power);
        }
        let battery = (power.BatteryFlag & 128 == 0 && power.BatteryLifePercent <= 100).then_some((power.BatteryLifePercent, power.ACLineStatus == 1));
        Status { slow: SLOW.lock().unwrap().clone(), battery, time: text(&time), date: text(&date), long_date: text(&long) }
    }

    pub fn cells(&self) -> Vec<Cell> {
        let mut v = vec![Cell::Network, Cell::Volume];
        if self.battery.is_some() { v.push(Cell::Battery); }
        v.push(Cell::Clock);
        v
    }

    /// Symbol from Segoe MDL2 Assets.
    pub fn glyph(&self, cell: Cell) -> char {
        let code = match cell {
            Cell::Network => match &self.slow.network {
                Network::Offline => 0xF384,
                Network::Wired => 0xE839,
                Network::Wifi { signal, .. } => match signal { 0..=25 => 0xE872, 26..=50 => 0xE873, 51..=75 => 0xE874, _ => 0xE701 },
            },
            Cell::Volume => match self.slow.volume {
                None | Some((_, true)) => 0xE74F,
                Some((v, _)) => if v < 0.01 { 0xE992 } else if v < 0.34 { 0xE993 } else if v < 0.67 { 0xE994 } else { 0xE995 },
            },
            Cell::Battery => {
                let (percent, charging) = self.battery.unwrap_or_default();
                match (percent as u32 / 10, charging) {
                    (10, false) => 0xE83F, (10, true) => 0xEA93, (9, true) => 0xE83E,
                    (step, false) => 0xE850 + step, (step, true) => 0xE85A + step,
                }
            }
            Cell::Clock => 0x20,
        };
        char::from_u32(code).unwrap_or(' ')
    }

    pub fn on_wifi(&self) -> bool { matches!(self.slow.network, Network::Wifi { .. }) }
    pub fn percent(&self) -> String { self.battery.map_or(String::new(), |(p, _)| format!("{p}%")) }
    pub fn time(&self) -> &str { &self.time }
    pub fn date(&self) -> &str { &self.date }

    pub fn label(&self, cell: Cell) -> String {
        match cell {
            Cell::Network => match &self.slow.network {
                Network::Offline => "Tidak terhubung".into(),
                Network::Wired => "Terhubung lewat kabel".into(),
                Network::Wifi { name, signal } => format!("{name}, sinyal {signal}%"),
            },
            Cell::Volume => match self.slow.volume {
                None => "Perangkat suara tidak ditemukan".into(),
                Some((_, true)) => "Suara mati".into(),
                Some((v, _)) => format!("Volume {}%", (v * 100.0).round()),
            },
            Cell::Battery => format!("Baterai {}{}", self.percent(), if self.battery.is_some_and(|b| b.1) { ", tersambung ke listrik" } else { "" }),
            Cell::Clock => self.long_date.clone(),
        }
    }
}
