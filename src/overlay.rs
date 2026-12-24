use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout, IDWriteTextLayout1,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromRect, SelectObject,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, IDC_ARROW, IDC_HAND,
    KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SW_HIDE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SetCursor, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow,
    WM_APP, WM_CONTEXTMENU, WM_COPYDATA, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Interface, PCWSTR, Result as WinResult, w};

use crate::capture::{clean_selection, is_sentence};
use crate::chinese::{contains_cjk, detect_tone_from_marked, tone_rgb};
use crate::llm::LookupResult;
use crate::tray::{self, TrayAction, WM_TRAY};
use crate::tts::{MissingVoice, speak_async, whole_sentence};

const WM_APP_UPDATE: u32 = WM_APP + 1;
const COPYDATA_LOOKUP_MAGIC: usize = 0x5354_4550; // "STEP" (online/daemon default)
const COPYDATA_LOOKUP_OFFLINE_MAGIC: usize = 0x5354_454F; // "STEO" (strict offline)
const COPYDATA_TIMEOUT_MS: u32 = 500;
const MAX_IPC_BYTES: usize = 16_384;
const TIMER_DISMISS: usize = 1;
const TIMER_TRAY: usize = 2;
const TRAY_REFRESH_MS: u32 = 60_000;
const DISMISS_POLL_MS: u32 = 80;
/// Dismiss polls between two steps of the loading dots.
const TICKS_PER_DOT: u32 = 5;
const MAX_ERROR_TITLE_CHARS: usize = 40;
const APP_LABEL: &str = "STEEP";
/// Extra space after each letter of the app label, in DIPs.
const APP_LABEL_SPACING_DIP: f32 = 1.8;
const LOADING_TEXT: &str = "đang tra...";

const MAX_POPUP_W_DIP: f32 = 360.0;
const MIN_POPUP_W_DIP: f32 = 240.0;
const PAD_X_DIP: f32 = 13.0;
const PAD_Y_DIP: f32 = 10.0;
const CORNER_RADIUS_DIP: f32 = 13.0;
const BTN_H_DIP: f32 = 21.0;
const BTN_PAD_X_DIP: f32 = 8.0;
const BTN_GAP_DIP: f32 = 5.0;
const CURSOR_OFFSET_X: i32 = 12;
const CURSOR_OFFSET_Y: i32 = 18;
const SELECTION_GAP: i32 = 8;
const SCREEN_MARGIN: i32 = 10;
/// Longer text scrolls inside the popup.
const SCROLL_MAX_H_DIP: f32 = 200.0;
const SCROLL_STEP_DIP: f32 = 40.0;
// Glyphs of Segoe MDL2 Assets, which ships with Windows.
const ICON_SPEAK: &str = "\u{E767}";
const ICON_SAVE: &str = "\u{E710}";
const ICON_SAVED: &str = "\u{E73E}";
const ICON_BTN_W_DIP: f32 = 27.0;
const VOICE_SETTINGS_LABEL: &str = "Mở cài đặt giọng nói";
const CONTEXT_LABEL: &str = "Câu";
const NEW_MEANING_LABEL: &str = "+ Nghĩa mới";
const SAVED_PREFIX: &str = "Đã lưu: ";
/// Between the meanings that are saved one at a time.
const SENSE_ROW_GAP_DIP: f32 = 4.0;
const SENSE_BTN_GAP_DIP: f32 = 8.0;

