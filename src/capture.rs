use std::mem::size_of;
use std::path::Path;
use std::ptr::copy_nonoverlapping;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HGLOBAL, HWND, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    SAFEARRAY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayGetVartype,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VT_R8;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationTextRange,
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Paragraph,
    UIA_TextPatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_C, VK_CONTROL, VK_INSERT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId,
};
use windows::core::PWSTR;

pub const MAX_SELECTION_CHARS: usize = 2000;
pub const MAX_CONTEXT_CHARS: usize = 300;
const CF_UNICODETEXT_ID: u32 = 13;
// A dual 4K screenshot is about 130 MB as DIB plus DIBV5.
const MAX_CLIPBOARD_BYTES: usize = 256 << 20;

/// Clipboard contents as (format, bytes).
type ClipboardSnapshot = Vec<(u32, Vec<u8>)>;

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
    pub bounds: Option<RECT>,
    /// The sentence around the selection, when the app exposes its text.
    pub context: Option<String>,
}

pub fn clean_selection(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let truncated: String = collapsed.chars().take(MAX_SELECTION_CHARS).collect();
    Some(truncated)
}

/// The sentence holding `selection`, given the paragraph text on both sides of it.
/// None when there is nothing around the selection or it spans several sentences.
pub fn sentence_around(before: &str, selection: &str, after: &str) -> Option<String> {
    let chars: Vec<char> = [before, selection, after].concat().chars().collect();
    let selected_from = before.chars().count();
    let selected_to = selected_from + selection.chars().count();
    let selected_len = selected_to - selected_from;

    let ends = sentence_ends(&chars);
    let last_word = selection.trim_end_matches(|c: char| !c.is_alphanumeric());
    let word_end = selected_from + last_word.chars().count();
    if ends.iter().any(|&e| e > selected_from && e < word_end) || selected_len >= MAX_CONTEXT_CHARS
    {
        return None;
    }
    let mut from = *ends.iter().rfind(|&&e| e <= selected_from).unwrap_or(&0);
    let mut to = *ends
        .iter()
        .find(|&&e| e >= selected_to)
        .unwrap_or(&chars.len());

    if to - from > MAX_CONTEXT_CHARS {
        let lead = (MAX_CONTEXT_CHARS - selected_len) / 2;
        let cut_from = selected_from.saturating_sub(lead).max(from);
        let cut_to = (cut_from + MAX_CONTEXT_CHARS).min(to);
        // Do not keep half a word at either cut. Chinese has no spaces to cut at.
        if cut_from > from {
            from = (cut_from..selected_from)
                .find(|&i| chars[i].is_whitespace())
                .unwrap_or(cut_from);
        }
        if cut_to < to {
            to = (selected_to..cut_to)
                .rfind(|&i| chars[i].is_whitespace())
                .unwrap_or(cut_to);
        }
    }

    let sentence = clean_selection(&chars[from..to].iter().collect::<String>())?;
    let bare = |s: &str| s.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
    (bare(&sentence) != bare(&clean_selection(selection)?)).then_some(sentence)
}

/// Char indexes right after each sentence end.
fn sentence_ends(chars: &[char]) -> Vec<usize> {
    let mut ends = Vec::new();
    for (i, &c) in chars.iter().enumerate() {
        if !matches!(c, '\n' | '\r' | '.' | '!' | '?' | '。' | '！' | '？' | '…') {
            continue;
        }
        let mut end = i + 1;
        if !matches!(c, '\n' | '\r') {
            while chars.get(end).is_some_and(|c| "\"'”’」』)]".contains(*c)) {
                end += 1;
            }
        }
        if matches!(c, '.' | '!' | '?') {
            if chars.get(end).is_some_and(|c| !c.is_whitespace()) {
                continue;
            }
            let next = chars[end..].iter().find(|c| !c.is_whitespace());
            if c == '.' && (next.is_some_and(|c| c.is_lowercase()) || is_abbreviation(&chars[..i]))
            {
                continue;
            }
        }
        ends.push(end);
    }
    ends
}

