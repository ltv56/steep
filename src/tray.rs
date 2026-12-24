use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFY_ICON_MESSAGE,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetSystemMetrics, HICON,
    IDI_APPLICATION, IMAGE_ICON, LR_SHARED, LoadIconW, LoadImageW, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SM_CYSMICON, SetForegroundWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP, WM_NULL,
};
use windows::core::{PCSTR, PCWSTR, s, w};

use crate::autostart;
use crate::download::is_downloading;

pub const WM_TRAY: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Review = 1,
    ToggleOffline = 2,
    Quit = 3,
    OpenConfig = 4,
    OpenDicts = 5,
    ToggleAutostart = 6,
    DownloadDicts = 7,
    Welcome = 8,
    Words = 9,
}

impl TrayAction {
    pub fn from_cmd(id: i32) -> Option<Self> {
        match id {
            1 => Some(Self::Review),
            2 => Some(Self::ToggleOffline),
            3 => Some(Self::Quit),
            4 => Some(Self::OpenConfig),
            5 => Some(Self::OpenDicts),
            6 => Some(Self::ToggleAutostart),
            7 => Some(Self::DownloadDicts),
            8 => Some(Self::Welcome),
            9 => Some(Self::Words),
            _ => None,
        }
    }
}

/// Encodes `text` into a 128-code-unit UTF-16 NUL-terminated buffer without splitting surrogate pairs.
pub fn encode_tip(text: &str) -> [u16; 128] {
    let mut out = [0u16; 128];
    let mut len = 0usize;
    for c in text.chars() {
        let needed = c.len_utf16();
        if len + needed >= out.len() {
            break;
        }
        len += c.encode_utf16(&mut out[len..]).len();
    }
    out
}

pub fn tooltip(offline: bool, due: usize) -> String {
    let mode = if offline { " (offline)" } else { "" };
    let cards = if due > 0 {
        format!(" · {due} thẻ đến hạn")
    } else {
        String::new()
    };
    format!("steep{mode}{cards} — CapsLock ×2 để tra")
}

fn review_label(due: usize) -> String {
    if due > 0 {
        format!("Ôn nhanh ({due} thẻ)")
    } else {
        "Ôn nhanh".into()
    }
}

/// The icon `res/steep.rc` embeds, at the size the tray draws. Test builds have none
/// and get the stock one.
fn icon() -> HICON {
    unsafe {
        let own = GetModuleHandleW(None).and_then(|module| {
            LoadImageW(
                Some(module.into()),
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_SHARED,
            )
        });
        match own {
            Ok(handle) => HICON(handle.0),
            Err(_) => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        }
    }
}

fn notify(hwnd: HWND, action: NOTIFY_ICON_MESSAGE, tooltip: &str) {
    let data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon(),
        szTip: encode_tip(tooltip),
        ..Default::default()
    };
    let _ = unsafe { Shell_NotifyIconW(action, &data) };
}

pub fn add(hwnd: HWND, tooltip: &str) {
    notify(hwnd, NIM_ADD, tooltip);
}

pub fn set_tip(hwnd: HWND, tooltip: &str) {
    notify(hwnd, NIM_MODIFY, tooltip);
}

pub fn remove(hwnd: HWND) {
    notify(hwnd, NIM_DELETE, "");
}

/// The dark mode ordinals below mean this only from Windows 10 1903 on.
const DARK_MENU_MIN_BUILD: u32 = 18362;

fn windows_build() -> u32 {
    type RtlGetVersion = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
    unsafe {
        let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll")) else {
            return 0;
        };
        let Some(address) = GetProcAddress(ntdll, s!("RtlGetVersion")) else {
            return 0;
        };
        let get: RtlGetVersion = std::mem::transmute(address);
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        get(&mut info);
        info.dwBuildNumber
    }
}

/// Makes popup menus follow the Windows light/dark setting. Windows has no
/// public API for this, so it uses uxtheme ordinals as tao and Notepad++ do.
/// Called before each menu so a theme switch applies without a restart.
fn follow_system_theme() {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type Refresh = unsafe extern "system" fn();
    const ALLOW_DARK: i32 = 1;

    if windows_build() < DARK_MENU_MIN_BUILD {
        return;
    }
    unsafe {
        let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        let ordinal = |n: usize| GetProcAddress(uxtheme, PCSTR(n as *const u8));
        // 135 SetPreferredAppMode, 104 RefreshImmersiveColorPolicyState, 136 FlushMenuThemes
        if let (Some(set_mode), Some(refresh), Some(flush)) =
            (ordinal(135), ordinal(104), ordinal(136))
        {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, SetPreferredAppMode>(
                set_mode,
            )(ALLOW_DARK);
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Refresh>(refresh)();
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Refresh>(flush)();
        }
    }
}

/// Displays the tray context menu at the cursor and returns the chosen action, if any.
pub fn show_menu(hwnd: HWND, offline_only: bool, due: usize) -> Option<TrayAction> {
    follow_system_theme();
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let review: Vec<u16> = review_label(due).encode_utf16().chain(Some(0)).collect();
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TrayAction::Review as usize,
            PCWSTR(review.as_ptr()),
        );
        let _ = AppendMenuW(menu, MF_STRING, TrayAction::Words as usize, w!("Sổ từ…"));
        let offline_flags = if offline_only {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            offline_flags,
            TrayAction::ToggleOffline as usize,
            w!("Chế độ offline"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TrayAction::Welcome as usize,
            w!("Thiết lập (API key, từ điển)…"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TrayAction::OpenConfig as usize,
            w!("Mở file cài đặt"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TrayAction::OpenDicts as usize,
            w!("Thư mục từ điển"),
        );
        let (download_flags, download_label) = if is_downloading() {
            (MF_STRING | MF_GRAYED, w!("Đang tải từ điển…"))
        } else {
            (MF_STRING, w!("Tải từ điển offline…"))
        };
        let _ = AppendMenuW(
            menu,
            download_flags,
            TrayAction::DownloadDicts as usize,
            download_label,
        );
        let autostart_flags = if autostart::registered(autostart::RUN_KEY).is_some() {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            autostart_flags,
            TrayAction::ToggleAutostart as usize,
            w!("Khởi động cùng Windows"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TrayAction::Quit as usize,
            w!("Thoát steep"),
        );

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        TrayAction::from_cmd(cmd.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_due_count_only_when_there_is_one() {
        assert_eq!(tooltip(false, 0), "steep — CapsLock ×2 để tra");
        assert_eq!(
            tooltip(true, 3),
            "steep (offline) · 3 thẻ đến hạn — CapsLock ×2 để tra"
        );
        assert_eq!(review_label(0), "Ôn nhanh");
        assert_eq!(review_label(12), "Ôn nhanh (12 thẻ)");
    }

    #[test]
    fn encodes_tooltip_safely_within_128_utf16_units() {
        let buf = encode_tip("steep — tra nhanh");
        assert_eq!(buf[127], 0);
        let end = buf.iter().position(|&c| c == 0).unwrap();
        assert_eq!(String::from_utf16_lossy(&buf[..end]), "steep — tra nhanh");

        let long = "a".repeat(200);
        let buf_long = encode_tip(&long);
        assert_eq!(buf_long[127], 0);
        assert_eq!(buf_long.iter().position(|&c| c == 0), Some(127));
    }
}