#[derive(Debug, Clone)]
pub enum PopupContent {
    Hidden,
    Loading(String),
    /// `text` is what was looked up; `None` puts the app's name in its place.
    Error {
        text: Option<String>,
        message: String,
    },
    Result(LookupResult),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Computes the top-left screen position for the popup near `cursor`,
/// flipping above the cursor if it overflows the bottom and clamping inside `work`.
pub fn clamp_popup_origin(
    cursor: (i32, i32),
    size: (i32, i32),
    work: (i32, i32, i32, i32),
) -> (i32, i32) {
    popup_origin(PopupAnchor::Cursor(cursor), size, work)
}

#[derive(Clone, Copy, Debug)]
enum PopupAnchor {
    Cursor((i32, i32)),
    Selection(RECT),
}

fn popup_origin(anchor: PopupAnchor, size: (i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (width, height) = size;
    let (work_left, work_top, work_right, work_bottom) = work;

    let (x, below, above) = match anchor {
        PopupAnchor::Cursor((x, y)) => (
            x.saturating_add(CURSOR_OFFSET_X),
            y.saturating_add(CURSOR_OFFSET_Y),
            y.saturating_sub(12),
        ),
        PopupAnchor::Selection(rect) => (
            rect.left,
            rect.bottom.saturating_add(SELECTION_GAP),
            rect.top.saturating_sub(SELECTION_GAP),
        ),
    };
    let max_x = (work_right - width - SCREEN_MARGIN).max(work_left + SCREEN_MARGIN);
    let bottom_limit = work_bottom - height - SCREEN_MARGIN;
    let max_y = bottom_limit.max(work_top + SCREEN_MARGIN);
    let y = if below <= bottom_limit {
        below
    } else {
        above.saturating_sub(height)
    };
    (
        x.clamp(work_left + SCREEN_MARGIN, max_x),
        y.clamp(work_top + SCREEN_MARGIN, max_y),
    )
}

#[derive(Debug)]
struct SharedState {
    content: PopupContent,
    anchor: PopupAnchor,
    show_examples: bool,
    show_context: bool,
    /// One flag for each meaning the popup can save.
    saved: Vec<bool>,
    /// The meanings still being written.
    saving: Vec<usize>,
    /// Set when a write was refused, to whether it was saving or removing.
    save_error: Option<bool>,
    other_meanings: Vec<String>,
    lookup_count: usize,
    missing_voice: Option<MissingVoice>,
    request: u64,
    scroll: f32,
}

impl SharedState {
    fn hidden() -> Self {
        Self {
            content: PopupContent::Hidden,
            anchor: PopupAnchor::Cursor((0, 0)),
            show_examples: false,
            show_context: false,
            saved: Vec::new(),
            saving: Vec::new(),
            save_error: None,
            other_meanings: Vec::new(),
            lookup_count: 0,
            missing_voice: None,
            request: 0,
            scroll: 0.0,
        }
    }

    fn begin(&mut self, word: &str, anchor: PopupAnchor) -> u64 {
        *self = Self {
            content: PopupContent::Loading(word.to_string()),
            anchor,
            request: self.request + 1,
            ..Self::hidden()
        };
        self.request
    }

    /// An answer is stale once the popup was closed or a newer lookup started.
    fn accepts(&self, id: u64) -> bool {
        id == self.request && !matches!(self.content, PopupContent::Hidden)
    }

    /// Flips the saved mark of one meaning and says what to save or remove.
    fn toggle_save(&mut self, row: usize) -> Option<(LookupResult, bool)> {
        let PopupContent::Result(res) = &self.content else {
            return None;
        };
        if self.saving.contains(&row) {
            return None;
        }
        let saved = self.saved.get_mut(row)?;
        *saved = !*saved;
        self.saving.push(row);
        self.save_error = None;
        Some((res.picked(row), *saved))
    }

    /// Takes in how a write went and says whether the popup changed.
    fn finish_save(&mut self, id: u64, row: usize, wanted: bool, ok: bool) -> bool {
        if !self.accepts(id) {
            return false;
        }
        self.saving.retain(|&r| r != row);
        if ok {
            return false;
        }
        if let Some(saved) = self.saved.get_mut(row) {
            *saved = !wanted;
        }
        self.save_error = Some(wanted);
        true
    }

    /// Replaces the pending lookup with an error about the same text.
    fn fail(&mut self, message: &str) {
        let text = match &self.content {
            PopupContent::Loading(w) if !w.is_empty() => {
                Some(match w.char_indices().nth(MAX_ERROR_TITLE_CHARS) {
                    Some((cut, _)) => format!("{}…", &w[..cut]),
                    None => w.clone(),
                })
            }
            _ => None,
        };
        self.content = PopupContent::Error {
            text,
            message: message.to_string(),
        };
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalLookupRequest {
    pub text: String,
    pub offline_only: bool,
}

/// What the save button stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveState {
    Unsaved,
    /// The word is saved, but not with the meaning on screen.
    NewMeaning,
    Saved,
}

impl SaveState {
    fn of(saved: bool, other_meanings: &[String]) -> Self {
        match (saved, other_meanings.is_empty()) {
            (true, _) => Self::Saved,
            (false, true) => Self::Unsaved,
            (false, false) => Self::NewMeaning,
        }
    }
}

fn saved_line(other_meanings: &[String]) -> Option<String> {
    (!other_meanings.is_empty()).then(|| format!("{SAVED_PREFIX}{}", other_meanings.join("; ")))
}

const SAVE_FAILED: &str = "Chưa lưu được. Bấm lại để thử.";
const REMOVE_FAILED: &str = "Chưa bỏ lưu được. Bấm lại để thử.";

fn save_error_line(save_error: Option<bool>) -> Option<&'static str> {
    save_error.map(|saving| if saving { SAVE_FAILED } else { REMOVE_FAILED })
}

/// The sentence a word was read in and its translation, when both are known.
fn context_block(r: &LookupResult) -> Option<(&str, &str)> {
    let sentence = r.context_sentence.as_deref()?;
    let translation = r.sentence_translation.as_deref()?;
    (!translation.trim().is_empty() && translation != r.meaning).then_some((sentence, translation))
}

/// Saves or removes one meaning. An error leaves the button as it was.
pub type SaveCallback = Arc<dyn Fn(LookupResult, bool) -> Result<(), String> + Send + Sync>;
pub type ExternalLookupCallback = Arc<dyn Fn(ExternalLookupRequest) + Send + Sync>;
pub type TrayActionCallback = Arc<dyn Fn(TrayAction) + Send + Sync>;

#[derive(Clone)]
pub struct TrayOptions {
    pub offline_flag: Arc<AtomicBool>,
    pub on_action: TrayActionCallback,
    /// Cards due today, shown in the tooltip and the menu.
    pub due: Arc<dyn Fn() -> usize + Send + Sync>,
}

impl TrayOptions {
    fn tooltip(&self) -> String {
        tray::tooltip(self.offline_flag.load(Ordering::Relaxed), (self.due)())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcSendStatus {
    Delivered,
    DaemonNotRunning,
    TimedOut(String),
}

/// Validates and decodes an incoming `WM_COPYDATA` UTF-8 lookup payload,
/// preserving whether the caller requested strict offline mode.
pub fn decode_copydata_payload(dw_data: usize, bytes: &[u8]) -> Option<ExternalLookupRequest> {
    let offline_only = match dw_data {
        COPYDATA_LOOKUP_MAGIC => false,
        COPYDATA_LOOKUP_OFFLINE_MAGIC => true,
        _ => return None,
    };
    if bytes.is_empty() || bytes.len() > MAX_IPC_BYTES {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let cleaned = clean_selection(text)?;
    Some(ExternalLookupRequest {
        text: cleaned,
        offline_only,
    })
}

/// Sends a lookup query to an already-running `steep` daemon via `WM_COPYDATA` using
/// `SendMessageTimeoutW` so the caller never hangs if the daemon is unresponsive.
pub fn send_lookup_to_daemon(text: &str, offline_only: bool) -> IpcSendStatus {
    let Some(cleaned) = clean_selection(text) else {
        return IpcSendStatus::TimedOut("empty lookup text".into());
    };
    let bytes = cleaned.as_bytes();
    if bytes.len() > MAX_IPC_BYTES {
        return IpcSendStatus::TimedOut("lookup text exceeds IPC limit".into());
    }

    let hwnd = match unsafe { FindWindowW(w!("SteepPassiveOverlay"), PCWSTR::null()) } {
        Ok(h) if !h.0.is_null() => h,
        _ => return IpcSendStatus::DaemonNotRunning,
    };

    let magic = if offline_only {
        COPYDATA_LOOKUP_OFFLINE_MAGIC
    } else {
        COPYDATA_LOOKUP_MAGIC
    };
    let cds = COPYDATASTRUCT {
        dwData: magic,
        cbData: bytes.len() as u32,
        lpData: bytes.as_ptr() as *mut c_void,
    };
    let mut lresult: usize = 0;
    let res = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            COPYDATA_TIMEOUT_MS,
            Some(&mut lresult),
        )
    };
    if res.0 != 0 && lresult != 0 {
        IpcSendStatus::Delivered
    } else {
        IpcSendStatus::TimedOut(
            "running steep daemon did not acknowledge WM_COPYDATA within 500ms".into(),
        )
    }
}

#[derive(Clone)]
pub struct OverlayHandle {
    hwnd_raw: isize,
    shared: Arc<Mutex<SharedState>>,
}

impl OverlayHandle {
    /// Spawns a dedicated Win32 thread hosting the non-focus-stealing passive popup.
    pub fn spawn() -> Result<Self, String> {
        Self::spawn_with_callbacks(None, None)
    }

    /// Spawns the passive popup with an optional save callback.
    pub fn spawn_with_save(on_save: Option<SaveCallback>) -> Result<Self, String> {
        Self::spawn_with_callbacks(on_save, None)
    }

    /// Spawns the passive popup with save and external `WM_COPYDATA` lookup callbacks.
    pub fn spawn_with_callbacks(
        on_save: Option<SaveCallback>,
        on_external_lookup: Option<ExternalLookupCallback>,
    ) -> Result<Self, String> {
        Self::spawn_full(on_save, on_external_lookup, None)
    }

    /// Spawns the passive popup with save, external `WM_COPYDATA`, and optional system tray icon.
    pub fn spawn_full(
        on_save: Option<SaveCallback>,
        on_external_lookup: Option<ExternalLookupCallback>,
        tray_opts: Option<TrayOptions>,
    ) -> Result<Self, String> {
        let shared = Arc::new(Mutex::new(SharedState::hidden()));
        let shared_thread = Arc::clone(&shared);
        let (tx, rx) = mpsc::channel::<Result<isize, String>>();

        thread::spawn(move || {
            if let Err(e) =
                run_overlay_loop(shared_thread, on_save, on_external_lookup, tray_opts, tx)
            {
                eprintln!("steep overlay error: {e}");
            }
        });

        let hwnd_raw = rx
            .recv()
            .map_err(|_| "overlay thread exited before initialization".to_string())??;

        Ok(Self { hwnd_raw, shared })
    }

    /// Opens the popup for a new lookup and returns its id for the answer.
    pub fn show_loading(&self, word: &str) -> u64 {
        self.show_loading_at_selection(word, None)
    }

    pub fn show_loading_at_selection(&self, word: &str, bounds: Option<RECT>) -> u64 {
        let anchor =
            bounds.map_or_else(|| PopupAnchor::Cursor(cursor_pos()), PopupAnchor::Selection);
        let id = self.shared.lock().map_or(0, |mut s| s.begin(word, anchor));
        self.notify_update();
        id
    }

    pub fn show_result_with_meta(
        &self,
        id: u64,
        result: LookupResult,
        lookup_count: usize,
        saved: Vec<bool>,
        other_meanings: Vec<String>,
    ) {
        if let Ok(mut s) = self.shared.lock() {
            if !s.accepts(id) {
                return;
            }
            s.content = PopupContent::Result(result);
            s.saved = saved;
            s.other_meanings = other_meanings;
            s.lookup_count = lookup_count;
        }
        self.notify_update();
    }

    pub fn show_error(&self, id: u64, message: &str) {
        if let Ok(mut s) = self.shared.lock() {
            if !s.accepts(id) {
                return;
            }
            s.fail(message);
        }
        self.notify_update();
    }

    pub fn is_visible(&self) -> bool {
        self.shared
            .lock()
            .map(|s| !matches!(s.content, PopupContent::Hidden))
            .unwrap_or(false)
    }

    pub fn hide(&self) {
        if let Ok(mut s) = self.shared.lock() {
            s.content = PopupContent::Hidden;
        }
        self.notify_update();
    }

    fn notify_update(&self) {
        post_update(self.hwnd_raw);
    }
}

/// Asks the popup's thread to draw the shared state again.
fn post_update(hwnd_raw: isize) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_APP_UPDATE, WPARAM(0), LPARAM(0));
    }
}

fn cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        (pt.x, pt.y)
    } else {
        (200, 200)
    }
}

#[derive(Default)]
struct HitTargets {
    speak_btn: Option<RectF>,
    example_btn: Option<RectF>,
    context_btn: Option<RectF>,
    save_btn: Option<RectF>,
    voice_settings_btn: Option<RectF>,
    speak_line_btn: Option<RectF>,
    /// The save buttons of the meanings that are on screen, by meaning.
    sense_btns: Vec<(usize, RectF)>,
    max_scroll: f32,
}

impl HitTargets {
    fn over_button(&self, x: f32, y: f32) -> bool {
        [
            self.speak_btn,
            self.example_btn,
            self.context_btn,
            self.save_btn,
            self.voice_settings_btn,
            self.speak_line_btn,
        ]
        .into_iter()
        .flatten()
        .chain(self.sense_btns.iter().map(|(_, r)| *r))
        .any(|r| r.contains(x, y))
    }
}