/// Whether the dot after `before` belongs to a title, an initial or "e.g.".
fn is_abbreviation(before: &[char]) -> bool {
    let start = before
        .iter()
        .rposition(|c| !c.is_alphabetic() && *c != '.')
        .map_or(0, |i| i + 1);
    let word: String = before[start..].iter().collect();
    let initial = word.len() == 1 && word.chars().all(|c| c.is_ascii_uppercase() && c != 'I');
    initial || ["Mr", "Mrs", "Ms", "Dr", "Prof", "St", "vs", "e.g", "i.e"].contains(&word.as_str())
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

/// Why `text` should not be looked up at all, checked before anything is sent.
pub fn not_lookup(text: &str, target_lang: &str) -> Option<&'static str> {
    let text = text.trim();
    let token = (!text.contains(char::is_whitespace)).then_some(text);
    if token.is_some_and(|t| t.contains("://") || t.starts_with("www.")) {
        return Some("Đây là đường link, không có gì để tra.");
    }
    if token.is_some_and(is_email) {
        return Some("Đây là địa chỉ email, không có gì để tra.");
    }
    if is_path(text) {
        return Some("Đây là đường dẫn file, không có gì để tra.");
    }
    if is_code(text) {
        return Some("Đây là đoạn code, không có gì để tra.");
    }
    if target_lang.eq_ignore_ascii_case("vi") && is_vietnamese(text) {
        return Some("Đây đã là tiếng Việt, không cần tra.");
    }
    None
}

fn is_email(token: &str) -> bool {
    token.split_once('@').is_some_and(|(user, domain)| {
        !user.is_empty() && domain.contains('.') && !domain.ends_with('.')
    })
}

