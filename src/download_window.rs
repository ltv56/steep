//! The window that asks before the dictionary download and shows how far it is.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{COLOR_WINDOW, DeleteObject, GetSysColorBrush, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ICC_PROGRESS_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx, PBM_SETPOS,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, IDC_ARROW, IDOK, KillTimer, LoadCursorW, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND, MSG, MessageBoxW, NONCLIENTMETRICSW,
    PostQuitMessage, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETNONCLIENTMETRICS,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowTextW, TranslateMessage, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_CLOSE, WM_CTLCOLORSTATIC, WM_DESTROY, WM_SETFONT, WM_TIMER, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_SYSMENU, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::download::{Progress, download_dictionaries};

const CONFIRM: &str = "Tải từ điển offline vào máy?\n\n\
• Trung - Việt: CVDICT, khoảng 11 MB\n\
• Anh - Việt: Wiktionary tiếng Việt, khoảng 35 MB tải về\n\n\
Cả hai theo giấy phép CC BY-SA 4.0.\n\
File cùng tên đã có sẽ được thay.";

/// One download at a time.
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn is_downloading() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Asks, downloads with a progress window, and reports. `true` when the dictionaries on disk
/// may have changed: a cancelled or failed run can still have replaced the first one.
/// Blocks, so call it off the thread that draws the popups.
pub fn run_download() -> bool {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return false;
    }
    let started = confirm(CONFIRM);
    if started {
        download_with_window();
    }
    RUNNING.store(false, Ordering::SeqCst);
    started
}

fn message(text: &str, style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> i32 {
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("steep"),
            style | MB_SETFOREGROUND,
        )
        .0
    }
}

fn confirm(text: &str) -> bool {
    message(text, MB_OKCANCEL | MB_ICONQUESTION) == IDOK.0
}

fn download_with_window() {
    let progress = Arc::new(Progress::default());
    let worker = {
        let progress = Arc::clone(&progress);
        thread::spawn(move || download_dictionaries(&progress))
    };
    if let Err(e) = unsafe { show_progress(&progress, || worker.is_finished()) } {
        eprintln!("steep: download window: {e}");
    }
    match worker.join() {
        Ok(Ok(installed)) => {
            message(
                &format!("Đã cài {installed}.\nDùng được ngay."),
                MB_OK | MB_ICONINFORMATION,
            );
        }
        // The user closed the window, so there is nothing to tell.
        _ if progress.cancelled.load(Ordering::Relaxed) => {}
        result => {
            let reason = match result {
                Ok(Err(e)) => e,
                _ => "lỗi không rõ".into(),
            };
            message(
                &format!("Chưa tải được từ điển: {reason}\n\nHãy kiểm tra mạng rồi thử lại."),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
}

thread_local! {
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

fn describe(progress: &Progress) -> (String, String) {
    let name = match progress.step.load(Ordering::Relaxed) {
        0 | 1 => "1/2  Trung - Việt (CVDICT)",
        _ => "2/2  Anh - Việt (Wiktionary)",
    };
    let mb = |bytes: u64| format!("{:.1}", bytes as f64 / 1_048_576.0).replace('.', ",");
    let done = progress.done.load(Ordering::Relaxed);
    let total = progress.total.load(Ordering::Relaxed);
    let detail = if total > 0 {
        format!("{} / {} MB  ({}%)", mb(done), mb(total), progress.percent())
    } else {
        format!("{} MB", mb(done))
    };
    (name.into(), detail)
}

/// Shows the bar until `finished`. Closing the window cancels the download.
unsafe fn show_progress(
    progress: &Progress,
    finished: impl Fn() -> bool,
) -> windows::core::Result<()> {
    unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_PROGRESS_CLASS,
        });
        let instance = GetModuleHandleW(None)?;
        let class = w!("SteepDownload");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: class,
            ..Default::default()
        });

        let dpi = GetDpiForSystem().max(96);
        let px = |dip: i32| dip * dpi as i32 / 96;
        let style = WS_CAPTION | WS_SYSMENU | WS_VISIBLE;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: px(360),
            bottom: px(112),
        };
        AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0))?;
        let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("steep — Tải từ điển"),
            style,
            (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
            (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let font = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            dpi,
        )
        .ok()
        .map(|()| windows::Win32::Graphics::Gdi::CreateFontIndirectW(&metrics.lfMessageFont));

        let child = |class: PCWSTR, top: i32, tall: i32| -> windows::core::Result<HWND> {
            let control = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0),
                px(16),
                px(top),
                px(328),
                px(tall),
                Some(window),
                None,
                Some(instance.into()),
                None,
            )?;
            if let Some(HFONT(font)) = font {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(font as usize)),
                    Some(LPARAM(1)),
                );
            }
            Ok(control)
        };
        let title_label = child(w!("STATIC"), 14, 20)?;
        let detail_label = child(w!("STATIC"), 66, 34)?;
        let bar = child(w!("msctls_progress32"), 40, 18)?;

        CLOSED.set(false);
        let _ = SetTimer(Some(window), 1, 200, None);
        let _ = SetForegroundWindow(window);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.message == WM_TIMER && msg.hwnd == window {
                let (title, detail) = describe(progress);
                let _ = SetWindowTextW(title_label, &HSTRING::from(title));
                let _ = SetWindowTextW(
                    detail_label,
                    &HSTRING::from(format!("{detail}\nĐóng cửa sổ này để huỷ.")),
                );
                SendMessageW(
                    bar,
                    PBM_SETPOS,
                    Some(WPARAM(progress.percent() as usize)),
                    None,
                );
                if finished() {
                    let _ = DestroyWindow(window);
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(Some(window), 1);
        if CLOSED.get() {
            progress.cancelled.store(true, Ordering::Relaxed);
        }
        if let Some(font) = font {
            let _ = DeleteObject(font.into());
        }
        Ok(())
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            CLOSED.set(true);
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        // Labels sit on the window's white, not on the dialog grey.
        WM_CTLCOLORSTATIC => LRESULT(unsafe { GetSysColorBrush(COLOR_WINDOW) }.0 as isize),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