struct WindowState {
    shared: Arc<Mutex<SharedState>>,
    on_save: Option<SaveCallback>,
    on_external_lookup: Option<ExternalLookupCallback>,
    tray: Option<TrayOptions>,
    taskbar_created: u32,
    renderer: Renderer,
    hits: RefCell<HitTargets>,
    visible: Cell<bool>,
    lbutton_was_down: Cell<bool>,
    ticks: Cell<u32>,
}

struct Renderer {
    _d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    head_fmt: IDWriteTextFormat,
    ipa_fmt: IDWriteTextFormat,
    body_fmt: IDWriteTextFormat,
    example_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    /// One line with an ellipsis, for the selected sentence.
    line_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    /// The plus and check glyphs fill their box more than the speaker does.
    save_icon_fmt: IDWriteTextFormat,
    /// The text being looked up is set apart from a result until it arrives.
    pending_head_fmt: IDWriteTextFormat,
    pending_line_fmt: IDWriteTextFormat,
    pending_fmt: IDWriteTextFormat,
    /// The app's name, set apart from text the user selected.
    label_fmt: IDWriteTextFormat,
    /// How many of the three loading dots are hidden.
    hidden_dots: Cell<u32>,
    dpi: Cell<f32>,
}

impl Renderer {
    fn new(dpi: f32) -> WinResult<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = d2d.CreateDCRenderTarget(&props)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let make_fmt = |font, weight, size, align| -> WinResult<IDWriteTextFormat> {
                let fmt = dwrite.CreateTextFormat(
                    font,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                fmt.SetTextAlignment(align)?;
                Ok(fmt)
            };

            let head_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                14.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let ipa_fmt = make_fmt(
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let body_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                13.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let example_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let btn_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            let line_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            line_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&line_fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            line_fmt.SetTrimming(&trimming, &ellipsis)?;

            let icon_fmt = make_fmt(
                w!("Segoe MDL2 Assets"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            let make_italic = |font, size| -> WinResult<IDWriteTextFormat> {
                let fmt = dwrite.CreateTextFormat(
                    font,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_ITALIC,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                Ok(fmt)
            };
            let pending_head_fmt = make_italic(w!("Georgia"), 16.0)?;
            let pending_line_fmt = make_italic(w!("Georgia"), 13.0)?;
            pending_line_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let ellipsis = dwrite.CreateEllipsisTrimmingSign(&pending_line_fmt)?;
            pending_line_fmt.SetTrimming(&trimming, &ellipsis)?;
            let pending_fmt = make_italic(w!("Segoe UI"), 12.0)?;

            let save_icon_fmt = make_fmt(
                w!("Segoe MDL2 Assets"),
                DWRITE_FONT_WEIGHT_NORMAL,
                10.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            let label_fmt = make_fmt(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                10.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;

            Ok(Self {
                _d2d: d2d,
                dwrite,
                target,
                head_fmt,
                ipa_fmt,
                body_fmt,
                example_fmt,
                btn_fmt,
                line_fmt,
                icon_fmt,
                save_icon_fmt,
                pending_head_fmt,
                pending_line_fmt,
                pending_fmt,
                label_fmt,
                hidden_dots: Cell::new(0),
                dpi: Cell::new(dpi),
            })
        }
    }

    fn set_dpi(&self, dpi: f32) {
        unsafe { self.target.SetDpi(dpi, dpi) };
        self.dpi.set(dpi);
    }

    fn layout_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        max_w: f32,
    ) -> WinResult<(IDWriteTextLayout, f32, f32)> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&wide, fmt, max_w, 800.0)?;
            let mut m = Default::default();
            layout.GetMetrics(&mut m)?;
            Ok((
                layout,
                m.widthIncludingTrailingWhitespace.ceil().max(1.0),
                m.height.ceil().max(1.0),
            ))
        }
    }

    fn render(&self, hwnd: HWND, state: &SharedState) -> WinResult<HitTargets> {
        let scale = self.dpi.get() / 96.0;
        let max_text_w = MAX_POPUP_W_DIP - PAD_X_DIP * 2.0;

        let (head_text, ipa_text, body_text, examples, has_save) = match &state.content {
            PopupContent::Hidden => {
                return Ok(HitTargets::default());
            }
            PopupContent::Loading(w) => (
                w.clone(),
                String::new(),
                LOADING_TEXT.to_string(),
                Vec::new(),
                false,
            ),
            PopupContent::Error { text, message } => (
                text.clone().unwrap_or_else(|| APP_LABEL.to_string()),
                String::new(),
                message.clone(),
                Vec::new(),
                false,
            ),
            PopupContent::Result(r) if r.is_sentence_result() => (
                r.headword.clone(),
                r.ipa.clone().unwrap_or_default(),
                r.meaning.clone(),
                Vec::new(),
                !r.headword.is_empty(),
            ),
            PopupContent::Result(r) => {
                // A translated context sentence waits behind its own button.
                let body = if r.meaning.is_empty() {
                    r.sentence_translation.clone().unwrap_or_default()
                } else if let Some(tr) = &r.sentence_translation
                    && r.context_sentence.is_none()
                {
                    if !tr.is_empty() && tr != &r.meaning {
                        format!("{}\n→ {tr}", r.meaning)
                    } else {
                        r.meaning.clone()
                    }
                } else {
                    r.meaning.clone()
                };
                (
                    r.headword.clone(),
                    r.ipa.clone().unwrap_or_default(),
                    body,
                    r.examples.clone(),
                    true,
                )
            }
        };

        // A selected sentence and its translation sit above the word block.
        let sentence = match &state.content {
            PopupContent::Result(r) if r.is_sentence_result() => Some((
                r.source_sentence.clone().unwrap_or_default(),
                r.sentence_translation.clone().unwrap_or_default(),
                true,
            )),
            PopupContent::Loading(w) if is_sentence(w) => {
                Some((w.clone(), LOADING_TEXT.to_string(), false))
            }
            _ => None,
        };
        let has_word = sentence.is_none() || has_save;

        let context = match &state.content {
            PopupContent::Result(r) => context_block(r),
            _ => None,
        };
        let has_context_btn = context.is_some();
        let has_example_btn = !examples.is_empty();
        let has_speak_btn = has_save;
        // Meanings with a save button each take the place of the header's one.
        let senses: &[String] = match &state.content {
            PopupContent::Result(r) => r.pickable_senses(),
            _ => &[],
        };
        let by_sense = !senses.is_empty();
        let save_state = SaveState::of(state.saved.contains(&true), &state.other_meanings);
        // An unsaved word that keeps coming back is a hint to save it.
        let often = save_state == SaveState::Unsaved && state.lookup_count >= 3;
        // The text beside the icon.
        let save_text = match save_state {
            SaveState::NewMeaning if !by_sense => NEW_MEANING_LABEL.to_string(),
            _ if often => format!("×{}", state.lookup_count),
            _ => String::new(),
        };
        let ex_label = "Ví dụ";

        let save_btn_w = if !has_save || (by_sense && save_text.is_empty()) {
            0.0
        } else if save_text.is_empty() {
            ICON_BTN_W_DIP
        } else {
            let (_, w, _) = self.layout_text(&save_text, &self.btn_fmt, 140.0)?;
            if by_sense {
                w
            } else if save_state == SaveState::NewMeaning {
                w + BTN_PAD_X_DIP * 2.0
            } else {
                ICON_BTN_W_DIP + w + BTN_PAD_X_DIP
            }
        };
        let ex_btn_w = if has_example_btn {
            let (_, w, _) = self.layout_text(ex_label, &self.btn_fmt, 120.0)?;
            w + BTN_PAD_X_DIP * 2.0
        } else {
            0.0
        };
        let context_btn_w = if has_context_btn {
            let (_, w, _) = self.layout_text(CONTEXT_LABEL, &self.btn_fmt, 120.0)?;
            w + BTN_PAD_X_DIP * 2.0
        } else {
            0.0
        };
        let speak_btn_w = if has_speak_btn { ICON_BTN_W_DIP } else { 0.0 };

        let has_header_save = save_btn_w > 0.0;
        let btn_count = [
            has_header_save,
            has_example_btn,
            has_context_btn,
            has_speak_btn,
        ]
        .into_iter()
        .filter(|b| *b)
        .count();
        let btns_total_w = save_btn_w
            + ex_btn_w
            + context_btn_w
            + speak_btn_w
            + if btn_count > 1 {
                BTN_GAP_DIP * ((btn_count - 1) as f32)
            } else {
                0.0
            };

        let loading = matches!(state.content, PopupContent::Loading(_));
        let (head_fmt, line_fmt, body_fmt) = if loading {
            (
                &self.pending_head_fmt,
                &self.pending_line_fmt,
                &self.pending_fmt,
            )
        } else {
            (&self.head_fmt, &self.line_fmt, &self.body_fmt)
        };

        let app_label = matches!(state.content, PopupContent::Error { text: None, .. });
        let head_fmt = if app_label { &self.label_fmt } else { head_fmt };

        let head_max_w = (max_text_w - btns_total_w - 10.0).max(80.0);
        let (head_layout, head_w, head_h) = self.layout_text(&head_text, head_fmt, head_max_w)?;
        if app_label {
            let all = DWRITE_TEXT_RANGE {
                startPosition: 0,
                length: APP_LABEL.len() as u32,
            };
            unsafe {
                head_layout
                    .cast::<IDWriteTextLayout1>()?
                    .SetCharacterSpacing(0.0, APP_LABEL_SPACING_DIP, 0.0, all)?;
            }
        }

        let ipa_avail = (head_max_w - head_w - 6.0).max(0.0);
        let ipa_layout = if !ipa_text.is_empty() && ipa_avail > 40.0 {
            let (l, w, h) = self.layout_text(&ipa_text, &self.ipa_fmt, ipa_avail)?;
            Some((l, w, h))
        } else {
            None
        };

        let top_row_w = head_w
            + ipa_layout.as_ref().map(|(_, w, _)| 6.0 + w).unwrap_or(0.0)
            + if btns_total_w > 0.0 {
                10.0 + btns_total_w
            } else {
                0.0
            };
        let top_row_h = head_h.max(BTN_H_DIP);

        let (body_layout, mut body_w, mut body_full_h) =
            self.layout_text(&body_text, body_fmt, max_text_w)?;
        let mut rows = Vec::new();
        if by_sense {
            let text_max_w = max_text_w - ICON_BTN_W_DIP - SENSE_BTN_GAP_DIP;
            (body_w, body_full_h) = (0.0, 0.0);
            for sense in senses {
                let (layout, w, h) = self.layout_text(sense, body_fmt, text_max_w)?;
                if !rows.is_empty() {
                    body_full_h += SENSE_ROW_GAP_DIP;
                }
                let row_h = h.max(BTN_H_DIP);
                rows.push((layout, body_full_h, row_h));
                body_full_h += row_h;
                body_w = body_w.max(w + SENSE_BTN_GAP_DIP + ICON_BTN_W_DIP);
            }
        }

        let mut upper = None;
        let mut word_top = PAD_Y_DIP;
        if let Some((source, translation, speakable)) = &sentence {
            let line_btn_w = if *speakable { ICON_BTN_W_DIP } else { 0.0 };
            let (line, _, _) = self.layout_text(source, line_fmt, max_text_w - line_btn_w - 6.0)?;
            let (layout, _, full_h) = self.layout_text(translation, body_fmt, max_text_w)?;
            let visible_h = full_h.min(SCROLL_MAX_H_DIP);
            let line_btn = speakable.then_some(RectF {
                left: PAD_X_DIP + max_text_w - line_btn_w,
                top: PAD_Y_DIP,
                right: PAD_X_DIP + max_text_w,
                bottom: PAD_Y_DIP + BTN_H_DIP,
            });
            word_top += BTN_H_DIP + 5.0 + visible_h + if has_word { 14.0 } else { 0.0 };
            upper = Some((line, layout, full_h, visible_h, line_btn));
        }
        // The translation scrolls under a sentence, the body otherwise.
        let body_h = match sentence {
            Some(_) => body_full_h,
            None => body_full_h.min(SCROLL_MAX_H_DIP),
        };
        let max_scroll = match &upper {
            Some((_, _, full_h, visible_h, _)) => full_h - visible_h,
            None => body_full_h - body_h,
        };
        let scroll = state.scroll.clamp(0.0, max_scroll);

        let mut ex_layouts = Vec::new();
        let mut ex_block_h = 0.0f32;
        let mut ex_max_w = 0.0f32;
        // Lines under the body, the bright ones in the body colour.
        let mut extra = Vec::new();
        // The saved meanings have a divider of their own, above the rest.
        let saved_layout = match saved_line(&state.other_meanings) {
            Some(line) if has_save => {
                let (l, w, h) = self.layout_text(&line, &self.example_fmt, max_text_w)?;
                ex_max_w = ex_max_w.max(w);
                Some((l, h))
            }
            _ => None,
        };
        let saved_block_h = saved_layout.as_ref().map_or(0.0, |(_, h)| 12.0 + h + 3.0);
        if state.show_context
            && let Some((sentence, translation)) = context
        {
            extra.push((sentence.to_string(), &self.example_fmt, false));
            extra.push((translation.to_string(), &self.body_fmt, true));
        }
        if state.show_examples {
            for ex in examples.iter().take(2) {
                extra.push((format!("• {ex}"), &self.example_fmt, false));
            }
        }
        if !extra.is_empty() {
            ex_block_h = 12.0; // gap + divider
            for (line, fmt, bright) in extra {
                let (l, w, h) = self.layout_text(&line, fmt, max_text_w)?;
                ex_max_w = ex_max_w.max(w);
                ex_block_h += h + 3.0;
                ex_layouts.push((l, h, bright));
            }
        }

        let failed = match save_error_line(state.save_error) {
            Some(line) if has_save => {
                Some(self.layout_text(line, &self.example_fmt, max_text_w)?)
            }
            _ => None,
        };
        // gap + divider, text
        let failed_block_h = failed.as_ref().map_or(0.0, |(_, _, h)| 12.0 + h);
        let failed_w = failed.as_ref().map_or(0.0, |(_, w, _)| *w);

        let note = match state.missing_voice {
            Some(lang) if has_save || sentence.is_some() => {
                let name = match lang {
                    MissingVoice::English => "Anh",
                    MissingVoice::Chinese => "Trung",
                };
                let text = format!("Chưa có giọng tiếng {name} trên máy này.");
                let (layout, w, h) = self.layout_text(&text, &self.example_fmt, max_text_w)?;
                let (_, label_w, _) =
                    self.layout_text(VOICE_SETTINGS_LABEL, &self.btn_fmt, max_text_w)?;
                Some((layout, w, h, label_w + BTN_PAD_X_DIP * 2.0))
            }
            _ => None,
        };
        // gap + divider, text, gap, button
        let note_block_h = note
            .as_ref()
            .map_or(0.0, |(_, _, h, _)| 12.0 + h + 6.0 + BTN_H_DIP);
        let note_w = note.as_ref().map_or(0.0, |(_, w, _, b)| w.max(*b));

        let content_w = if sentence.is_some() {
            max_text_w
        } else {
            top_row_w
                .max(body_w)
                .max(ex_max_w)
                .max(note_w)
                .max(failed_w)
                .clamp(MIN_POPUP_W_DIP - PAD_X_DIP * 2.0, max_text_w)
        };
        let popup_w_dip = content_w + PAD_X_DIP * 2.0;
        let word_h = if has_word {
            top_row_h + 5.0 + body_h
        } else {
            0.0
        };
        let popup_h_dip = word_top
            + word_h
            + saved_block_h
            + ex_block_h
            + failed_block_h
            + note_block_h
            + PAD_Y_DIP;
        let voice_settings_rect = note.as_ref().map(|(_, _, _, btn_w)| RectF {
            left: PAD_X_DIP,
            top: popup_h_dip - PAD_Y_DIP - BTN_H_DIP,
            right: PAD_X_DIP + btn_w,
            bottom: popup_h_dip - PAD_Y_DIP,
        });

        let width_px = (popup_w_dip * scale).ceil() as i32;
        let height_px = (popup_h_dip * scale).ceil() as i32;

        // Compute button hit rects in DIP coordinates.
        let mut right_cursor = popup_w_dip - PAD_X_DIP;
        let save_rect = if has_header_save {
            let r = RectF {
                left: right_cursor - save_btn_w,
                top: word_top,
                right: right_cursor,
                bottom: word_top + BTN_H_DIP,
            };
            right_cursor = r.left - BTN_GAP_DIP;
            Some(r)
        } else {
            None
        };
        let ex_rect = if has_example_btn {
            let r = RectF {
                left: right_cursor - ex_btn_w,
                top: word_top,
                right: right_cursor,
                bottom: word_top + BTN_H_DIP,
            };
            right_cursor = r.left - BTN_GAP_DIP;
            Some(r)
        } else {
            None
        };
        let context_rect = if has_context_btn {
            let r = RectF {
                left: right_cursor - context_btn_w,
                top: word_top,
                right: right_cursor,
                bottom: word_top + BTN_H_DIP,
            };
            right_cursor = r.left - BTN_GAP_DIP;
            Some(r)
        } else {
            None
        };
        let speak_rect = if has_speak_btn {
            Some(RectF {
                left: right_cursor - speak_btn_w,
                top: word_top,
                right: right_cursor,
                bottom: word_top + BTN_H_DIP,
            })
        } else {
            None
        };

        let mut sense_btns = Vec::new();
        unsafe {
            let hdc = CreateCompatibleDC(None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width_px,
                    biHeight: -height_px,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let hbm = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old = SelectObject(hdc, hbm.into());

            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: width_px,
                bottom: height_px,
            };
            self.target.BindDC(hdc, &bind_rect)?;
            self.target.BeginDraw();
            self.target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // Monochrome charcoal pill background + subtle 1px border.
            let bg_brush = self
                .target
                .CreateSolidColorBrush(&rgba(18, 19, 22, 0.94), None)?;
            let border_brush = self
                .target
                .CreateSolidColorBrush(&rgba(255, 255, 255, 0.12), None)?;
            let pill = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: popup_w_dip - 0.5,
                    bottom: popup_h_dip - 0.5,
                },
                radiusX: CORNER_RADIUS_DIP,
                radiusY: CORNER_RADIUS_DIP,
            };
            self.target.FillRoundedRectangle(&pill, &bg_brush);
            self.target
                .DrawRoundedRectangle(&pill, &border_brush, 1.0, None);

            // Headword + IPA.
            let (head_color, line_color, body_color) = if loading {
                let warm = rgba(212, 166, 106, 1.0);
                (warm, warm, rgba(139, 138, 134, 1.0))
            } else {
                (
                    rgba(247, 245, 240, 1.0),
                    rgba(139, 138, 134, 1.0),
                    rgba(230, 228, 222, 1.0),
                )
            };
            let head_color = if app_label {
                rgba(139, 138, 134, 1.0)
            } else {
                head_color
            };
            let head_brush = self.target.CreateSolidColorBrush(&head_color, None)?;
            if has_word {
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: word_top + 1.0,
                    },
                    &head_layout,
                    &head_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            if let Some((ipa_l, _, _)) = &ipa_layout {
                let ipa_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(139, 138, 134, 1.0), None)?;
                if contains_cjk(&head_text) {
                    // Apply per-syllable tone colors in UTF-16 ranges for Chinese pinyin.
                    let mut utf16_pos: u32 = 0;
                    let mut iter = ipa_text.char_indices().peekable();
                    while let Some((start_b, ch)) = iter.next() {
                        if ch.is_whitespace() || ch == '·' {
                            utf16_pos += ch.len_utf16() as u32;
                            continue;
                        }
                        let mut end_b = start_b + ch.len_utf8();
                        let mut tok_u16 = ch.len_utf16() as u32;
                        while let Some(&(nb, nc)) = iter.peek() {
                            if nc.is_whitespace() || nc == '·' {
                                break;
                            }
                            end_b = nb + nc.len_utf8();
                            tok_u16 += nc.len_utf16() as u32;
                            iter.next();
                        }
                        let token = &ipa_text[start_b..end_b];
                        let (r, g, b) = tone_rgb(detect_tone_from_marked(token));
                        if let Ok(brush) =
                            self.target.CreateSolidColorBrush(&rgba(r, g, b, 1.0), None)
                        {
                            let range = DWRITE_TEXT_RANGE {
                                startPosition: utf16_pos,
                                length: tok_u16,
                            };
                            let _ = ipa_l.SetDrawingEffect(&brush, range);
                        }
                        utf16_pos += tok_u16;
                    }
                }
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP + head_w + 6.0,
                        y: word_top + 4.0,
                    },
                    ipa_l,
                    &ipa_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Buttons ("Nghe", "Ví dụ", and "+ Lưu").
            if let Some(r) = speak_rect {
                self.draw_button(
                    r,
                    ICON_SPEAK,
                    &self.icon_fmt,
                    rgba(255, 255, 255, 0.05),
                    rgba(196, 194, 188, 1.0),
                )?;
            }
            if let Some(r) = ex_rect {
                let (bg_c, fg_c) = if state.show_examples {
                    (rgba(232, 230, 223, 0.14), rgba(242, 240, 234, 1.0))
                } else {
                    (rgba(255, 255, 255, 0.05), rgba(196, 194, 188, 1.0))
                };
                self.draw_button(r, ex_label, &self.btn_fmt, bg_c, fg_c)?;
            }
            if let Some(r) = context_rect {
                let (bg_c, fg_c) = if state.show_context {
                    (rgba(232, 230, 223, 0.14), rgba(242, 240, 234, 1.0))
                } else {
                    (rgba(255, 255, 255, 0.05), rgba(196, 194, 188, 1.0))
                };
                self.draw_button(r, CONTEXT_LABEL, &self.btn_fmt, bg_c, fg_c)?;
            }
            if let Some(r) = save_rect
                && by_sense
            {
                self.draw_button(
                    r,
                    &save_text,
                    &self.btn_fmt,
                    rgba(0, 0, 0, 0.0),
                    rgba(212, 166, 106, 1.0),
                )?;
            } else if let Some(r) = save_rect {
                let (bg_c, fg_c) = if save_state == SaveState::Saved {
                    (rgba(110, 231, 135, 0.18), rgba(110, 231, 135, 1.0))
                } else if save_state == SaveState::NewMeaning || often {
                    (rgba(212, 166, 106, 0.16), rgba(212, 166, 106, 1.0))
                } else {
                    (rgba(255, 255, 255, 0.05), rgba(196, 194, 188, 1.0))
                };
                let icon = if save_state == SaveState::Saved {
                    ICON_SAVED
                } else {
                    ICON_SAVE
                };
                if save_state == SaveState::NewMeaning {
                    self.draw_button(r, &save_text, &self.btn_fmt, bg_c, fg_c)?;
                } else if save_text.is_empty() {
                    self.draw_button(r, icon, &self.save_icon_fmt, bg_c, fg_c)?;
                } else {
                    self.draw_button(r, "", &self.btn_fmt, bg_c, fg_c)?;
                    let split = r.left + ICON_BTN_W_DIP - 4.0;
                    let clear = rgba(0, 0, 0, 0.0);
                    let icon_r = RectF { right: split, ..r };
                    self.draw_button(icon_r, icon, &self.save_icon_fmt, clear, fg_c)?;
                    let count_r = RectF { left: split, ..r };
                    self.draw_button(count_r, &save_text, &self.btn_fmt, clear, fg_c)?;
                }
            }

