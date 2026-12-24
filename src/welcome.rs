//! The first-run window: download the dictionaries, or set an API key.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, HDC, InvalidateRect, PAINTSTRUCT,
    ScreenToClient, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETPASSWORDCHAR};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_PASSWORD, FindWindowW,
    GetClientRect, GetCursorPos, GetMessageW, GetWindowTextLengthW, GetWindowTextW, HTCLIENT,
    IDC_ARROW, IDC_HAND, IDCANCEL, IDOK, IsDialogMessageW, KillTimer, LoadCursorW, MSG,
    PostMessageW, PostQuitMessage, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SendMessageW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowTextW, ShowWindow, TranslateMessage, WM_CLOSE,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP, WM_NULL, WM_PAINT,
    WM_SETCURSOR, WM_TIMER, WS_TABSTOP,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::dialog::Dialog;
use crate::dict::{LocalDict, default_dicts_dir};
use crate::download::{Progress, download_dictionaries};
use crate::llm::{default_config_path, save_key};
use crate::overlay::RectF;
use crate::theme;
use crate::welcome_paint::Painter;

/// A service that speaks the OpenAI chat API, with a small model that suits lookups.
pub(crate) struct Provider {
    pub(crate) name: &'static str,
    api_base: &'static str,
    model: &'static str,
    /// The service's page of model names.
    models_page: &'static str,
}

const fn provider(
    name: &'static str,
    api_base: &'static str,
    model: &'static str,
    models_page: &'static str,
) -> Provider {
    Provider {
        name,
        api_base,
        model,
        models_page,
    }
}

/// Model names checked against each service on 2026-12-23.
pub(crate) const PROVIDERS: [Provider; 4] = [
    provider(
        "DeepSeek",
        "https://api.deepseek.com/v1",
        "deepseek-flash",
        "https://api-docs.deepseek.com/quick_start/pricing/",
    ),
    provider(
        "OpenAI",
        "https://api.openai.com/v1",
        "gpt-6-luna",
        "https://developers.openai.com/api/docs/models",
    ),
    provider(
        "Gemini",
        "https://generativelanguage.googleapis.com/v1beta/openai",
        "gemini-3.5-flash-lite",
        "https://ai.google.dev/gemini-api/docs/models",
    ),
    provider(
        "Claude",
        "https://api.anthropic.com/v1",
        "claude-haiku-5-5",
        "https://platform.claude.com/docs/en/about-claude/models/overview",
    ),
];

/// `None` for an address of the user's own.
fn provider_of(api_base: &str) -> Option<usize> {
    let trim = |base: &str| base.trim().trim_end_matches('/').to_lowercase();
    PROVIDERS
        .iter()
        .position(|p| trim(p.api_base) == trim(api_base))
}

pub(crate) const WIDTH: f32 = 440.0;
const HEIGHT: f32 = 480.0;
pub(crate) const PAD: f32 = 24.0;
pub(crate) const INNER: f32 = WIDTH - PAD * 2.0;

/// Which tab to open on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The key tab for someone who has a key, else the dictionaries.
    Default,
    Dictionaries,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Tab(bool),
    Pick(usize),
    Reveal,
    Advanced,
    ModelList,
    Save,
    Download,
    Cancel,
    Close,
}

#[derive(Debug, Clone)]
pub(crate) enum Download {
    Running {
        step: String,
        detail: String,
        percent: u32,
    },
    Done(String),
    Failed(String),
}

/// What the window shows; the typed text lives in the edit boxes.
#[derive(Default, Clone)]
pub(crate) struct View {
    pub(crate) with_key: bool,
    pub(crate) provider: Option<usize>,
    pub(crate) advanced: bool,
    pub(crate) revealed: bool,
    pub(crate) has_key: bool,
    pub(crate) saved: bool,
    pub(crate) error: Option<String>,
    /// Dictionaries are already on this machine.
    pub(crate) installed: bool,
    pub(crate) download: Option<Download>,
}

static OPEN: AtomicBool = AtomicBool::new(false);
const CLASS: PCWSTR = w!("SteepWelcome");

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View::default());
    static HITS: RefCell<Vec<(RectF, Action)>> = const { RefCell::new(Vec::new()) };
    static CLICK: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    static COMMAND: Cell<Option<i32>> = const { Cell::new(None) };
    static PAINTER: RefCell<Option<Painter>> = const { RefCell::new(None) };
    static EDIT_BRUSH: Cell<isize> = const { Cell::new(0) };
}