fn is_path(text: &str) -> bool {
    let drive = matches!(text.as_bytes(), [d, b':', b'\\' | b'/', ..] if d.is_ascii_alphabetic());
    if drive || text.starts_with(r"\\") {
        return true;
    }
    if text.contains(char::is_whitespace) || !text.contains(['/', '\\']) {
        return false;
    }
    if ["/", "./", "../", "~/"].iter().any(|p| text.starts_with(p)) {
        return true;
    }
    // A last segment with a file extension, as in `src/llm.rs` but not `U.S./U.K.`.
    let last = text.rsplit(['/', '\\']).next().unwrap_or_default();
    last.rsplit_once('.').is_some_and(|(stem, ext)| {
        stem.chars().count() >= 2
            && (1..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

fn is_code(text: &str) -> bool {
    let symbols = ["::", "=>", "==", "!=", "&&", "||", "();", "</"];
    // Prose may mention a symbol; code rarely has this many plain words in a row.
    if has_prose(text) {
        return false;
    }
    symbols.iter().any(|s| text.contains(s))
        || (text.contains('{') && text.contains('}'))
        || (text.ends_with(';') && text.contains(['(', '=']))
        || (!text.contains(char::is_whitespace) && text.contains('_'))
}

fn has_prose(text: &str) -> bool {
    let mut run = 0;
    text.split_whitespace().any(|token| {
        let word = token.trim_matches(|c: char| ",.;:!?\"()".contains(c));
        let plain = word.chars().any(char::is_alphabetic)
            && word
                .chars()
                .all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'));
        run = if plain { run + 1 } else { 0 };
        run >= 4
    })
}

/// At least half of the words carry a letter that Vietnamese uses and the
/// languages being learned mostly do not.
fn is_vietnamese(text: &str) -> bool {
    let marked = |c: char| {
        matches!(
            c,
            'đ' | 'Đ' | 'ơ' | 'Ơ' | 'ư' | 'Ư' | '\u{1EA0}'..='\u{1EF9}'
        )
    };
    let words = text.split_whitespace().count();
    let vietnamese = text
        .split_whitespace()
        .filter(|w| w.contains(marked))
        .count();
    vietnamese > 0 && vietnamese * 2 >= words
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
/// then falls back to a copy shortcut + clipboard restore for Chromium/Electron apps.
pub fn capture_selection() -> Result<Option<CapturedSelection>, String> {
    let source = foreground_source();

    let (selection, focused_class) = read_selection_uia();
    if let Some((text, bounds, context)) = selection {
        return Ok(Some(CapturedSelection {
            text,
            source,
            bounds,
            context,
        }));
    }

    // Copying replaces the clipboard, so do not start unless it can be put back.
    let previous = snapshot_clipboard()
        .ok_or("Không tra được vì không giữ lại được nội dung đang có trong clipboard.")?;
    let seq_before = unsafe { GetClipboardSequenceNumber() };

    // Brief pause so the triggering key-up finishes before we inject the shortcut.
    thread::sleep(Duration::from_millis(40));
    send_copy(copy_key(
        foreground_class().as_deref(),
        focused_class.as_deref(),
    ))?;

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
    let _ = restore_clipboard(&previous);

    Ok(raw
        .as_deref()
        .and_then(clean_selection)
        .map(|text| CapturedSelection {
            text,
            source,
            bounds: None,
            context: None,
        }))
}

/// Returns the selection, if `TextPattern` gives one, and the focused element's class.
fn read_selection_uia() -> (Option<UiaSelection>, Option<String>) {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = hr.is_ok();

        let result = (|| {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let focused = automation.GetFocusedElement().ok()?;
            let class = focused
                .CurrentClassName()
                .ok()
                .map(|c| String::from_utf16_lossy(&c));
            let selection = (|| {
                let pattern: IUIAutomationTextPattern =
                    focused.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let ranges = pattern.GetSelection().ok()?;
                if ranges.Length().ok()? <= 0 {
                    return None;
                }
                let first = ranges.GetElement(0).ok()?;
                let raw = first.GetText(MAX_SELECTION_CHARS as i32).ok()?;
                let text = clean_selection(&String::from_utf16_lossy(&raw))?;
                let context = selection_context(&first, &String::from_utf16_lossy(&raw));
                Some((text, selection_bounds(&first), context))
            })();
            Some((selection, class))
        })();

        if should_uninit {
            CoUninitialize();
        }
        result.unwrap_or_default()
    }
}

/// Text, screen bounds and surrounding sentence.
type UiaSelection = (String, Option<RECT>, Option<String>);

/// UI Automation has no sentence unit, so take the paragraph and cut it.
fn selection_context(range: &IUIAutomationTextRange, selection: &str) -> Option<String> {
    const LIMIT: i32 = 20_000;
    unsafe {
        let paragraph = range.Clone().ok()?;
        paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph).ok()?;
        let before = paragraph.Clone().ok()?;
        before
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                range,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?;
        let after = paragraph.Clone().ok()?;
        after
            .MoveEndpointByRange(
                TextPatternRangeEndpoint_Start,
                range,
                TextPatternRangeEndpoint_End,
            )
            .ok()?;
        let before = before.GetText(LIMIT).ok()?;
        // Cut at the limit, the text no longer reaches the selection.
        if before.len() >= LIMIT as usize {
            return None;
        }
        sentence_around(
            &String::from_utf16_lossy(&before),
            selection,
            &String::from_utf16_lossy(&after.GetText(LIMIT).ok()?),
        )
    }
}

fn selection_bounds(range: &IUIAutomationTextRange) -> Option<RECT> {
    unsafe {
        let rects = range.GetBoundingRectangles().ok()?;
        if rects.is_null() {
            return None;
        }
        let bounds = union_uia_rectangles(rects);
        let _ = SafeArrayDestroy(rects);
        bounds
    }
}

unsafe fn union_uia_rectangles(rects: *const SAFEARRAY) -> Option<RECT> {
    unsafe {
        if SafeArrayGetDim(rects) != 1
            || SafeArrayGetVartype(rects).ok()? != VT_R8
            || SafeArrayGetLBound(rects, 1).ok()? != 0
        {
            return None;
        }
        let len = SafeArrayGetUBound(rects, 1).ok()?.checked_add(1)?;
        if len % 4 != 0 {
            return None;
        }

        let mut bounds: Option<RECT> = None;
        for start in (0..len).step_by(4) {
            let mut coords = [0.0_f64; 4];
            for (offset, coord) in coords.iter_mut().enumerate() {
                SafeArrayGetElement(rects, &(start + offset as i32), (coord as *mut f64).cast())
                    .ok()?;
            }
            if let Some(rect) = screen_rect(coords) {
                bounds = Some(match bounds {
                    Some(previous) => RECT {
                        left: previous.left.min(rect.left),
                        top: previous.top.min(rect.top),
                        right: previous.right.max(rect.right),
                        bottom: previous.bottom.max(rect.bottom),
                    },
                    None => rect,
                });
            }
        }
        bounds
    }
}

fn screen_rect([left, top, width, height]: [f64; 4]) -> Option<RECT> {
    let right = (left + width).ceil();
    let bottom = (top + height).ceil();
    let left = left.floor();
    let top = top.floor();
    if width <= 0.0
        || height <= 0.0
        || [left, top, right, bottom]
            .into_iter()
            .any(|coord| !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&coord))
    {
        return None;
    }
    Some(RECT {
        left: left as i32,
        top: top as i32,
        right: right as i32,
        bottom: bottom as i32,
    })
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
    // Clipboard history and managers hold it briefly after every change.
    for _ in 0..20 {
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

/// Formats whose data is a memory block. The rest are GDI or private handles;
/// Windows rebuilds CF_BITMAP from the saved DIB.
fn is_memory_format(format: u32) -> bool {
    !matches!(
        format,
        2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E | 0x200..=0x3FF
    )
}

fn snapshot_clipboard() -> Option<ClipboardSnapshot> {
    snapshot_clipboard_within(MAX_CLIPBOARD_BYTES)
}

fn snapshot_clipboard_within(limit: usize) -> Option<ClipboardSnapshot> {
    if !open_clipboard_with_retry() {
        return None;
    }
    let mut snapshot = Vec::new();
    let mut total = 0;
    let mut format = 0;
    let mut held_data = false;
    let mut too_big = false;
    loop {
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            break;
        }
        held_data = true;
        if !is_memory_format(format) {
            continue;
        }
        let Ok(handle) = (unsafe { GetClipboardData(format) }) else {
            continue;
        };
        let hmem = HGLOBAL(handle.0);
        let size = unsafe { GlobalSize(hmem) };
        if size == 0 {
            continue;
        }
        if size > limit - total {
            too_big = true;
            break;
        }
        let ptr = unsafe { GlobalLock(hmem) } as *const u8;
        if ptr.is_null() {
            continue;
        }
        snapshot.push((
            format,
            unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec(),
        ));
        total += size;
        let _ = unsafe { GlobalUnlock(hmem) };
    }
    let _ = unsafe { CloseClipboard() };
    (!too_big && !(held_data && snapshot.is_empty())).then_some(snapshot)
}

fn restore_clipboard(snapshot: &ClipboardSnapshot) -> Result<(), String> {
    if !open_clipboard_with_retry() {
        return Err("failed to open clipboard".into());
    }
    let res = (|| {
        unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard failed: {e}"))?;
        let mut result = Ok(());
        for (format, bytes) in snapshot {
            // One rejected format must not lose the others.
            if let Err(e) = set_clipboard_bytes(*format, bytes) {
                result = Err(e);
            }
        }
        result
    })();
    let _ = unsafe { CloseClipboard() };
    res
}

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<(), String> {
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
        .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
    let dst = unsafe { GlobalLock(hmem) } as *mut u8;
    if dst.is_null() {
        return Err("GlobalLock failed".into());
    }
    unsafe {
        copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(format, Some(windows::Win32::Foundation::HANDLE(hmem.0)))
            .map_err(|e| format!("SetClipboardData failed: {e}"))?;
    }
    Ok(())
}

fn foreground_class() -> Option<String> {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(GetForegroundWindow(), &mut buf) };
    (len > 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

/// The key pressed with Ctrl to copy. Ctrl+C interrupts the running program in a
/// terminal with nothing selected, so terminals get Ctrl+Insert.
fn copy_key(window_class: Option<&str>, focused_class: Option<&str>) -> VIRTUAL_KEY {
    let terminal = matches!(
        window_class,
        Some("ConsoleWindowClass" | "CASCADIA_HOSTING_WINDOW_CLASS" | "mintty")
    ) || focused_class.is_some_and(|c| c.contains("xterm"));
    // Chromium builds its accessibility tree only after the first query. Until
    // then it may be hiding a terminal, and Ctrl+Insert copies anywhere in it.
    let unknown =
        window_class == Some("Chrome_WidgetWin_1") && matches!(focused_class, None | Some("View"));
    if terminal || unknown { VK_INSERT } else { VK_C }
}

fn send_copy(key: VIRTUAL_KEY) -> Result<(), String> {
    let extended = if key == VK_INSERT {
        KEYEVENTF_EXTENDEDKEY
    } else {
        KEYBD_EVENT_FLAGS::default()
    };
    let inputs = [
        key_input(VK_CONTROL, KEYBD_EVENT_FLAGS::default()),
        key_input(key, extended),
        key_input(key, extended | KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(format!("SendInput sent {sent}/{} events", inputs.len()));
    }
    Ok(())
}

fn key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};

    #[test]
    fn joins_visible_selection_lines_and_skips_invalid_rectangles() {
        let coords = [
            -220.5, 200.0, 170.0, 16.0, -230.0, 216.0, 78.0, 16.5, 100.0, 400.0, 0.0, 20.0,
        ];
        let bounds = unsafe {
            let rects = SafeArrayCreateVector(VT_R8, 0, coords.len() as u32);
            assert!(!rects.is_null());
            for (index, value) in coords.iter().enumerate() {
                SafeArrayPutElement(rects, &(index as i32), (value as *const f64).cast()).unwrap();
            }
            let bounds = union_uia_rectangles(rects);
            SafeArrayDestroy(rects).unwrap();
            bounds
        };
        assert_eq!(
            bounds,
            Some(RECT {
                left: -230,
                top: 200,
                right: -50,
                bottom: 233,
            })
        );
    }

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
    fn terminals_copy_with_ctrl_insert_never_ctrl_c() {
        for class in [
            "ConsoleWindowClass",
            "CASCADIA_HOSTING_WINDOW_CLASS",
            "mintty",
        ] {
            assert_eq!(copy_key(Some(class), None), VK_INSERT, "{class}");
        }
        // VS Code's terminal is an xterm.js textarea inside a Chromium window.
        assert_eq!(
            copy_key(Some("Chrome_WidgetWin_1"), Some("xterm-helper-textarea")),
            VK_INSERT
        );
        assert_eq!(
            copy_key(Some("Chrome_WidgetWin_1"), Some("native-edit-context")),
            VK_C
        );
        // "View" is all Chromium reports until accessibility is on, so the
        // focused element could be a terminal.
        assert_eq!(
            copy_key(Some("Chrome_WidgetWin_1"), Some("View")),
            VK_INSERT
        );
        assert_eq!(copy_key(Some("Chrome_WidgetWin_1"), None), VK_INSERT);
        assert_eq!(copy_key(None, None), VK_C);
    }

    /// Moves this test process to its own window station, which has its own clipboard,
    /// so the test cannot touch the user's one.
    fn use_private_clipboard() {
        use windows::Win32::System::StationsAndDesktops::{
            CreateWindowStationW, SetProcessWindowStation,
        };

        // 0x37F is WINSTA_ALL_ACCESS.
        let station = unsafe { CreateWindowStationW(None, 0, 0x37F, None) }.unwrap();
        unsafe { SetProcessWindowStation(station) }.unwrap();
    }

    #[test]
    #[ignore = "switches the process window station, run it alone"]
    fn clipboard_snapshot_restores_formats_other_than_text() {
        use windows::Win32::System::DataExchange::RegisterClipboardFormatW;

        use_private_clipboard();
        let custom = unsafe { RegisterClipboardFormatW(windows::core::w!("steep-test")) };
        let text: Vec<u8> = "a\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        restore_clipboard(&vec![(CF_UNICODETEXT_ID, text), (custom, vec![1, 2, 3, 4])]).unwrap();

        let saved = snapshot_clipboard().unwrap();
        restore_clipboard(&Vec::new()).unwrap();
        assert_eq!(read_clipboard_text(), None);
        restore_clipboard(&saved).unwrap();

        assert_eq!(read_clipboard_text().as_deref(), Some("a"));
        let after = snapshot_clipboard().unwrap();
        let data = after.iter().find(|(format, _)| *format == custom);
        assert!(data.expect("custom format").1.starts_with(&[1, 2, 3, 4]));
    }

    #[test]
    fn rejects_input_that_is_not_worth_looking_up() {
        for text in [
            "https://github.com/ltv56/steep",
            "www.example.com",
            "an.nguyen@mail.com",
            r"C:\Users\Admin\notes.txt",
            "src/llm.rs",
            "~/projects/steep",
            "let x = foo();",
            "fn main() {}",
            "std::env::var",
            "snake_case_name",
            "đẹp",
            "Tôi muốn học tiếng Anh",
        ] {
            assert!(not_lookup(text, "vi").is_some(), "{text}");
        }
        for text in [
            "went",
            "call off",
            "local-first",
            "and/or",
            "U.S./U.K.",
            "42",
            "e.g.",
            "résumé",
            "我学习中文！",
            "我们 call off 了会议",
            "She said no; then she left.",
            "I love eating phở there",
        ] {
            assert_eq!(not_lookup(text, "vi"), None, "{text}");
        }
        assert_eq!(not_lookup("Tôi muốn học tiếng Anh", "en"), None);
    }

    #[test]
    fn prose_that_mentions_a_code_symbol_is_looked_up() {
        for text in [
            "The => syntax defines an arrow function in JavaScript.",
            "In Rust you use :: to reach an associated item.",
            "Use && when both conditions have to be true.",
        ] {
            assert_eq!(not_lookup(text, "vi"), None, "{text}");
        }
        for text in ["return a == b && c != d;", "if (x > 0) { return x; }"] {
            assert!(not_lookup(text, "vi").is_some(), "{text}");
        }
    }

    #[test]
    #[ignore = "switches the process window station, run it alone"]
    fn clipboard_snapshot_refuses_what_it_cannot_put_back() {
        use_private_clipboard();
        restore_clipboard(&vec![(CF_UNICODETEXT_ID, vec![b'a', 0, 0, 0])]).unwrap();
        assert!(snapshot_clipboard_within(2).is_none());
        assert!(snapshot_clipboard_within(64).is_some());
        restore_clipboard(&Vec::new()).unwrap();
        assert!(snapshot_clipboard_within(2).is_some(), "nothing to lose");
    }

    #[test]
    fn cuts_the_sentence_around_the_selection() {
        for (before, selection, after, sentence) in [
            (
                "We met. She will ",
                "run",
                " the firm. Nobody objected.",
                "She will run the firm.",
            ),
            (
                "Did you know? They ",
                "called off",
                " the game! Yes.",
                "They called off the game!",
            ),
            ("你好。我们", "学习", "中文！再见。", "我们学习中文！"),
            (
                "Title line\nShe will ",
                "run",
                " it\r\nNext",
                "She will run it",
            ),
            // A dot inside a number or after an abbreviation does not end it.
            (
                "Mr. Lee paid 3.5 to ",
                "run",
                " it. Bye.",
                "Mr. Lee paid 3.5 to run it.",
            ),
            (
                "Use a tool, e.g. Git, to ",
                "run",
                " it.",
                "Use a tool, e.g. Git, to run it.",
            ),
            // The word also appears earlier in the paragraph.
            ("I run. You ", "run", " too.", "You run too."),
            ("He said \"Go.\" Then ", "run", "!", "Then run!"),
        ] {
            assert_eq!(
                sentence_around(before, selection, after).as_deref(),
                Some(sentence),
                "{before}|{selection}|{after}"
            );
        }
    }

    #[test]
    fn has_no_context_when_it_would_add_nothing() {
        assert_eq!(sentence_around("", "run", ""), None);
        assert_eq!(sentence_around("One. ", "Run", ". Two."), None);
        assert_eq!(sentence_around("One. ", "She ran.", " Two."), None);
        assert_eq!(sentence_around("I ", "ran. Then I", " sat."), None);
    }

    #[test]
    fn a_long_sentence_is_cut_around_the_selection() {
        let filler = "word ".repeat(200);
        let cut = sentence_around(&filler, "needle", &format!(" {filler}")).unwrap();
        assert!(cut.chars().count() <= MAX_CONTEXT_CHARS, "{}", cut.len());
        assert!(cut.contains("word needle word"));
        assert!(cut.starts_with("word ") && cut.ends_with(" word"), "{cut}");
    }

    #[test]
    fn detects_word_vs_sentence() {
        assert!(!is_sentence("ubiquitous"));
        assert!(!is_sentence("take off"));
        assert!(is_sentence("Smartphones are ubiquitous today."));
        assert!(is_sentence("She decided to call it a day"));
    }
}
