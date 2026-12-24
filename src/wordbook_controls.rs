//! The wordbook's native text boxes. A call here comes back to the window procedure at once,
//! so none of these may run while the window's state is borrowed.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
    DeleteObject, FW_NORMAL, GetDC, GetTextMetricsW, HBRUSH, HDC, HFONT, MapWindowPoints,
    OUT_DEFAULT_PRECIS, ReleaseDC, SelectObject, SetBkColor, SetTextColor, TEXTMETRICW,
};
use windows::Win32::UI::Controls::{
    EM_GETLINECOUNT, EM_LINESCROLL, EM_SCROLLCARET, EM_SETCUEBANNER, EM_SETLIMITTEXT,
    EM_SETMARGINS, EM_SETSEL,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
    GetParent, GetWindowRect, IsWindowVisible, MoveWindow, SW_HIDE, SW_SHOW, SendMessageW,
    ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETFONT, WS_CHILD,
};
use windows::core::{HSTRING, Result, w};

use crate::overlay::RectF;
use crate::theme;
use crate::welcome::{colorref, set_text};
use crate::wordbook::SEARCH_BOX;

/// The longest meaning or note that can be typed.
const TEXT_LIMIT: usize = 2000;

#[derive(Clone, Copy)]
pub(crate) struct Controls {
    pub(crate) search: HWND,
    /// Moved over whichever field is being edited.
    pub(crate) field: HWND,
    /// Fonts of the note's size and of a meaning's, larger.
    fonts: [HFONT; 2],
    /// The background of the boxes.
    brush: HBRUSH,
    /// Height of a line in each font, in pixels.
    lines: [i32; 2],
}

fn send(control: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(control, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))) }.0
}

fn edit_box(window: HWND, style: i32) -> Result<HWND> {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            None,
            WS_CHILD | WINDOW_STYLE(style as u32),
            0,
            0,
            0,
            0,
            Some(window),
            None,
            None,
            None,
        )
    }
}

impl Controls {
    /// Hidden until shown; `place` gives them their font.
    pub(crate) fn create(window: HWND) -> Result<Self> {
        let search = edit_box(window, ES_AUTOHSCROLL)?;
        let field = edit_box(window, ES_MULTILINE | ES_AUTOVSCROLL)?;
        let hint = HSTRING::from("Tìm từ, nghĩa, ghi chú");
        // 1 keeps the hint while the box has the keyboard and is empty.
        send(search, EM_SETCUEBANNER, 1, hint.as_ptr() as isize);
        send(field, EM_SETLIMITTEXT, TEXT_LIMIT, 0);
        Ok(Self {
            search,
            field,
            fonts: Default::default(),
            brush: unsafe { CreateSolidBrush(colorref(theme::FIELD)) },
            lines: [0; 2],
        })
    }

    /// Sizes the boxes' text for a screen at `scale` times 96 dpi, and places the search box.
    pub(crate) fn place(&mut self, scale: f32) {
        let px = |dip: f32| (dip * scale).round() as i32;
        let old = self.fonts;
        self.fonts = [13.5, 14.5].map(|size| unsafe {
            CreateFontW(
                -px(size),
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
        });
        self.lines = self.fonts.map(|font| unsafe {
            let mut metrics = TEXTMETRICW::default();
            let hdc = GetDC(Some(self.field));
            let before = SelectObject(hdc, font.into());
            let _ = GetTextMetricsW(hdc, &mut metrics);
            SelectObject(hdc, before);
            ReleaseDC(Some(self.field), hdc);
            metrics.tmHeight
        });
        send(self.search, WM_SETFONT, self.fonts[0].0 as usize, 1);
        let [x, y, width, height] = SEARCH_BOX;
        unsafe {
            let _ = MoveWindow(
                self.search,
                px(x + 30.0),
                px(y + (height - 18.0) / 2.0),
                px(width - 38.0),
                px(18.0),
                true,
            );
            for font in old.into_iter().filter(|f| !f.is_invalid()) {
                let _ = DeleteObject(font.into());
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

    /// Readies the field's box for a text; `large` for a meaning.
    pub(crate) fn fill_field(&self, text: &str, large: bool) {
        let font = self.fonts[usize::from(large)];
        send(self.field, WM_SETFONT, font.0 as usize, 1);
        // Setting a font brings back the margins; without them the text lines up with
        // what the window draws.
        let both = (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize;
        send(self.field, EM_SETMARGINS, both, 0);
        set_text(self.field, &text.replace('\n', "\r\n"));
    }

    /// Puts the field's box at `area`, given at 96 dpi, or hides it.
    pub(crate) fn show_field(&self, area: Option<RectF>) {
        let Some(area) = area else {
            unsafe {
                if IsWindowVisible(self.field).as_bool() {
                    let _ = ShowWindow(self.field, SW_HIDE);
                }
            }
            return;
        };
        unsafe {
            let parent = GetParent(self.field).unwrap_or_default();
            let scale = GetDpiForWindow(parent).max(96) as f32 / 96.0;
            let px = |dip: f32| (dip * scale).round() as i32;
            let mut now = RECT::default();
            let _ = GetWindowRect(self.field, &mut now);
            let mut corners = [
                POINT {
                    x: now.left,
                    y: now.top,
                },
                POINT {
                    x: now.right,
                    y: now.bottom,
                },
            ];
            MapWindowPoints(None, Some(parent), &mut corners);
            let now = [corners[0].x, corners[0].y, corners[1].x, corners[1].y];
            let wanted = [px(area.left), px(area.top), px(area.right), px(area.bottom)];
            if now != wanted {
                let [left, top, right, bottom] = wanted;
                let _ = MoveWindow(self.field, left, top, right - left, bottom - top, true);
                // The box scrolled while it was too small; start again from the top.
                send(self.field, EM_LINESCROLL, 0, -100_000);
                send(self.field, EM_SCROLLCARET, 0, 0);
            }
            if !IsWindowVisible(self.field).as_bool() {
                let _ = ShowWindow(self.field, SW_SHOW);
            }
        }
    }

    /// Gives the field's box the keyboard, with the caret at the end.
    pub(crate) fn focus_field(&self) {
        let _ = unsafe { SetFocus(Some(self.field)) };
        send(self.field, EM_SETSEL, i32::MAX as usize, i32::MAX as isize);
    }

    /// The height at 96 dpi of the text in the field's box.
    pub(crate) fn field_height(&self, scale: f32, large: bool) -> f32 {
        let lines = send(self.field, EM_GETLINECOUNT, 0, 0).max(1);
        (lines as i32 * self.lines[usize::from(large)]) as f32 / scale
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