/// Shows the setup window until it is closed; a second call brings the first to the front.
/// `on_installed` runs after a download that may have changed the dictionaries. Blocks.
pub fn show_welcome(start: Start, on_installed: &dyn Fn()) {
    if OPEN.swap(true, Ordering::SeqCst) {
        if let Ok(window) = unsafe { FindWindowW(CLASS, None) } {
            let _ = unsafe { SetForegroundWindow(window) };
        }
        return;
    }
    if let Err(e) = run(start, on_installed) {
        eprintln!("steep: welcome window: {e}");
    }
    OPEN.store(false, Ordering::SeqCst);
}

struct Job {
    progress: Arc<Progress>,
    worker: JoinHandle<Result<String, String>>,
}

impl Job {
    fn start() -> Self {
        let progress = Arc::new(Progress::default());
        let shared = Arc::clone(&progress);
        Self {
            progress,
            worker: thread::spawn(move || download_dictionaries(&shared)),
        }
    }

    fn cancel(&self) {
        self.progress.cancelled.store(true, Ordering::Relaxed);
    }

    fn running(&self) -> Download {
        let step = match self.progress.step.load(Ordering::Relaxed) {
            0 | 1 => "1/2  Trung - Việt (CVDICT)",
            _ => "2/2  Anh - Việt (Wiktionary)",
        };
        let done = self.progress.done.load(Ordering::Relaxed);
        let total = self.progress.total.load(Ordering::Relaxed);
        let percent = self.progress.percent();
        let detail = if total > 0 {
            format!(
                "{} / {} MB  ({percent}%)",
                megabytes(done),
                megabytes(total)
            )
        } else {
            format!("{} MB", megabytes(done))
        };
        Download::Running {
            step: step.into(),
            detail,
            percent,
        }
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0).replace('.', ",")
}

/// The address and model in the config file (or the first service's), and whether it has a key.
fn current_settings() -> (String, String, bool) {
    let config: serde_json::Value = std::fs::read_to_string(default_config_path())
        .ok()
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    let has_key = config["api_key"].as_str().is_some_and(|k| !k.is_empty());
    let first = &PROVIDERS[0];
    let base = config["api_base"].as_str().unwrap_or(first.api_base);
    let model = config["model"].as_str().unwrap_or(first.model);
    (base.into(), model.into(), has_key)
}

pub(crate) fn text_of(control: HWND) -> String {
    unsafe {
        let mut buffer = vec![0u16; GetWindowTextLengthW(control) as usize + 1];
        let n = GetWindowTextW(control, &mut buffer) as usize;
        String::from_utf16_lossy(&buffer[..n])
    }
}

pub(crate) fn set_text(control: HWND, text: &str) {
    let _ = unsafe { SetWindowTextW(control, &HSTRING::from(text)) };
}

/// Where each text box is drawn; the edit control sits inside it.
pub(crate) const KEY_BOX: [f32; 4] = [PAD, 196.0, INNER, 34.0];
pub(crate) const BASE_BOX: [f32; 4] = [PAD, 322.0, INNER, 30.0];
pub(crate) const MODEL_BOX: [f32; 4] = [PAD + 76.0, 238.0, INNER - 76.0, 30.0];

