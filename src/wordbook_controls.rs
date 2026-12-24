//! The wordbook's native text boxes. A call here comes back to the window procedure at once,
//! so none of these may run while the window's state is borrowed.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FW_NORMAL, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS, SetBkColor, SetTextColor,
};
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, ES_AUTOHSCROLL, IsWindowVisible, MoveWindow, SW_HIDE, SW_SHOW, SendMessageW,
    ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT, WS_CHILD,
};
use windows::core::{HSTRING, Result, w};

use crate::theme;
use crate::welcome::{colorref, set_text};
use crate::wordbook::SEARCH_BOX;

#[derive(Clone, Copy)]
pub(crate) struct Controls {
    pub(crate) search: HWND,
    font: HFONT,
    /// The background of the boxes.
    brush: HBRUSH,
}

impl Controls {
    /// Hidden until `show_search`.
    pub(crate) fn create(window: HWND) -> Result<Self> {
        let search = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                None,
                WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                0,
                0,
                Some(window),
                None,
                None,
                None,
            )?
        };
        let hint = HSTRING::from("Tìm từ, nghĩa, ghi chú");
        unsafe {
            SendMessageW(
                search,
                EM_SETCUEBANNER,
                // Kept while the box has the keyboard and is empty.
                Some(WPARAM(1)),
                Some(LPARAM(hint.as_ptr() as isize)),
            );
        }
        Ok(Self {
            search,
            font: HFONT::default(),
            brush: unsafe { CreateSolidBrush(colorref(theme::FIELD)) },
        })
    }

    /// Moves and sizes the boxes and their text for a screen at `scale` times 96 dpi.
    pub(crate) fn place(&mut self, scale: f32) {
        let px = |dip: f32| (dip * scale).round() as i32;
        let old = self.font;
        self.font = unsafe {
            CreateFontW(
                -px(13.0),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        let [x, y, width, height] = SEARCH_BOX;
        unsafe {
            SendMessageW(
                self.search,
                WM_SETFONT,
                Some(WPARAM(self.font.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = MoveWindow(
                self.search,
                px(x + 30.0),
                px(y + (height - 18.0) / 2.0),
                px(width - 38.0),
                px(18.0),
                true,
            );
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
    }

    pub(crate) fn show_search(&self, show: bool) {
        unsafe {
            if IsWindowVisible(self.search).as_bool() != show {
                let _ = ShowWindow(self.search, if show { SW_SHOW } else { SW_HIDE });
            }
        }
    }

    pub(crate) fn clear_search(&self) {
        set_text(self.search, "");
    }

    /// Answers WM_CTLCOLOREDIT.
    pub(crate) fn color(&self, hdc: HDC) -> LRESULT {
        unsafe {
            SetTextColor(hdc, colorref(theme::TEXT));
            SetBkColor(hdc, colorref(theme::FIELD));
        }
        LRESULT(self.brush.0 as isize)
    }
}