            // Meaning body.
            let body_brush = self.target.CreateSolidColorBrush(&body_color, None)?;
            if loading {
                let hidden = self.hidden_dots.get();
                let clear = self
                    .target
                    .CreateSolidColorBrush(&rgba(0, 0, 0, 0.0), None)?;
                let range = DWRITE_TEXT_RANGE {
                    startPosition: LOADING_TEXT.encode_utf16().count() as u32 - hidden,
                    length: hidden,
                };
                match &upper {
                    Some((_, layout, ..)) => layout.SetDrawingEffect(&clear, range)?,
                    None => body_layout.SetDrawingEffect(&clear, range)?,
                }
            }
            let body_y = word_top + top_row_h + 5.0;
            if let Some((line, translation, _, visible_h, line_btn)) = &upper {
                let line_brush = self.target.CreateSolidColorBrush(&line_color, None)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: PAD_Y_DIP + 2.0,
                    },
                    line,
                    &line_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                if let Some(r) = line_btn {
                    self.draw_button(
                        *r,
                        ICON_SPEAK,
                        &self.icon_fmt,
                        rgba(255, 255, 255, 0.05),
                        rgba(196, 194, 188, 1.0),
                    )?;
                }
                let top = PAD_Y_DIP + BTN_H_DIP + 5.0;
                self.draw_scrolled(
                    translation,
                    &body_brush,
                    popup_w_dip,
                    top,
                    *visible_h,
                    scroll,
                    max_scroll,
                )?;
                if has_word {
                    let div_y = word_top - 7.0;
                    let div_brush = self
                        .target
                        .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
                    self.target.DrawLine(
                        Vector2 {
                            x: PAD_X_DIP,
                            y: div_y,
                        },
                        Vector2 {
                            x: popup_w_dip - PAD_X_DIP,
                            y: div_y,
                        },
                        &div_brush,
                        1.0,
                        None,
                    );
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: PAD_X_DIP,
                            y: body_y,
                        },
                        &body_layout,
                        &body_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            } else if by_sense {
                let clip = D2D_RECT_F {
                    left: 0.0,
                    top: body_y,
                    right: popup_w_dip,
                    bottom: body_y + body_h,
                };
                self.target
                    .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                for (row, (layout, offset, row_h)) in rows.iter().enumerate() {
                    let top = body_y + offset - scroll;
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: PAD_X_DIP,
                            y: top + 1.0,
                        },
                        layout,
                        &body_brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                    let r = RectF {
                        left: popup_w_dip - PAD_X_DIP - ICON_BTN_W_DIP,
                        top,
                        right: popup_w_dip - PAD_X_DIP,
                        bottom: top + BTN_H_DIP,
                    };
                    let saved = state.saved.get(row) == Some(&true);
                    let (icon, bg_c, fg_c) = if saved {
                        (
                            ICON_SAVED,
                            rgba(110, 231, 135, 0.18),
                            rgba(110, 231, 135, 1.0),
                        )
                    } else if often {
                        (
                            ICON_SAVE,
                            rgba(212, 166, 106, 0.16),
                            rgba(212, 166, 106, 1.0),
                        )
                    } else {
                        (
                            ICON_SAVE,
                            rgba(255, 255, 255, 0.05),
                            rgba(196, 194, 188, 1.0),
                        )
                    };
                    self.draw_button(r, icon, &self.save_icon_fmt, bg_c, fg_c)?;
                    // A row scrolled out of the body cannot be clicked.
                    let middle = top + row_h.min(BTN_H_DIP) / 2.0;
                    if (body_y..body_y + body_h).contains(&middle) {
                        sense_btns.push((row, r));
                    }
                }
                self.target.PopAxisAlignedClip();
                self.draw_thumb(popup_w_dip, body_y, body_h, scroll, max_scroll)?;
            } else {
                self.draw_scrolled(
                    &body_layout,
                    &body_brush,
                    popup_w_dip,
                    body_y,
                    body_h,
                    scroll,
                    max_scroll,
                )?;
            }

            if let Some((l, _)) = &saved_layout {
                let div_y = body_y + body_h + 6.0;
                let div_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
                self.target.DrawLine(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: div_y,
                    },
                    Vector2 {
                        x: popup_w_dip - PAD_X_DIP,
                        y: div_y,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
                let label_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(139, 138, 134, 1.0), None)?;
                let meaning_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(149, 184, 156, 1.0), None)?;
                // The meanings stand out from the label. The length is past the end on purpose.
                let meanings = DWRITE_TEXT_RANGE {
                    startPosition: SAVED_PREFIX.encode_utf16().count() as u32,
                    length: u32::MAX / 2,
                };
                l.SetDrawingEffect(&meaning_brush, meanings)?;
                l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, meanings)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: div_y + 6.0,
                    },
                    l,
                    &label_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Optional context sentence and examples block.
            if !ex_layouts.is_empty() {
                let div_y = body_y + body_h + 6.0 + saved_block_h;
                let div_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
                self.target.DrawLine(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: div_y,
                    },
                    Vector2 {
                        x: popup_w_dip - PAD_X_DIP,
                        y: div_y,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
                let ex_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(163, 161, 155, 1.0), None)?;
                let mut cur_y = div_y + 6.0;
                for (l, h, bright) in &ex_layouts {
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: PAD_X_DIP,
                            y: cur_y,
                        },
                        l,
                        if *bright { &body_brush } else { &ex_brush },
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                    cur_y += h + 3.0;
                }
            }

            if let Some((layout, _, h)) = &failed {
                let top = popup_h_dip - PAD_Y_DIP - note_block_h - h;
                let div_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
                self.target.DrawLine(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: top - 6.0,
                    },
                    Vector2 {
                        x: popup_w_dip - PAD_X_DIP,
                        y: top - 6.0,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
                let failed_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(212, 166, 106, 1.0), None)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: top,
                    },
                    layout,
                    &failed_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            if let (Some((layout, _, h, _)), Some(r)) = (&note, voice_settings_rect) {
                let div_y = r.top - 6.0 - h - 6.0;
                let div_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
                self.target.DrawLine(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: div_y,
                    },
                    Vector2 {
                        x: popup_w_dip - PAD_X_DIP,
                        y: div_y,
                    },
                    &div_brush,
                    1.0,
                    None,
                );
                let note_brush = self
                    .target
                    .CreateSolidColorBrush(&rgba(212, 166, 106, 1.0), None)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: r.top - 6.0 - h,
                    },
                    layout,
                    &note_brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                self.draw_button(
                    r,
                    VOICE_SETTINGS_LABEL,
                    &self.btn_fmt,
                    rgba(212, 166, 106, 0.16),
                    rgba(212, 166, 106, 1.0),
                )?;
            }

            let _ = self.target.EndDraw(None, None);

            let work = monitor_work_area(state.anchor);
            let (pos_x, pos_y) = popup_origin(
                state.anchor,
                (width_px, height_px),
                (work.left, work.top, work.right, work.bottom),
            );
            let dst = POINT { x: pos_x, y: pos_y };
            let size = SIZE {
                cx: width_px,
                cy: height_px,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(hdc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );

            SelectObject(hdc, old);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc);
        }

        Ok(HitTargets {
            speak_btn: speak_rect,
            example_btn: ex_rect,
            context_btn: context_rect,
            save_btn: save_rect,
            voice_settings_btn: voice_settings_rect,
            speak_line_btn: upper.and_then(|(_, _, _, _, line_btn)| line_btn),
            sense_btns,
            max_scroll,
        })
    }

    /// Draws `layout` at `top`, clipped to `height`, with a thumb when it overflows.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_scrolled(
        &self,
        layout: &IDWriteTextLayout,
        brush: &ID2D1SolidColorBrush,
        popup_w: f32,
        top: f32,
        height: f32,
        scroll: f32,
        max_scroll: f32,
    ) -> WinResult<()> {
        let clip = D2D_RECT_F {
            left: 0.0,
            top,
            right: popup_w,
            bottom: top + height,
        };
        unsafe {
            self.target
                .PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
            self.target.DrawTextLayout(
                Vector2 {
                    x: PAD_X_DIP,
                    y: top - scroll,
                },
                layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.target.PopAxisAlignedClip();
            self.draw_thumb(popup_w, top, height, scroll, max_scroll)
        }
    }

    unsafe fn draw_thumb(
        &self,
        popup_w: f32,
        top: f32,
        height: f32,
        scroll: f32,
        max_scroll: f32,
    ) -> WinResult<()> {
        if max_scroll > 0.0 {
            let thumb_h = (height * height / (height + max_scroll)).max(16.0);
            let thumb_top = top + (height - thumb_h) * (scroll / max_scroll);
            let thumb = D2D_RECT_F {
                left: popup_w - 7.0,
                top: thumb_top,
                right: popup_w - 4.0,
                bottom: thumb_top + thumb_h,
            };
            let thumb_brush = unsafe {
                self.target
                    .CreateSolidColorBrush(&rgba(255, 255, 255, 0.25), None)
            }?;
            unsafe { self.target.FillRectangle(&thumb, &thumb_brush) };
        }
        Ok(())
    }

    unsafe fn draw_button(
        &self,
        r: RectF,
        label: &str,
        fmt: &IDWriteTextFormat,
        bg: D2D1_COLOR_F,
        fg: D2D1_COLOR_F,
    ) -> WinResult<()> {
        let bg_brush = unsafe { self.target.CreateSolidColorBrush(&bg, None) }?;
        let fg_brush = unsafe { self.target.CreateSolidColorBrush(&fg, None) }?;
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            },
            radiusX: 6.0,
            radiusY: 6.0,
        };
        unsafe { self.target.FillRoundedRectangle(&rr, &bg_brush) };
        let (layout, _, text_h) = self.layout_text(label, fmt, r.right - r.left)?;
        let ty = r.top + ((r.bottom - r.top) - text_h) / 2.0;
        unsafe {
            self.target.DrawTextLayout(
                Vector2 { x: r.left, y: ty },
                &layout,
                &fg_brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        Ok(())
    }
}

fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

fn monitor_work_area(anchor: PopupAnchor) -> RECT {
    unsafe {
        let hmon = match anchor {
            PopupAnchor::Cursor((x, y)) => {
                MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)
            }
            PopupAnchor::Selection(rect) => MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST),
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            return info.rcWork;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

fn run_overlay_loop(
    shared: Arc<Mutex<SharedState>>,
    on_save: Option<SaveCallback>,
    on_external_lookup: Option<ExternalLookupCallback>,
    tray_opts: Option<TrayOptions>,
    tx: mpsc::Sender<Result<isize, String>>,
) -> Result<(), String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = w!("SteepPassiveOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class_name,
            w!("steep"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW: {e}"))?;

        let dpi = (GetDpiForWindow(hwnd) as f32).max(96.0);
        let renderer = match Renderer::new(dpi) {
            Ok(r) => r,
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                let msg = format!("Direct2D init failed: {e}");
                let _ = tx.send(Err(msg.clone()));
                CoUninitialize();
                return Err(msg);
            }
        };

        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let tray_tip = tray_opts.as_ref().map(TrayOptions::tooltip);
        let boxed = Box::new(WindowState {
            shared,
            on_save,
            on_external_lookup,
            tray: tray_opts,
            taskbar_created,
            renderer,
            hits: RefCell::new(HitTargets::default()),
            visible: Cell::new(false),
            lbutton_was_down: Cell::new(false),
            ticks: Cell::new(0),
        });
        let raw_state = Box::into_raw(boxed);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_state as isize);

        if let Some(tip) = tray_tip {
            tray::add(hwnd, &tip);
            let _ = SetTimer(Some(hwnd), TIMER_TRAY, TRAY_REFRESH_MS, None);
        }

        let _ = tx.send(Ok(hwnd.0 as isize));

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Box::from_raw(raw_state);
        CoUninitialize();
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const WindowState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &*ptr };

    if st.taskbar_created != 0 && msg == st.taskbar_created {
        if let Some(opts) = &st.tray {
            tray::add(hwnd, &opts.tooltip());
        }
        return LRESULT(0);
    }

    match msg {
        WM_TRAY => {
            if let Some(opts) = &st.tray {
                let ev = (lparam.0 & 0xFFFF) as u32;
                match ev {
                    WM_LBUTTONDBLCLK => {
                        let cb = Arc::clone(&opts.on_action);
                        thread::spawn(move || cb(TrayAction::Review));
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let is_off = opts.offline_flag.load(Ordering::Relaxed);
                        if let Some(action) = tray::show_menu(hwnd, is_off, (opts.due)()) {
                            match action {
                                TrayAction::ToggleOffline => {
                                    let now_off = !is_off;
                                    opts.offline_flag.store(now_off, Ordering::Relaxed);
                                    tray::set_tip(hwnd, &opts.tooltip());
                                }
                                TrayAction::Quit => {
                                    tray::remove(hwnd);
                                }
                                TrayAction::Review
                                | TrayAction::OpenConfig
                                | TrayAction::OpenDicts
                                | TrayAction::ToggleAutostart
                                | TrayAction::DownloadDicts
                                | TrayAction::Welcome
                                | TrayAction::Words => {}
                            }
                            let cb = Arc::clone(&opts.on_action);
                            thread::spawn(move || cb(action));
                        }
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_APP_UPDATE => {
            redraw_from_shared(hwnd, st);
            LRESULT(0)
        }
        WM_COPYDATA => {
            // Per Microsoft WM_COPYDATA docs: copy payload immediately and process asynchronously.
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if cds.lpData.is_null() || cds.cbData == 0 || (cds.cbData as usize) > MAX_IPC_BYTES {
                return LRESULT(0);
            }
            let bytes =
                unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            let Some(req) = decode_copydata_payload(cds.dwData, bytes) else {
                return LRESULT(0);
            };
            if let Some(cb) = st.on_external_lookup.as_ref() {
                let cb = Arc::clone(cb);
                thread::spawn(move || cb(req));
                return LRESULT(1);
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            if new_dpi >= 96.0 {
                st.renderer.set_dpi(new_dpi);
                redraw_from_shared(hwnd, st);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let scale = st.renderer.dpi.get() / 96.0;
            let x = x_px / scale;
            let y = y_px / scale;

            let hits = st.hits.borrow();
            let mut changed = false;
            let mut save_event: Option<(u64, usize, LookupResult, bool)> = None;
            let mut speak_word: Option<String> = None;
            let mut open_voice_settings = false;
            if let Some(r) = hits.speak_btn
                && r.contains(x, y)
                && let Ok(s) = st.shared.lock()
            {
                if let PopupContent::Result(res) = &s.content {
                    speak_word = Some(res.headword.clone());
                }
            } else if let Some(r) = hits.example_btn
                && r.contains(x, y)
                && let Ok(mut s) = st.shared.lock()
            {
                s.show_examples = !s.show_examples;
                changed = true;
            } else if let Some(r) = hits.context_btn
                && r.contains(x, y)
                && let Ok(mut s) = st.shared.lock()
            {
                s.show_context = !s.show_context;
                changed = true;
            } else if let Some(r) = hits.save_btn
                && r.contains(x, y)
                && let Ok(mut s) = st.shared.lock()
            {
                save_event = s
                    .toggle_save(0)
                    .map(|(res, saved)| (s.request, 0, res, saved));
                changed = save_event.is_some();
            } else if let Some(&(row, _)) = hits.sense_btns.iter().find(|(_, r)| r.contains(x, y))
                && let Ok(mut s) = st.shared.lock()
            {
                save_event = s
                    .toggle_save(row)
                    .map(|(res, saved)| (s.request, row, res, saved));
                changed = save_event.is_some();
            } else if let Some(r) = hits.voice_settings_btn
                && r.contains(x, y)
            {
                open_voice_settings = true;
            } else if let Some(r) = hits.speak_line_btn
                && r.contains(x, y)
                && let Ok(s) = st.shared.lock()
                && let PopupContent::Result(res) = &s.content
            {
                speak_word = res.source_sentence.as_deref().map(whole_sentence);
            }
            drop(hits);

            if let Some(word) = speak_word {
                let missing = speak_async(&word).err();
                if let Ok(mut s) = st.shared.lock() {
                    changed |= s.missing_voice != missing;
                    s.missing_voice = missing;
                }
            }
            if open_voice_settings {
                unsafe {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        w!("ms-settings:speech"),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    );
                }
                // The popup is topmost and would cover Settings.
                if let Ok(mut s) = st.shared.lock() {
                    s.content = PopupContent::Hidden;
                }
                changed = true;
            }
            if changed {
                redraw_from_shared(hwnd, st);
            }
            if let Some((id, row, res, saved)) = save_event {
                let cb = st.on_save.clone();
                let shared = Arc::clone(&st.shared);
                let hwnd_raw = hwnd.0 as isize;
                thread::spawn(move || {
                    let ok = cb.is_none_or(|cb| cb(res, saved).is_ok());
                    if shared
                        .lock()
                        .is_ok_and(|mut s| s.finish_save(id, row, saved, ok))
                    {
                        post_update(hwnd_raw);
                    }
                });
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let mut window = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut window) }.is_ok() {
                let (x, y) = cursor_pos();
                let scale = st.renderer.dpi.get() / 96.0;
                if st.hits.borrow().over_button(
                    (x - window.left) as f32 / scale,
                    (y - window.top) as f32 / scale,
                ) {
                    unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
                    return LRESULT(1);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEWHEEL => {
            let notches = ((wparam.0 >> 16) as u16 as i16) as f32 / 120.0;
            let max_scroll = st.hits.borrow().max_scroll;
            let mut changed = false;
            if let Ok(mut s) = st.shared.lock() {
                let next = (s.scroll - notches * SCROLL_STEP_DIP).clamp(0.0, max_scroll);
                changed = next != s.scroll;
                s.scroll = next;
            }
            if changed {
                redraw_from_shared(hwnd, st);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_TRAY => {
            if let Some(opts) = &st.tray {
                tray::set_tip(hwnd, &opts.tooltip());
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_DISMISS => {
            if st.visible.get() {
                let esc_down =
                    (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0;
                let lbtn_down =
                    (unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } as u16 & 0x8000) != 0;
                let clicked_outside = if lbtn_down && !st.lbutton_was_down.get() {
                    let (cx, cy) = cursor_pos();
                    let mut wr = RECT::default();
                    unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok()
                        && (cx < wr.left || cx > wr.right || cy < wr.top || cy > wr.bottom)
                } else {
                    false
                };
                st.lbutton_was_down.set(lbtn_down);

                if esc_down || clicked_outside {
                    if let Ok(mut s) = st.shared.lock() {
                        s.content = PopupContent::Hidden;
                    }
                    hide_window(hwnd, st);
                } else if st
                    .shared
                    .lock()
                    .is_ok_and(|s| matches!(s.content, PopupContent::Loading(_)))
                {
                    let ticks = st.ticks.get().wrapping_add(1);
                    st.ticks.set(ticks);
                    if ticks.is_multiple_of(TICKS_PER_DOT) {
                        // One, two, three dots, then again.
                        let shown = ticks / TICKS_PER_DOT % 3 + 1;
                        st.renderer.hidden_dots.set(3 - shown);
                        redraw_from_shared(hwnd, st);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            if st.tray.is_some() {
                tray::remove(hwnd);
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn redraw_from_shared(hwnd: HWND, st: &WindowState) {
    let snapshot = match st.shared.lock() {
        Ok(s) => SharedState {
            content: s.content.clone(),
            anchor: s.anchor,
            show_examples: s.show_examples,
            show_context: s.show_context,
            missing_voice: s.missing_voice,
            saved: s.saved.clone(),
            saving: s.saving.clone(),
            save_error: s.save_error,
            other_meanings: s.other_meanings.clone(),
            lookup_count: s.lookup_count,
            request: s.request,
            scroll: s.scroll,
        },
        Err(_) => return,
    };

    if matches!(snapshot.content, PopupContent::Hidden) {
        hide_window(hwnd, st);
        return;
    }

    if let Ok(hits) = st.renderer.render(hwnd, &snapshot) {
        *st.hits.borrow_mut() = hits;
        if !st.visible.get() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = SetTimer(Some(hwnd), TIMER_DISMISS, DISMISS_POLL_MS, None);
            }
            st.visible.set(true);
            st.lbutton_was_down.set(false);
        }
    }
}

fn hide_window(hwnd: HWND, st: &WindowState) {
    if st.visible.get() {
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_DISMISS);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        st.visible.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_answers_for_closed_or_replaced_lookups() {
        let mut state = SharedState::hidden();
        let first = state.begin("slow", PopupAnchor::Cursor((0, 0)));
        assert!(state.accepts(first));

        let second = state.begin("fast", PopupAnchor::Cursor((0, 0)));
        assert!(!state.accepts(first));
        assert!(state.accepts(second));

        state.content = PopupContent::Hidden;
        assert!(!state.accepts(second));
    }

    #[test]
    fn an_error_is_titled_with_the_selected_text() {
        let title = |selected: &str| {
            let mut state = SharedState::hidden();
            state.begin(selected, PopupAnchor::Cursor((0, 0)));
            state.fail("message");
            match state.content {
                PopupContent::Error { text, .. } => text,
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(title("steepa").as_deref(), Some("steepa"));
        assert_eq!(
            title(&"đ".repeat(500)),
            Some(format!("{}…", "đ".repeat(40)))
        );
        // Nothing was captured, so there is no text to show.
        assert_eq!(title(""), None);
    }

    #[test]
    fn each_meaning_is_saved_and_removed_on_its_own() {
        let mut state = SharedState::hidden();
        state.content = PopupContent::Result(LookupResult {
            headword: "run".into(),
            meaning: "chạy; điều hành".into(),
            ipa: None,
            examples: Vec::new(),
            sentence_translation: None,
            kind: None,
            source_sentence: None,
            context_sentence: None,
            senses: vec!["chạy".into(), "điều hành".into()],
        });
        state.saved = vec![false, false];

        let (res, saved) = state.toggle_save(1).unwrap();
        assert_eq!((res.meaning.as_str(), saved), ("điều hành", true));
        assert_eq!(state.saved, [false, true]);
        state.finish_save(state.request, 1, true, true);
        let (res, saved) = state.toggle_save(1).unwrap();
        assert_eq!((res.meaning.as_str(), saved), ("điều hành", false));
        assert_eq!(state.toggle_save(2), None);
    }

    fn shown_run() -> (SharedState, u64) {
        let mut state = SharedState::hidden();
        let id = state.begin("run", PopupAnchor::Cursor((0, 0)));
        state.content = PopupContent::Result(LookupResult {
            headword: "run".into(),
            meaning: "chạy; điều hành".into(),
            ipa: None,
            examples: Vec::new(),
            sentence_translation: None,
            kind: None,
            source_sentence: None,
            context_sentence: None,
            senses: vec!["chạy".into(), "điều hành".into()],
        });
        state.saved = vec![false, true];
        (state, id)
    }

    #[test]
    fn a_refused_write_puts_the_button_back_and_says_so() {
        let (mut state, id) = shown_run();
        state.toggle_save(0).unwrap();
        state.finish_save(id, 0, true, false);
        assert_eq!(state.saved, [false, true]);
        assert_eq!(save_error_line(state.save_error), Some(SAVE_FAILED));

        // Trying again clears the message, and a good write keeps the mark.
        state.toggle_save(0).unwrap();
        assert_eq!(state.save_error, None);
        state.finish_save(id, 0, true, true);
        assert_eq!(state.saved, [true, true]);
        assert_eq!(save_error_line(state.save_error), None);

        state.toggle_save(1).unwrap();
        state.finish_save(id, 1, false, false);
        assert_eq!(state.saved, [true, true]);
        assert_eq!(save_error_line(state.save_error), Some(REMOVE_FAILED));
    }

    #[test]
    fn a_button_waits_for_its_write() {
        let (mut state, id) = shown_run();
        state.toggle_save(0).unwrap();
        assert_eq!(state.toggle_save(0), None);
        assert_eq!(state.saved, [true, true]);
        // Another meaning has a write of its own.
        assert!(state.toggle_save(1).is_some());
        state.finish_save(id, 0, true, true);
        assert!(state.toggle_save(0).is_some());
    }

    #[test]
    fn a_late_write_leaves_a_newer_lookup_alone() {
        let (mut state, id) = shown_run();
        state.toggle_save(0).unwrap();
        state.begin("walk", PopupAnchor::Cursor((0, 0)));
        state.saved = vec![false];
        assert!(!state.finish_save(id, 0, true, false));
        assert_eq!(state.saved, [false]);
        assert_eq!(state.save_error, None);
    }

    #[test]
    fn save_button_and_line_follow_the_saved_meanings() {
        let others = ["chạy".to_string(), "điều hành".to_string()];
        assert_eq!(SaveState::of(false, &[]), SaveState::Unsaved);
        assert_eq!(SaveState::of(false, &others), SaveState::NewMeaning);
        assert_eq!(SaveState::of(true, &others), SaveState::Saved);
        assert_eq!(SaveState::of(true, &[]), SaveState::Saved);
        assert_eq!(saved_line(&[]), None);
        assert_eq!(
            saved_line(&others).as_deref(),
            Some("Đã lưu: chạy; điều hành")
        );
    }

    #[test]
    fn only_buttons_count_as_clickable() {
        let button = RectF {
            left: 10.0,
            top: 10.0,
            right: 30.0,
            bottom: 30.0,
        };
        let hits = HitTargets {
            speak_line_btn: Some(button),
            ..Default::default()
        };
        assert!(hits.over_button(20.0, 20.0));
        assert!(!hits.over_button(50.0, 20.0));
        assert!(!HitTargets::default().over_button(20.0, 20.0));
    }

    #[test]
    fn clamps_popup_inside_monitor_and_flips_above_near_bottom() {
        let work = (0, 0, 1920, 1040);
        // Normal case: below and right of cursor
        let (x, y) = clamp_popup_origin((300, 300), (320, 100), work);
        assert_eq!((x, y), (312, 318));

        // Near bottom edge: flips above cursor
        let (x2, y2) = clamp_popup_origin((300, 990), (320, 100), work);
        assert_eq!(x2, 312);
        assert!(y2 < 990);

        // Near right edge: clamped within screen margin
        let (x3, _) = clamp_popup_origin((1850, 300), (320, 100), work);
        assert_eq!(x3, 1920 - 320 - SCREEN_MARGIN);
    }

    #[test]
    fn places_lookup_below_selected_text_when_the_pointer_is_far_away() {
        let selection = RECT {
            left: 300,
            top: 260,
            right: 500,
            bottom: 310,
        };
        let origin = popup_origin(
            PopupAnchor::Selection(selection),
            (320, 100),
            (0, 0, 1920, 1040),
        );
        assert_eq!(origin, (selection.left, selection.bottom + 8));
    }

    #[test]
    fn places_lookup_above_selected_text_when_it_would_overflow_the_monitor() {
        let selection = RECT {
            left: -210,
            top: 980,
            right: -60,
            bottom: 1014,
        };
        let origin = popup_origin(
            PopupAnchor::Selection(selection),
            (320, 100),
            (-1920, 0, 0, 1040),
        );
        assert_eq!(origin, (-330, 872));
    }

    #[test]
    fn rect_hit_test_works_on_boundaries() {
        let r = RectF {
            left: 10.0,
            top: 20.0,
            right: 50.0,
            bottom: 40.0,
        };
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(30.0, 30.0));
        assert!(!r.contains(9.9, 30.0));
        assert!(!r.contains(30.0, 40.1));
    }

    #[test]
    fn validates_and_decodes_copydata_payload() {
        assert_eq!(
            decode_copydata_payload(COPYDATA_LOOKUP_MAGIC, b"  ubiquitous \n"),
            Some(ExternalLookupRequest {
                text: "ubiquitous".into(),
                offline_only: false,
            })
        );
        assert_eq!(
            decode_copydata_payload(COPYDATA_LOOKUP_OFFLINE_MAGIC, b"  ubiquitous \n"),
            Some(ExternalLookupRequest {
                text: "ubiquitous".into(),
                offline_only: true,
            })
        );
        assert_eq!(decode_copydata_payload(0x1234, b"ubiquitous"), None);
        assert_eq!(decode_copydata_payload(COPYDATA_LOOKUP_MAGIC, b"   "), None);
        assert_eq!(
            decode_copydata_payload(COPYDATA_LOOKUP_OFFLINE_MAGIC, b"   "),
            None
        );
    }
}