fn run(start: Start, on_installed: &dyn Fn()) -> windows::core::Result<()> {
    let dialog = Dialog::open(CLASS, "steep", WIDTH as i32, HEIGHT as i32, Some(wnd_proc))?;
    let window = dialog.window;
    let dpi = dialog.dpi();
    dark_title_bar(window);

    let (base, model, has_key) = current_settings();
    let provider = provider_of(&base);
    VIEW.set(View {
        has_key,
        provider,
        with_key: has_key && start == Start::Default,
        advanced: provider.is_none(),
        installed: LocalDict::has_downloads(&default_dicts_dir()),
        ..View::default()
    });
    PAINTER.set(Some(Painter::new(dpi as f32)?));
    let brush = unsafe { CreateSolidBrush(colorref(theme::FIELD)) };
    EDIT_BRUSH.set(brush.0 as isize);

    let field = |text: &str, [x, y, width, height]: [f32; 4], extra: i32, right: f32| {
        dialog.add(
            w!("EDIT"),
            text,
            WS_TABSTOP.0 | (ES_AUTOHSCROLL | extra) as u32,
            -1,
            [
                x as i32 + 12,
                (y + (height - 18.0) / 2.0) as i32,
                (width - 24.0 - right) as i32,
                18,
            ],
        )
    };
    let key = field("", KEY_BOX, ES_PASSWORD, 44.0)?;
    let hint = HSTRING::from("Dán API key vào đây");
    unsafe {
        SendMessageW(
            key,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(hint.as_ptr() as isize)),
        );
    }
    let base_box = field(&base, BASE_BOX, 0, 0.0)?;
    let model_box = field(&model, MODEL_BOX, 0, 0.0)?;
    let show_fields = || {
        let view = VIEW.with_borrow(View::clone);
        for (edit, visible) in [
            (key, view.with_key),
            (base_box, view.with_key && view.advanced),
            (model_box, view.with_key),
        ] {
            let _ = unsafe { ShowWindow(edit, if visible { SW_SHOW } else { SW_HIDE }) };
        }
        let _ = unsafe { InvalidateRect(Some(window), None, false) };
    };
    show_fields();

    let _ = unsafe { SetForegroundWindow(window) };
    CLICK.set(None);
    COMMAND.set(None);
    let mut msg = MSG::default();
    let mut job: Option<Job> = None;
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        // Gives Tab, Enter and Escape their dialog meaning.
        if !unsafe { IsDialogMessageW(window, &msg) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if msg.message == WM_TIMER && msg.hwnd == window {
            let mut view = VIEW.with_borrow(View::clone);
            if job.as_ref().is_some_and(|j| j.worker.is_finished())
                && let Some(done) = job.take()
            {
                let cancelled = done.progress.cancelled.load(Ordering::Relaxed);
                view.download = match done.worker.join() {
                    Ok(Ok(installed)) => {
                        view.installed = true;
                        Some(Download::Done(installed))
                    }
                    _ if cancelled => None,
                    Ok(Err(reason)) => Some(Download::Failed(reason)),
                    Err(_) => Some(Download::Failed("lỗi không rõ".into())),
                };
                // A cancelled or failed run can still have replaced the first one.
                on_installed();
                let _ = unsafe { KillTimer(Some(window), 1) };
            } else if let Some(job) = &job {
                view.download = Some(job.running());
            }
            VIEW.set(view);
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
        let clicked = CLICK.take().and_then(|(x, y)| {
            HITS.with_borrow(|hits| {
                hits.iter()
                    .find(|(rect, _)| rect.contains(x, y))
                    .map(|(_, action)| *action)
            })
        });
        let action = clicked.or_else(|| match COMMAND.take()? {
            id if id == IDOK.0 && VIEW.with_borrow(|v| v.with_key) => Some(Action::Save),
            id if id == IDOK.0 => Some(Action::Download),
            id if id == IDCANCEL.0 => Some(Action::Close),
            _ => None,
        });
        let Some(action) = action else { continue };
        let mut view = VIEW.with_borrow(View::clone);
        match action {
            Action::Tab(with_key) => view.with_key = with_key,
            Action::Pick(index) => {
                view.provider = Some(index);
                set_text(base_box, PROVIDERS[index].api_base);
                set_text(model_box, PROVIDERS[index].model);
            }
            Action::Reveal => {
                view.revealed = !view.revealed;
                let mask = if view.revealed { 0 } else { '●' as usize };
                unsafe {
                    SendMessageW(key, EM_SETPASSWORDCHAR, Some(WPARAM(mask)), None);
                    let _ = InvalidateRect(Some(key), None, true);
                }
            }
            Action::Advanced => view.advanced = !view.advanced,
            Action::ModelList => {
                if let Some(provider) = view.provider.map(|i| &PROVIDERS[i]) {
                    unsafe {
                        ShellExecuteW(
                            None,
                            w!("open"),
                            &HSTRING::from(provider.models_page),
                            None,
                            None,
                            SW_SHOWNORMAL,
                        );
                    }
                }
            }
            Action::Save => {
                let saved = save_key(
                    &default_config_path(),
                    &text_of(base_box),
                    &text_of(key),
                    &text_of(model_box),
                );
                view.saved = saved.is_ok();
                view.has_key |= view.saved;
                view.error = saved.err();
            }
            Action::Download if job.is_none() => {
                let started = Job::start();
                view.download = Some(started.running());
                job = Some(started);
                unsafe { SetTimer(Some(window), 1, 200, None) };
            }
            Action::Download => {}
            Action::Cancel => {
                if let Some(job) = &job {
                    job.cancel();
                }
            }
            Action::Close => {
                let _ = unsafe { DestroyWindow(window) };
            }
        }
        VIEW.set(view);
        show_fields();
    }
    PAINTER.set(None);
    let _ = unsafe { DeleteObject(brush.into()) };
    // Closed in the middle of a download: stop it, keep what was complete.
    if let Some(job) = job {
        job.cancel();
        let _ = job.worker.join();
        on_installed();
    }
    Ok(())
}

