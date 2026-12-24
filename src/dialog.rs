//! The plain Windows window that the download and welcome screens are built on.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_WINDOW, CreateFontIndirectW, DeleteObject, GetSysColorBrush, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, GetSystemMetrics, HMENU, IDC_ARROW, LoadCursorW,
    LoadIconW, NONCLIENTMETRICSW, RegisterClassW, SM_CXMAXIMIZED, SM_CXSCREEN, SM_CYMAXIMIZED,
    SM_CYSCREEN, SPI_GETNONCLIENTMETRICS, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT,
    WNDCLASSW, WNDPROC, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, Result};

/// A centred window with a title bar. Sizes are given at 96 dpi.
pub struct Dialog {
    pub window: HWND,
    instance: HINSTANCE,
    font: Option<HFONT>,
    dpi: i32,
}

impl Dialog {
    pub fn open(
        class: PCWSTR,
        title: &str,
        width: i32,
        height: i32,
        proc: WNDPROC,
    ) -> Result<Self> {
        Self::create(class, title, width, height, proc, WINDOW_STYLE(0))
    }

    /// Like [`Dialog::open`], for a window the user can resize. It is kept on the screen.
    pub fn open_resizable(
        class: PCWSTR,
        title: &str,
        width: i32,
        height: i32,
        proc: WNDPROC,
    ) -> Result<Self> {
        // Clipped, so the window's own drawing leaves its text boxes alone.
        let extra = WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_CLIPCHILDREN;
        Self::create(class, title, width, height, proc, extra)
    }

    fn create(
        class: PCWSTR,
        title: &str,
        width: i32,
        height: i32,
        proc: WNDPROC,
        extra: WINDOW_STYLE,
    ) -> Result<Self> {
        unsafe {
            let instance: HINSTANCE = GetModuleHandleW(None)?.into();
            // Fails harmlessly the second time.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: proc,
                hInstance: instance,
                // The app icon, resource 1.
                hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))
                    .unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: GetSysColorBrush(COLOR_WINDOW),
                lpszClassName: class,
                ..Default::default()
            });

            let dpi = GetDpiForSystem().max(96);
            let px = |dip: i32| dip * dpi as i32 / 96;
            let style = WS_CAPTION | WS_SYSMENU | WS_VISIBLE | extra;
            let mut frame = RECT {
                left: 0,
                top: 0,
                right: px(width),
                bottom: px(height),
            };
            AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0))?;
            // A window larger than a small screen at high DPI would hide its edges.
            let (width, height) = (
                (frame.right - frame.left).min(GetSystemMetrics(SM_CXMAXIMIZED)),
                (frame.bottom - frame.top).min(GetSystemMetrics(SM_CYMAXIMIZED)),
            );
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(title),
                style,
                (GetSystemMetrics(SM_CXSCREEN) - width) / 2,
                (GetSystemMetrics(SM_CYSCREEN) - height) / 2,
                width,
                height,
                None,
                None,
                Some(instance),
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
            .map(|()| CreateFontIndirectW(&metrics.lfMessageFont));

            Ok(Self {
                window,
                instance,
                font,
                dpi: dpi as i32,
            })
        }
    }

    pub fn dpi(&self) -> i32 {
        self.dpi
    }

    /// Adds a control at `[x, y, width, height]`. `id` is what WM_COMMAND reports.
    pub fn add(
        &self,
        class: PCWSTR,
        text: &str,
        style: u32,
        id: i32,
        [x, y, width, height]: [i32; 4],
    ) -> Result<HWND> {
        let px = |dip: i32| dip * self.dpi / 96;
        unsafe {
            let control = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x),
                px(y),
                px(width),
                px(height),
                Some(self.window),
                Some(HMENU(id as usize as *mut _)),
                Some(self.instance),
                None,
            )?;
            if let Some(font) = self.font {
                SendMessageW(
                    control,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            Ok(control)
        }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(font) = self.font {
            let _ = unsafe { DeleteObject(font.into()) };
        }
    }
}
