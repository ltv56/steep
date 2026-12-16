use std::mem::size_of;
use std::path::Path;
use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HGLOBAL, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_C, VK_CONTROL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
};
use windows::core::PWSTR;

pub const MAX_SELECTION_CHARS: usize = 2000;
const CF_UNICODETEXT_ID: u32 = 13;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaptureSource {
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedSelection {
    pub text: String,
    pub source: CaptureSource,
}

pub fn clean_selection(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let truncated: String = collapsed.chars().take(MAX_SELECTION_CHARS).collect();
    Some(truncated)
}

pub fn is_sentence(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.split_whitespace().count() >= 4 {
        return true;
    }
    if trimmed.chars().count() > 40 {
        return true;
    }
    trimmed
        .chars()
        .any(|c| matches!(c, '.' | '?' | '!' | '。' | '？' | '！'))
}

pub fn foreground_source() -> CaptureSource {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return CaptureSource::default();
    }
    CaptureSource {
        app_name: window_process_name(hwnd),
        window_title: window_title(hwnd),
        source_url: None,
    }
}

/// Captures the currently selected text in the foreground window.
/// Tries Windows UI Automation (`TextPattern`) first to avoid touching the clipboard,
/// then falls back to `Ctrl+C` + clipboard restore for Chromium/Electron apps.
pub fn capture_selection() -> Result<Option<CapturedSelection>, String> {
    let source = foreground_source();

    if let Some(raw) = read_selection_uia()
        && let Some(text) = clean_selection(&raw)
    {
        return Ok(Some(CapturedSelection { text, source }));
    }

    let previous = read_clipboard_text();
    let seq_before = unsafe { GetClipboardSequenceNumber() };

    // Brief pause so the triggering key-up finishes before we inject Ctrl+C.
    thread::sleep(Duration::from_millis(40));
    send_ctrl_c()?;

    let deadline = Instant::now() + Duration::from_millis(180);
    let mut changed = false;
    while Instant::now() < deadline {
        if unsafe { GetClipboardSequenceNumber() } != seq_before {
            changed = true;
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }

    if !changed {
        return Ok(None);
    }

    let raw = read_clipboard_text();
    if let Some(prev) = previous {
        let _ = write_clipboard_text(&prev);
    }

    Ok(raw
        .as_deref()
        .and_then(clean_selection)
        .map(|text| CapturedSelection { text, source }))
}

fn read_selection_uia() -> Option<String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = hr.is_ok();

        let result = (|| {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let focused = automation.GetFocusedElement().ok()?;
            let pattern: IUIAutomationTextPattern =
                focused.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let ranges = pattern.GetSelection().ok()?;
            let len = ranges.Length().ok()?;
            if len <= 0 {
                return None;
            }
            let first = ranges.GetElement(0).ok()?;
            let text = first.GetText(MAX_SELECTION_CHARS as i32).ok()?;
            Some(String::from_utf16_lossy(&text))
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

fn window_title(hwnd: HWND) -> Option<String> {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return None;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..copied as usize]);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn window_process_name(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = vec![0u16; 512];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    let _ = unsafe { CloseHandle(handle) };
    if ok.is_err() || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    Path::new(&full)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_string())
}

fn open_clipboard_with_retry() -> bool {
    for _ in 0..5 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    false
}

fn read_clipboard_text() -> Option<String> {
    if !open_clipboard_with_retry() {
        return None;
    }
    let result = (|| {
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT_ID) }.ok()?;
        let ptr = unsafe { GlobalLock(HGLOBAL(handle.0)) } as *const u16;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        // Cap scan to avoid reading unbounded memory if a malformed buffer lacks NUL.
        const MAX_U16: usize = 65_536;
        while len < MAX_U16 && unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        let text = String::from_utf16_lossy(slice);
        let _ = unsafe { GlobalUnlock(HGLOBAL(handle.0)) };
        Some(text)
    })();
    let _ = unsafe { CloseClipboard() };
    result
}

fn write_clipboard_text(text: &str) -> Result<(), String> {
    if !open_clipboard_with_retry() {
        return Err("failed to open clipboard".into());
    }
    let res = (|| {
        unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard failed: {e}"))?;
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let bytes = wide.len() * size_of::<u16>();

        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let dst = unsafe { GlobalLock(hmem) } as *mut u16;
        if dst.is_null() {
            return Err("GlobalLock failed".into());
        }
        unsafe {
            copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(
                CF_UNICODETEXT_ID,
                Some(windows::Win32::Foundation::HANDLE(hmem.0)),
            )
            .map_err(|e| format!("SetClipboardData failed: {e}"))?;
        }
        Ok(())
    })();
    let _ = unsafe { CloseClipboard() };
    res
}

fn send_ctrl_c() -> Result<(), String> {
    let inputs = [
        key_input(VK_CONTROL.0, false),
        key_input(VK_C.0, false),
        key_input(VK_C.0, true),
        key_input(VK_CONTROL.0, true),
    ];
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(format!("SendInput sent {sent}/{} events", inputs.len()));
    }
    Ok(())
}

fn key_input(vk: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_whitespace_and_rejects_empty() {
        assert_eq!(clean_selection("   \r\n\t  "), None);
        assert_eq!(
            clean_selection("  hello\r\n   world \t "),
            Some("hello world".into())
        );
    }

    #[test]
    fn truncates_overlong_selection_on_char_boundary() {
        let long = "a".repeat(MAX_SELECTION_CHARS + 50);
        let cleaned = clean_selection(&long).unwrap();
        assert_eq!(cleaned.chars().count(), MAX_SELECTION_CHARS);
    }

    #[test]
    fn detects_word_vs_sentence() {
        assert!(!is_sentence("ubiquitous"));
        assert!(!is_sentence("take off"));
        assert!(is_sentence("Smartphones are ubiquitous today."));
        assert!(is_sentence("She decided to call it a day"));
    }
}