pub(crate) fn colorref(color: D2D1_COLOR_F) -> COLORREF {
    let byte = |v: f32| (v * 255.0).round() as u32;
    COLORREF(byte(color.r) | byte(color.g) << 8 | byte(color.b) << 16)
}

pub(crate) fn dark_title_bar(window: HWND) {
    let dark = windows::core::BOOL(1);
    let caption = colorref(theme::BG);
    unsafe {
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of_val(&dark) as u32,
        );
        // Windows 11 only; older versions keep the plain dark bar.
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_CAPTION_COLOR,
            (&raw const caption).cast(),
            size_of_val(&caption) as u32,
        );
    }
}

/// Paints into the window's own surface.
fn paint_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
    PAINTER.with_borrow(|painter| {
        let Some(painter) = painter else { return };
        let mut client = RECT::default();
        let drawn = unsafe {
            GetClientRect(hwnd, &mut client)
                .and_then(|()| painter.target.BindDC(hdc, &client))
                .and_then(|()| {
                    painter.target.BeginDraw();
                    let hits = VIEW.with_borrow(|view| painter.paint(view));
                    HITS.set(hits);
                    painter.target.EndDraw(None, None)
                })
        };
        if let Err(e) = drawn {
            eprintln!("steep: draw welcome: {e}");
        }
    });
    let _ = unsafe { EndPaint(hwnd, &ps) };
}

/// Client pixels to 96 dpi.
fn point(x: i32, y: i32) -> (f32, f32) {
    let scale = unsafe { GetDpiForSystem() }.max(96) as f32 / 96.0;
    (x as f32 / scale, y as f32 / scale)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let at = || {
        point(
            (lparam.0 & 0xFFFF) as i16 as i32,
            ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
        )
    };
    match msg {
        WM_PAINT => {
            paint_window(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONUP => {
            CLICK.set(Some(at()));
            // Posted so the message loop wakes and reads the click.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT && wparam.0 == hwnd.0 as usize => {
            let mut cursor = POINT::default();
            let over = unsafe {
                GetCursorPos(&mut cursor).is_ok() && ScreenToClient(hwnd, &mut cursor).as_bool()
            } && {
                let (x, y) = point(cursor.x, cursor.y);
                HITS.with_borrow(|hits| hits.iter().any(|(r, _)| r.contains(x, y)))
            };
            let shape = if over { IDC_HAND } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            unsafe {
                SetTextColor(hdc, colorref(theme::TEXT));
                SetBkColor(hdc, colorref(theme::FIELD));
            }
            LRESULT(EDIT_BRUSH.get())
        }
        WM_COMMAND => {
            // Only Enter and Escape; the edit boxes report changes here too.
            let id = (wparam.0 & 0xFFFF) as i32;
            if id == IDOK.0 || id == IDCANCEL.0 {
                COMMAND.set(Some(id));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_address_selects_its_service() {
        let openai = provider_of("https://API.openai.com/v1/").unwrap();
        assert_eq!(PROVIDERS[openai].name, "OpenAI");
        assert_eq!(provider_of("http://localhost:11434/v1"), None);
        assert_eq!(provider_of(""), None);
    }
}
