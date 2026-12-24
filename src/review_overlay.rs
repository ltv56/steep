use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{
    COLORREF, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, POINT,
    RECT, SIZE, SetLastError, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, SelectObject,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN, VK_SPACE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GWLP_USERDATA,
    GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, KF_REPEAT, LoadCursorW, MA_ACTIVATEANDEAT, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetCursor, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_DESTROY,
    WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_SETCURSOR, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, Result as WinResult, w};

use crate::overlay::RectF;
use crate::review::{
    DEFAULT_MAX_NEW_PER_DAY, DEFAULT_MAX_REVIEW_PER_DAY, Rating, find_ignoring_case, make_cloze,
    schedule_review, word_hint, write_edgebar_status,
};
use crate::storage::{
    Card, CardType, CompetenceStats, ContextSource, Store, pick_rotating_context, unix_now,
};
use crate::theme::{self, rgba};
use crate::tts::{MissingVoice, speak_async, whole_sentence};

const CARD_W_DIP: f32 = 372.0;
const PAD_X_DIP: f32 = 20.0;
const PAD_Y_DIP: f32 = 18.0;
/// The close button, in the top right corner of every card.
const CLOSE_BTN: RectF = RectF {
    left: CARD_W_DIP - 30.0,
    top: 6.0,
    right: CARD_W_DIP - 6.0,
    bottom: 30.0,
};
/// Kept free at the right of the top row for it.
const CLOSE_SPACE_DIP: f32 = 20.0;
/// Again, hard, good, easy: from warm to cool.
const RATE_COLORS: [(u8, u8, u8); 4] = [
    (232, 138, 122),
    (226, 186, 120),
    (149, 184, 156),
    (134, 172, 214),
];
const CORNER_RADIUS_DIP: f32 = 14.0;
const REVEAL_BTN_H_DIP: f32 = 36.0;
const RATE_BTN_H_DIP: f32 = 44.0;
const RATE_GAP_DIP: f32 = 6.0;
const EDGE_MARGIN_PX: i32 = 24;
const WM_REVIEW_REDRAW: u32 = WM_APP + 1;
// A glyph of Segoe MDL2 Assets, which ships with Windows.
const ICON_SPEAK: &str = "\u{E767}";
const SPEAK_BTN_W_DIP: f32 = 27.0;
const SPEAK_BTN_H_DIP: f32 = 22.0;
/// Width a text line gives up to its speak button.
const SPEAK_SPACE_DIP: f32 = SPEAK_BTN_W_DIP + 8.0;
const KEY_WORD: u16 = b'R' as u16;
const KEY_SENTENCE: u16 = b'S' as u16;

pub fn format_interval(days: f32, is_again: bool) -> String {
    if is_again && days < 1.0 {
        return "10p".into();
    }
    let d = days.max(1.0);
    if d >= 30.0 {
        format!("{:.1}th", d / 30.0)
    } else if (d - d.round()).abs() < 0.05 || d >= 10.0 {
        format!("{:.0}d", d.round())
    } else {
        format!("{d:.1}d")
    }
}

struct HitTargets {
    reveal_btn: Option<RectF>,
    rate_btns: [(Rating, RectF); 4],
    has_rates: bool,
    /// The speak buttons with what each one reads.
    speak_word: Option<(RectF, String)>,
    speak_sentence: Option<(RectF, String)>,
    voice_settings_btn: Option<RectF>,
}

impl HitTargets {
    fn over_button(&self, x: f32, y: f32) -> bool {
        [&self.speak_word, &self.speak_sentence]
            .into_iter()
            .flatten()
            .any(|(r, _)| r.contains(x, y))
            || CLOSE_BTN.contains(x, y)
            || self.voice_settings_btn.is_some_and(|r| r.contains(x, y))
            || self.reveal_btn.is_some_and(|r| r.contains(x, y))
            || self.has_rates && self.rate_btns.iter().any(|(_, r)| r.contains(x, y))
    }
}

struct SessionState {
    db_path: PathBuf,
    cards: Vec<Card>,
    index: usize,
    revealed: bool,
    completed: usize,
    save_failed: bool,
    missing_voice: Option<MissingVoice>,
}

/// The word and the sentence that may be read aloud. `shown` is the sentence on the card.
/// Nothing is read while hearing it would give the answer away.
fn readable<'a>(
    card: &'a Card,
    shown: Option<&'a str>,
    revealed: bool,
) -> (Option<&'a str>, Option<&'a str>) {
    match card.card_type {
        _ if revealed => (Some(&card.headword), shown),
        CardType::WordToMeaning => (Some(&card.headword), shown),
        // Hearing the word is the question.
        CardType::Listening => (Some(&card.headword), None),
        CardType::Cloze | CardType::MeaningToWord => (None, None),
    }
}

impl SessionState {
    fn rate(&mut self, rating: Rating, now: i64) -> Option<Result<Store, String>> {
        let card = self.cards.get(self.index).filter(|_| self.revealed)?;
        let saved = save_rating(&self.db_path, card, rating, now);
        self.save_failed = saved.is_err();
        if saved.is_ok() {
            self.completed += 1;
            self.advance();
        }
        self.skip_deleted();
        Some(saved)
    }

    fn advance(&mut self) {
        self.index += 1;
        self.revealed = false;
        self.save_failed = false;
        self.missing_voice = None;
    }

    /// The wordbook or `--word-delete` can remove cards while the popup is open. Saving a
    /// rating for one would fail forever, so they are passed over, not counted as done.
    fn skip_deleted(&mut self) {
        let Ok(store) = Store::open(&self.db_path) else {
            return;
        };
        while let Some(card) = self.cards.get(self.index)
            && matches!(store.has_card(card.id), Ok(false))
        {
            self.advance();
        }
    }
}

struct ReviewWindow {
    session: RefCell<SessionState>,
    renderer: Renderer,
    hits: RefCell<HitTargets>,
    dpi: Cell<f32>,
    anchor: POINT,
    focused: Cell<bool>,
    /// The last card that was read out by itself, so returning to it stays quiet.
    autoplayed: Cell<Option<i64>>,
}

struct Renderer {
    _d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    meta_left: IDWriteTextFormat,
    meta_right: IDWriteTextFormat,
    front_fmt: IDWriteTextFormat,
    cloze_fmt: IDWriteTextFormat,
    ipa_fmt: IDWriteTextFormat,
    meaning_fmt: IDWriteTextFormat,
    ctx_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    rate_lbl_fmt: IDWriteTextFormat,
    rate_int_fmt: IDWriteTextFormat,
    done_title_fmt: IDWriteTextFormat,
    done_sub_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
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

            let mk = |font, weight, size, align| -> WinResult<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(
                    font,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                f.SetTextAlignment(align)?;
                Ok(f)
            };

            let meta_left = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let meta_right = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                11.5,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )?;
            let front_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                23.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let cloze_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                16.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let ipa_fmt = mk(
                w!("Consolas"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let meaning_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                15.5,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let ctx_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                13.0,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let btn_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let rate_lbl_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                12.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let rate_int_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                10.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let done_title_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                15.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let done_sub_fmt = mk(
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.5,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            let icon_fmt = mk(
                w!("Segoe MDL2 Assets"),
                DWRITE_FONT_WEIGHT_NORMAL,
                12.0,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            Ok(Self {
                _d2d: d2d,
                dwrite,
                target,
                meta_left,
                meta_right,
                front_fmt,
                cloze_fmt,
                ipa_fmt,
                meaning_fmt,
                ctx_fmt,
                btn_fmt,
                rate_lbl_fmt,
                rate_int_fmt,
                done_title_fmt,
                done_sub_fmt,
                icon_fmt,
            })
        }
    }

    fn set_dpi(&self, dpi: f32) {
        unsafe { self.target.SetDpi(dpi, dpi) };
    }

    fn layout(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        max_w: f32,
    ) -> WinResult<(IDWriteTextLayout, f32)> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let l = self.dwrite.CreateTextLayout(&wide, fmt, max_w, 600.0)?;
            let mut m = Default::default();
            l.GetMetrics(&mut m)?;
            Ok((l, m.height.ceil().max(1.0)))
        }
    }

    fn render(
        &self,
        hwnd: HWND,
        dpi: f32,
        work: RECT,
        session: &SessionState,
        focused: bool,
    ) -> WinResult<HitTargets> {
        let scale = dpi / 96.0;
        let inner_w = CARD_W_DIP - PAD_X_DIP * 2.0;

        let empty_rect = RectF {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        let mut hits = HitTargets {
            reveal_btn: None,
            rate_btns: [
                (Rating::Again, empty_rect),
                (Rating::Hard, empty_rect),
                (Rating::Good, empty_rect),
                (Rating::Easy, empty_rect),
            ],
            has_rates: false,
            speak_word: None,
            speak_sentence: None,
            voice_settings_btn: None,
        };

        // Done screen when no cards remain.
        if session.index >= session.cards.len() {
            let stats = Store::open(&session.db_path)
                .and_then(|s| s.competence_stats())
                .unwrap_or_else(|_| CompetenceStats::default());
            let title = if session.completed == 0 {
                "Không có thẻ đến hạn".to_string()
            } else {
                format!("✓ Xong lượt ôn ({} thẻ)", session.completed)
            };
            let sub = format!(
                "Đã ngấm lâu (>30d): {} từ · Tự dùng đạt: {} câu · Esc để đóng",
                stats.steeped_words, stats.active_outputs
            );
            let (t_l, t_h) = self.layout(&title, &self.done_title_fmt, inner_w)?;
            let (s_l, s_h) = self.layout(&sub, &self.done_sub_fmt, inner_w)?;
            let card_h_dip = PAD_Y_DIP * 2.0 + 20.0 + t_h + 8.0 + s_h + 16.0;

            self.paint_layered(hwnd, scale, work, card_h_dip, focused, || unsafe {
                let sage = self
                    .target
                    .CreateSolidColorBrush(&rgba(149, 184, 156, 1.0), None)?;
                let muted = self
                    .target
                    .CreateSolidColorBrush(&rgba(139, 138, 134, 1.0), None)?;
                let ty = PAD_Y_DIP + 18.0;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: ty,
                    },
                    &t_l,
                    &sage,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: ty + t_h + 8.0,
                    },
                    &s_l,
                    &muted,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                Ok(())
            })?;
            return Ok(hits);
        }

        let card = &session.cards[session.index];
        let kind_lbl = match card.card_type {
            CardType::Cloze => match card.context_source {
                ContextSource::AiExample => "Điền từ (Cloze · AI Example)",
                _ => "Điền từ (Cloze)",
            },
            CardType::WordToMeaning => "Từ → Nghĩa",
            CardType::MeaningToWord => "Nghĩa → Từ",
            CardType::Listening => "Nghe → Nghĩa",
        };
        let count_lbl = format!("{} / {}", session.index + 1, session.cards.len());
        let (kind_l, meta_h) = self.layout(kind_lbl, &self.meta_left, inner_w * 0.65)?;
        let (count_l, _) = self.layout(&count_lbl, &self.meta_right, inner_w * 0.35)?;

        // The sentence this card shows, which is also the one it may read aloud.
        let active_ctx = match card.card_type {
            CardType::Cloze => {
                let extras = Store::open(&session.db_path)
                    .and_then(|s| s.contexts_for_word(&card.headword, 6))
                    .unwrap_or_default();
                pick_rotating_context(card, &extras)
            }
            _ => card.context.clone().filter(|c| !c.trim().is_empty()),
        };
        let (word_text, sentence_text) = readable(card, active_ctx.as_deref(), session.revealed);
        let narrow = |button: bool| {
            if button {
                inner_w - SPEAK_SPACE_DIP
            } else {
                inner_w
            }
        };

        let (front_l, front_h, ipa_opt) = match card.card_type {
            CardType::Cloze => {
                let prompt = if session.revealed {
                    active_ctx.clone()
                } else {
                    active_ctx
                        .as_deref()
                        .and_then(|c| make_cloze(c, &card.headword))
                }
                .unwrap_or_else(|| card.headword.clone());
                let (l, h) =
                    self.layout(&prompt, &self.cloze_fmt, narrow(sentence_text.is_some()))?;
                (l, h, None)
            }
            CardType::WordToMeaning => {
                let width = narrow(word_text.is_some());
                let (l, h) = self.layout(&card.headword, &self.front_fmt, width)?;
                let ipa = match &card.ipa {
                    Some(s) if !s.is_empty() => Some(self.layout(s, &self.ipa_fmt, width)?),
                    _ => None,
                };
                (l, h, ipa)
            }
            CardType::Listening => {
                // Without a voice the card falls back to showing the word.
                let shown = session.revealed || session.missing_voice.is_some();
                let (text, fmt) = if shown {
                    (card.headword.as_str(), &self.front_fmt)
                } else {
                    ("Nghe và đoán nghĩa", &self.cloze_fmt)
                };
                let width = narrow(word_text.is_some());
                let (l, h) = self.layout(text, fmt, width)?;
                let ipa = match &card.ipa {
                    Some(s) if session.revealed && !s.is_empty() => {
                        Some(self.layout(s, &self.ipa_fmt, width)?)
                    }
                    _ => None,
                };
                (l, h, ipa)
            }
            CardType::MeaningToWord => {
                let (l, h) = self.layout(&card.meaning, &self.cloze_fmt, inner_w)?;
                let hint = word_hint(&card.headword);
                let hint_l = if !hint.is_empty() && !session.revealed {
                    Some(self.layout(&hint, &self.ipa_fmt, inner_w)?)
                } else {
                    None
                };
                (l, h, hint_l)
            }
        };

        let sentence_opt = match card.front_sentence() {
            Some(sentence) => {
                let width = narrow(sentence_text.is_some());
                let (l, h) = self.layout(sentence, &self.ctx_fmt, width)?;
                let word = find_ignoring_case(sentence, &card.headword)
                    .map(|found| utf16_range(sentence, found));
                Some((l, h, word))
            }
            None => None,
        };

        let mut y = PAD_Y_DIP + meta_h + 8.0 + 2.0 + 12.0; // top meta + progress bar
        let front_y = y;
        match card.card_type {
            CardType::WordToMeaning | CardType::Listening => {
                hits.speak_word = word_text.map(|t| (speak_rect(front_y), t.to_string()));
            }
            CardType::Cloze => {
                hits.speak_sentence =
                    sentence_text.map(|t| (speak_rect(front_y), whole_sentence(t)));
            }
            CardType::MeaningToWord => {}
        }
        y += front_h;
        let ipa_y = y + 2.0;
        if let Some((_, ih)) = &ipa_opt {
            y += 2.0 + ih;
        }
        let sentence_y = y + 8.0;
        if let Some((_, height, _)) = &sentence_opt {
            hits.speak_sentence =
                sentence_text.map(|t| (speak_rect(sentence_y), whole_sentence(t)));
            y = sentence_y + height.max(SPEAK_BTN_H_DIP);
        }

        let mut answer_parts = None;
        let mut rate_intervals = ["10p".into(), "1d".into(), "3d".into(), "15d".into()];

        if !session.revealed {
            y += 14.0;
            hits.reveal_btn = Some(RectF {
                left: PAD_X_DIP,
                top: y,
                right: CARD_W_DIP - PAD_X_DIP,
                bottom: y + REVEAL_BTN_H_DIP,
            });
            y += REVEAL_BTN_H_DIP;
        } else {
            let now = unix_now();
            for (i, r) in [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy]
                .into_iter()
                .enumerate()
            {
                if let Ok(upd) = schedule_review(card, r, now) {
                    rate_intervals[i] = format_interval(upd.scheduled_days, r == Rating::Again);
                }
            }

            let div_y = y + 11.0;
            y = div_y + 10.0;
            let meaning_text = match card.card_type {
                CardType::Cloze => format!("{} — {}", card.headword, card.meaning),
                CardType::MeaningToWord => match &card.ipa {
                    Some(ipa) if !ipa.is_empty() => format!("{}  {}", card.headword, ipa),
                    _ => card.headword.clone(),
                },
                CardType::WordToMeaning | CardType::Listening => card.meaning.clone(),
            };
            // The word card already has its word button on the front.
            let on_front = matches!(
                card.card_type,
                CardType::WordToMeaning | CardType::Listening
            );
            let answer_word = word_text.filter(|_| !on_front);
            let (m_l, m_h) = self.layout(
                &meaning_text,
                &self.meaning_fmt,
                narrow(answer_word.is_some()),
            )?;
            let m_y = y;
            hits.speak_word = hits
                .speak_word
                .take()
                .or_else(|| answer_word.map(|t| (speak_rect(m_y), t.to_string())));
            y += m_h.max(if answer_word.is_some() {
                SPEAK_BTN_H_DIP
            } else {
                0.0
            });

            // The word card already shows its sentence on the front.
            let ctx_opt = if matches!(
                card.card_type,
                CardType::MeaningToWord | CardType::Listening
            ) {
                if let Some(ctx) = &card.context
                    && !ctx.is_empty()
                {
                    let width = narrow(sentence_text.is_some());
                    let (cl, ch) = self.layout(ctx, &self.ctx_fmt, width)?;
                    let cy = y + 4.0;
                    hits.speak_sentence =
                        sentence_text.map(|t| (speak_rect(cy), whole_sentence(t)));
                    y = cy + ch.max(SPEAK_BTN_H_DIP);
                    Some((cl, cy))
                } else {
                    None
                }
            } else {
                None
            };

            y += 12.0;
            let btn_w = (inner_w - RATE_GAP_DIP * 3.0) / 4.0;
            for (i, r) in [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy]
                .into_iter()
                .enumerate()
            {
                let bx = PAD_X_DIP + (i as f32) * (btn_w + RATE_GAP_DIP);
                hits.rate_btns[i] = (
                    r,
                    RectF {
                        left: bx,
                        top: y,
                        right: bx + btn_w,
                        bottom: y + RATE_BTN_H_DIP,
                    },
                );
            }
            hits.has_rates = true;
            y += RATE_BTN_H_DIP;
            answer_parts = Some((div_y, m_l, m_y, ctx_opt));
        }

        let save_error = session
            .save_failed
            .then(|| {
                self.layout(
                    "Chưa lưu được lượt ôn. Bấm đánh giá để thử lại.",
                    &self.ctx_fmt,
                    inner_w,
                )
            })
            .transpose()?;
        let save_error_y = y + 8.0;
        if let Some((_, height)) = &save_error {
            y = save_error_y + height;
        }
        let voice_note = session
            .missing_voice
            .map(|lang| {
                let name = match lang {
                    MissingVoice::English => "Anh",
                    MissingVoice::Chinese => "Trung",
                };
                self.layout(
                    &format!("Chưa có giọng tiếng {name} trên máy này."),
                    &self.ctx_fmt,
                    inner_w,
                )
            })
            .transpose()?;
        let voice_note_y = y + 8.0;
        if let Some((_, height)) = &voice_note {
            let top = voice_note_y + height + 6.0;
            hits.voice_settings_btn = Some(RectF {
                left: PAD_X_DIP,
                top,
                right: PAD_X_DIP + 170.0,
                bottom: top + REVEAL_BTN_H_DIP,
            });
            y = top + REVEAL_BTN_H_DIP;
        }
        let card_h_dip = y + PAD_Y_DIP;
        let pct = (session.index as f32) / (session.cards.len().max(1) as f32);

        self.paint_layered(hwnd, scale, work, card_h_dip, focused, || unsafe {
            let muted = self
                .target
                .CreateSolidColorBrush(&rgba(139, 138, 134, 1.0), None)?;
            let sage = self
                .target
                .CreateSolidColorBrush(&rgba(149, 184, 156, 1.0), None)?;
            let track = self
                .target
                .CreateSolidColorBrush(&rgba(255, 255, 255, 0.08), None)?;
            let primary = self
                .target
                .CreateSolidColorBrush(&rgba(247, 245, 240, 1.0), None)?;
            let body = self
                .target
                .CreateSolidColorBrush(&rgba(230, 228, 222, 1.0), None)?;
            let btn_bg = self
                .target
                .CreateSolidColorBrush(&rgba(255, 255, 255, 0.05), None)?;
            let btn_border = self
                .target
                .CreateSolidColorBrush(&rgba(255, 255, 255, 0.09), None)?;

            // Top meta row.
            self.target.DrawTextLayout(
                Vector2 {
                    x: PAD_X_DIP,
                    y: PAD_Y_DIP,
                },
                &kind_l,
                &sage,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.target.DrawTextLayout(
                Vector2 {
                    x: PAD_X_DIP + inner_w * 0.65 - CLOSE_SPACE_DIP,
                    y: PAD_Y_DIP,
                },
                &count_l,
                &muted,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );

            // Progress bar.
            let bar_y = PAD_Y_DIP + meta_h + 8.0;
            self.target.FillRectangle(
                &D2D_RECT_F {
                    left: PAD_X_DIP,
                    top: bar_y,
                    right: CARD_W_DIP - PAD_X_DIP,
                    bottom: bar_y + 2.0,
                },
                &track,
            );
            if pct > 0.0 {
                self.target.FillRectangle(
                    &D2D_RECT_F {
                        left: PAD_X_DIP,
                        top: bar_y,
                        right: PAD_X_DIP + inner_w * pct,
                        bottom: bar_y + 2.0,
                    },
                    &sage,
                );
            }

            // Front.
            self.target.DrawTextLayout(
                Vector2 {
                    x: PAD_X_DIP,
                    y: front_y,
                },
                &front_l,
                &primary,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            if let Some((ipa_l, _)) = &ipa_opt {
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: ipa_y,
                    },
                    ipa_l,
                    &muted,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            if let Some((l, _, word)) = &sentence_opt {
                // The asked word stands out in its sentence.
                if let Some(range) = *word {
                    l.SetDrawingEffect(&body, range)?;
                    l.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range)?;
                }
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: sentence_y,
                    },
                    l,
                    &muted,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Reveal button OR answer + 4 rating buttons.
            if let Some(r) = hits.reveal_btn {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: r.left,
                        top: r.top,
                        right: r.right,
                        bottom: r.bottom,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                self.target.FillRoundedRectangle(&rr, &sage);
                let on_sage = self.target.CreateSolidColorBrush(&theme::ON_SAGE, None)?;
                let (rl, rh) = self.layout("Hiện đáp án  (Space)", &self.btn_fmt, inner_w)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: r.left,
                        y: r.top + (REVEAL_BTN_H_DIP - rh) / 2.0,
                    },
                    &rl,
                    &on_sage,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            } else if let Some((div_y, m_l, m_y, ctx_opt)) = &answer_parts {
                self.target.DrawLine(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: *div_y,
                    },
                    Vector2 {
                        x: CARD_W_DIP - PAD_X_DIP,
                        y: *div_y,
                    },
                    &track,
                    1.0,
                    None,
                );
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: *m_y,
                    },
                    m_l,
                    &body,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                if let Some((cl, cy)) = ctx_opt {
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: PAD_X_DIP,
                            y: *cy,
                        },
                        cl,
                        &muted,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                let labels = ["1 Quên", "2 Khó", "3 Được", "4 Dễ"];
                for (i, (_, rect)) in hits.rate_btns.iter().enumerate() {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: rect.left,
                            top: rect.top,
                            right: rect.right,
                            bottom: rect.bottom,
                        },
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    let tint = |alpha| {
                        let (r, g, b) = RATE_COLORS[i];
                        self.target
                            .CreateSolidColorBrush(&rgba(r, g, b, alpha), None)
                    };
                    self.target.FillRoundedRectangle(&rr, &tint(0.12)?);
                    self.target
                        .DrawRoundedRectangle(&rr, &tint(0.35)?, 1.0, None);
                    let label = tint(1.0)?;

                    let w = rect.right - rect.left;
                    let (ll, lh) = self.layout(labels[i], &self.rate_lbl_fmt, w)?;
                    let (il, _) = self.layout(&rate_intervals[i], &self.rate_int_fmt, w)?;
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: rect.left,
                            y: rect.top + 5.0,
                        },
                        &ll,
                        &label,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                    self.target.DrawTextLayout(
                        Vector2 {
                            x: rect.left,
                            y: rect.top + 6.0 + lh,
                        },
                        &il,
                        &muted,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
            }

            for (rect, _) in [&hits.speak_word, &hits.speak_sentence]
                .into_iter()
                .flatten()
            {
                let rr = button_shape(*rect);
                self.target.FillRoundedRectangle(&rr, &btn_bg);
                self.target
                    .DrawRoundedRectangle(&rr, &btn_border, 1.0, None);
                self.draw_centered(ICON_SPEAK, &self.icon_fmt, *rect, &body)?;
            }

            if let (Some((layout, _)), Some(rect)) = (&voice_note, hits.voice_settings_btn) {
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: voice_note_y,
                    },
                    layout,
                    &body,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
                let rr = button_shape(rect);
                self.target.FillRoundedRectangle(&rr, &btn_bg);
                self.target
                    .DrawRoundedRectangle(&rr, &btn_border, 1.0, None);
                self.draw_centered("Mở cài đặt giọng nói", &self.btn_fmt, rect, &body)?;
            }

            if let Some((layout, _)) = &save_error {
                let warning = self
                    .target
                    .CreateSolidColorBrush(&rgba(255, 192, 140, 1.0), None)?;
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: save_error_y,
                    },
                    layout,
                    &warning,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            Ok(())
        })?;

        Ok(hits)
    }

    unsafe fn draw_centered(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        rect: RectF,
        brush: &ID2D1SolidColorBrush,
    ) -> WinResult<()> {
        let (l, h) = self.layout(text, fmt, rect.right - rect.left)?;
        let origin = Vector2 {
            x: rect.left,
            y: rect.top + (rect.bottom - rect.top - h) / 2.0,
        };
        unsafe {
            self.target
                .DrawTextLayout(origin, &l, brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        }
        Ok(())
    }

    fn paint_layered<F>(
        &self,
        hwnd: HWND,
        scale: f32,
        work: RECT,
        h_dip: f32,
        focused: bool,
        draw_contents: F,
    ) -> WinResult<()>
    where
        F: FnOnce() -> WinResult<()>,
    {
        let hint = if focused {
            None
        } else {
            Some(self.layout(
                "Bấm vào thẻ để tiếp tục ôn.",
                &self.ctx_fmt,
                CARD_W_DIP - PAD_X_DIP * 2.0,
            )?)
        };
        let hint_gap = 8.0;
        let total_h = h_dip + hint.as_ref().map_or(0.0, |(_, height)| hint_gap + height);
        let width_px = (CARD_W_DIP * scale).ceil() as i32;
        let height_px = (total_h * scale).ceil() as i32;

        unsafe {
            let bg = self
                .target
                .CreateSolidColorBrush(&rgba(18, 19, 22, 0.96), None)?;
            let border_color = if focused {
                rgba(149, 184, 156, 0.85)
            } else {
                rgba(255, 255, 255, 0.16)
            };
            let border = self.target.CreateSolidColorBrush(&border_color, None)?;
            let inactive_brushes = if focused {
                None
            } else {
                Some((
                    self.target
                        .CreateSolidColorBrush(&rgba(18, 19, 22, 0.38), None)?,
                    self.target
                        .CreateSolidColorBrush(&rgba(230, 228, 222, 1.0), None)?,
                ))
            };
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

            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: CARD_W_DIP - 0.5,
                    bottom: total_h - 0.5,
                },
                radiusX: CORNER_RADIUS_DIP,
                radiusY: CORNER_RADIUS_DIP,
            };
            self.target.FillRoundedRectangle(&rr, &bg);

            let draw_res = draw_contents();
            if let (Some((hint, _)), Some((shade, text))) = (&hint, &inactive_brushes) {
                self.target.FillRoundedRectangle(&rr, shade);
                self.target.DrawTextLayout(
                    Vector2 {
                        x: PAD_X_DIP,
                        y: h_dip - PAD_Y_DIP + hint_gap,
                    },
                    hint,
                    text,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
            self.target.DrawRoundedRectangle(&rr, &border, 1.0, None);
            // Above the inactive shade: it works without focusing the card first.
            let close = self
                .target
                .CreateSolidColorBrush(&rgba(230, 228, 222, 0.85), None)?;
            self.draw_centered("\u{e8bb}", &self.icon_fmt, CLOSE_BTN, &close)?;
            let _ = self.target.EndDraw(None, None);

            let pos_x = (work.right - width_px - EDGE_MARGIN_PX).max(work.left + 12);
            let content_height_px = (h_dip * scale).ceil() as i32;
            let centered = work.top + (work.bottom - work.top - content_height_px) / 2;
            let pos_y = centered
                .min(work.bottom - height_px - 12)
                .max(work.top + 12);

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
            draw_res
        }
    }
}

fn speak_rect(top: f32) -> RectF {
    RectF {
        left: CARD_W_DIP - PAD_X_DIP - SPEAK_BTN_W_DIP,
        top,
        right: CARD_W_DIP - PAD_X_DIP,
        bottom: top + SPEAK_BTN_H_DIP,
    }
}

fn button_shape(r: RectF) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        },
        radiusX: 6.0,
        radiusY: 6.0,
    }
}

fn work_area_at(anchor: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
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

/// Runs the passive FSRS review popup window until the user completes or dismisses it.
pub fn run_review_popup(db_path: PathBuf, cards: Vec<Card>) -> Result<(), String> {
    unsafe {
        let class_name = w!("SteepReviewPopup");
        SetLastError(ERROR_SUCCESS);
        let handle = CreateMutexW(None, false, w!("Local\\steep-review-popup"))
            .map_err(|e| format!("review popup instance: {e}"))?;
        let already_open = GetLastError() == ERROR_ALREADY_EXISTS;
        let _instance = OwnedHandle::from_raw_handle(handle.0);
        if let Ok(hwnd) = FindWindowW(class_name, None) {
            let _ = SetForegroundWindow(hwnd);
            return Ok(());
        }
        if already_open {
            return Ok(());
        }

        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinstance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(review_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let mut anchor = POINT::default();
        let _ = GetCursorPos(&mut anchor);
        let work = work_area_at(anchor);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class_name,
            w!("steep review"),
            WS_POPUP,
            work.left,
            work.top,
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
                CoUninitialize();
                return Err(format!("Direct2D init failed: {e}"));
            }
        };

        let empty_rect = RectF {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        let boxed = Box::new(ReviewWindow {
            session: RefCell::new(SessionState {
                db_path,
                cards,
                index: 0,
                revealed: false,
                completed: 0,
                save_failed: false,
                missing_voice: None,
            }),
            renderer,
            hits: RefCell::new(HitTargets {
                reveal_btn: None,
                rate_btns: [
                    (Rating::Again, empty_rect),
                    (Rating::Hard, empty_rect),
                    (Rating::Good, empty_rect),
                    (Rating::Easy, empty_rect),
                ],
                has_rates: false,
                speak_word: None,
                speak_sentence: None,
                voice_settings_btn: None,
            }),
            dpi: Cell::new(dpi),
            anchor,
            focused: Cell::new(false),
            autoplayed: Cell::new(None),
        });
        let raw = Box::into_raw(boxed);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);

        redraw_review(hwnd, &*raw);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Box::from_raw(raw);
        CoUninitialize();
    }
    Ok(())
}

fn redraw_review(hwnd: HWND, st: &ReviewWindow) {
    let session = st.session.borrow();
    if let Ok(hits) = st.renderer.render(
        hwnd,
        st.dpi.get(),
        work_area_at(st.anchor),
        &session,
        st.focused.get(),
    ) {
        *st.hits.borrow_mut() = hits;
    }
    let question = question_to_play(&session, st.focused.get(), st.autoplayed.get());
    drop(session);
    if let Some((card_id, word)) = question {
        st.autoplayed.set(Some(card_id));
        speak(hwnd, st, Some(word));
    }
}

/// A listening card asks its question aloud once, when the popup has focus.
fn question_to_play(
    session: &SessionState,
    focused: bool,
    played: Option<i64>,
) -> Option<(i64, String)> {
    let card = session.cards.get(session.index)?;
    (focused
        && !session.revealed
        && card.card_type == CardType::Listening
        && played != Some(card.id))
    .then(|| (card.id, card.headword.clone()))
}

fn speak(hwnd: HWND, st: &ReviewWindow, text: Option<String>) {
    let Some(text) = text else { return };
    let missing = speak_async(&text).err();
    if st.session.borrow().missing_voice != missing {
        st.session.borrow_mut().missing_voice = missing;
        redraw_review(hwnd, st);
    }
}

fn open_voice_settings(hwnd: HWND) {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:speech"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        // The card stays open, but no longer on top of Settings.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn save_rating(path: &Path, card: &Card, rating: Rating, now: i64) -> Result<Store, String> {
    let update = schedule_review(card, rating, now)?;
    let mut store = Store::open(path)?;
    store.record_review(
        card.id,
        card.reps == 0,
        rating as u8,
        update.stability,
        update.difficulty,
        update.scheduled_days,
        update.next_due_at,
        update.is_lapse,
        now,
    )?;
    Ok(store)
}

fn apply_rating(hwnd: HWND, st: &ReviewWindow, rating: Rating) {
    let now = unix_now();
    let saved = st.session.borrow_mut().rate(rating, now);
    let Some(saved) = saved else { return };
    match saved {
        Ok(store) => {
            if let Ok(summary) =
                store.due_counts(now, DEFAULT_MAX_NEW_PER_DAY, DEFAULT_MAX_REVIEW_PER_DAY)
            {
                let _ = write_edgebar_status(&summary);
            }
        }
        Err(err) => eprintln!("steep: review save failed: {err}"),
    }

    redraw_review(hwnd, st);
}

/// Where the pointer is over the card, at 96 dpi.
fn cursor_in_card(hwnd: HWND, st: &ReviewWindow) -> Option<(f32, f32)> {
    let mut window = RECT::default();
    let mut cursor = POINT::default();
    unsafe {
        GetWindowRect(hwnd, &mut window).ok()?;
        GetCursorPos(&mut cursor).ok()?;
    }
    let scale = st.dpi.get() / 96.0;
    Some((
        (cursor.x - window.left) as f32 / scale,
        (cursor.y - window.top) as f32 / scale,
    ))
}

unsafe extern "system" fn review_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ReviewWindow;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &*ptr };

    match msg {
        WM_REVIEW_REDRAW => {
            redraw_review(hwnd, st);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as f32;
            if new_dpi >= 96.0 {
                st.dpi.set(new_dpi);
                st.renderer.set_dpi(new_dpi);
                let _ = unsafe { PostMessageW(Some(hwnd), WM_REVIEW_REDRAW, WPARAM(0), LPARAM(0)) };
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let focused = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
            if st.focused.replace(focused) != focused {
                let _ = unsafe { PostMessageW(Some(hwnd), WM_REVIEW_REDRAW, WPARAM(0), LPARAM(0)) };
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SETCURSOR => {
            if cursor_in_card(hwnd, st).is_some_and(|(x, y)| st.hits.borrow().over_button(x, y)) {
                unsafe { SetCursor(LoadCursorW(None, IDC_HAND).ok()) };
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // The click that focuses the card does nothing else, unless it is on close.
        WM_MOUSEACTIVATE
            if !st.focused.get()
                && !cursor_in_card(hwnd, st).is_some_and(|(x, y)| CLOSE_BTN.contains(x, y)) =>
        {
            LRESULT(MA_ACTIVATEANDEAT as isize)
        }
        WM_LBUTTONDOWN
            if cursor_in_card(hwnd, st).is_some_and(|(x, y)| CLOSE_BTN.contains(x, y)) =>
        {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_KEYDOWN | WM_LBUTTONDOWN if !st.focused.get() => LRESULT(0),
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let _ = unsafe { DestroyWindow(hwnd) };
                return LRESULT(0);
            }

            let is_done = {
                let s = st.session.borrow();
                s.index >= s.cards.len()
            };
            if is_done {
                if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                return LRESULT(0);
            }

            if vk == KEY_WORD || vk == KEY_SENTENCE {
                if (lparam.0 >> 16) as u32 & KF_REPEAT == 0 {
                    let hits = st.hits.borrow();
                    let button = if vk == KEY_WORD {
                        &hits.speak_word
                    } else {
                        &hits.speak_sentence
                    };
                    let text = button.as_ref().map(|(_, t)| t.clone());
                    drop(hits);
                    speak(hwnd, st, text);
                }
            } else if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
                let mut s = st.session.borrow_mut();
                if !s.revealed {
                    s.revealed = true;
                    drop(s);
                    redraw_review(hwnd, st);
                }
            } else if (b'1' as u16..=b'4' as u16).contains(&vk) {
                if (lparam.0 >> 16) as u32 & KF_REPEAT != 0 {
                    return LRESULT(0);
                }
                let digit = (vk - b'0' as u16) as u8;
                if let Some(r) = Rating::from_digit(digit) {
                    apply_rating(hwnd, st, r);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let is_done = {
                let s = st.session.borrow();
                s.index >= s.cards.len()
            };
            if is_done {
                let _ = unsafe { DestroyWindow(hwnd) };
                return LRESULT(0);
            }

            let scale = st.dpi.get() / 96.0;
            let x = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
            let y = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;

            let hits = st.hits.borrow();
            let clicked = [&hits.speak_word, &hits.speak_sentence]
                .into_iter()
                .flatten()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(_, text)| text.clone());
            if clicked.is_some() {
                drop(hits);
                speak(hwnd, st, clicked);
                return LRESULT(0);
            }
            if hits.voice_settings_btn.is_some_and(|r| r.contains(x, y)) {
                drop(hits);
                open_voice_settings(hwnd);
                return LRESULT(0);
            }
            if let Some(r) = hits.reveal_btn
                && r.contains(x, y)
            {
                drop(hits);
                st.session.borrow_mut().revealed = true;
                redraw_review(hwnd, st);
                return LRESULT(0);
            }
            if hits.has_rates {
                let chosen = hits
                    .rate_btns
                    .iter()
                    .find(|(_, rect)| rect.contains(x, y))
                    .map(|(r, _)| *r);
                drop(hits);
                if let Some(rating) = chosen {
                    apply_rating(hwnd, st, rating);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn utf16_range(text: &str, bytes: std::ops::Range<usize>) -> DWRITE_TEXT_RANGE {
    let units = |s: &str| s.encode_utf16().count() as u32;
    DWRITE_TEXT_RANGE {
        startPosition: units(&text[..bytes.start]),
        length: units(&text[bytes]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_revealed_card_until_grade_is_saved() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("steep-review-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("review.db");
        let now = unix_now();
        let store = Store::open(&path).unwrap();
        store
            .save_cards_for_word("practice", "luyện tập", None, None, "en", now)
            .unwrap();
        let cards = store.due_cards(now, 10, 60, 1).unwrap();
        drop(store);
        let card_id = cards[0].id;
        let mut session = SessionState {
            db_path: path.clone(),
            cards,
            index: 0,
            revealed: true,
            completed: 0,
            save_failed: false,
            missing_voice: None,
        };
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_review BEFORE INSERT ON reviews
             BEGIN SELECT RAISE(ABORT, 'test review write failure'); END;",
        )
        .unwrap();

        assert!(session.rate(Rating::Good, now).unwrap().is_err());
        assert_eq!((session.index, session.completed), (0, 0));
        assert!(session.revealed && session.save_failed);
        let reps = || {
            db.query_row("SELECT reps FROM cards WHERE id = ?1", [card_id], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert_eq!(reps(), 0);

        db.execute_batch("DROP TRIGGER reject_review;").unwrap();
        assert!(session.rate(Rating::Good, now).unwrap().is_ok());
        assert_eq!((session.index, session.completed), (1, 1));
        assert!(!session.revealed && !session.save_failed);
        assert!(session.rate(Rating::Good, now).is_none());
        assert_eq!(reps(), 1);
        let reviews = db
            .query_row("SELECT COUNT(*) FROM reviews", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert_eq!(reviews, 1);

        drop(db);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cards_deleted_while_the_popup_is_open_are_skipped() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("steep-skip-{}-{nanos}", std::process::id()));
        let path = dir.join("review.db");
        let now = unix_now();
        let store = Store::open(&path).unwrap();
        for word in ["gone", "kept", "later"] {
            store
                .save_cards_for_word(word, "nghĩa", None, None, "en", now)
                .unwrap();
        }
        // One card of each, in this order.
        // Late enough for every card of a word to be due.
        let due = store.due_cards(now + 10 * 86_400, 100, 100, 100).unwrap();
        let cards = ["gone", "kept", "gone", "later"]
            .iter()
            .enumerate()
            .map(|(i, word)| {
                let mut of_word = due.iter().filter(|c| c.headword == *word);
                of_word.nth(usize::from(i == 2)).unwrap().clone()
            })
            .collect();
        let mut session = SessionState {
            db_path: path.clone(),
            cards,
            index: 0,
            revealed: true,
            completed: 0,
            save_failed: false,
            missing_voice: None,
        };
        store.delete_cards_for_word("gone", "en").unwrap();

        // Rating a card that is gone moves on without counting it.
        session.rate(Rating::Good, now);
        assert_eq!((session.index, session.completed), (1, 0));
        assert!(!session.revealed && !session.save_failed);
        // The deleted card after this one is not shown at all.
        session.revealed = true;
        assert!(session.rate(Rating::Good, now).unwrap().is_ok());
        assert_eq!((session.index, session.completed), (3, 1));
        assert_eq!(session.cards[session.index].headword, "later");

        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_aloud_only_what_does_not_give_the_answer_away() {
        let card = |card_type| Card {
            id: 1,
            headword: "run".into(),
            meaning: "điều hành".into(),
            ipa: None,
            context: Some("I run a shop.".into()),
            context_source: ContextSource::Source,
            card_type,
            lang: "en".into(),
            stability: None,
            difficulty: None,
            reps: 0,
            lapses: 0,
            due_at: 0,
            last_reviewed_at: None,
            created_at: 0,
        };
        let shown = Some("I run a shop.");
        let both = (Some("run"), shown);
        for (card_type, before, after) in [
            (CardType::WordToMeaning, both, both),
            (CardType::MeaningToWord, (None, None), both),
            (CardType::Cloze, (None, None), both),
            (CardType::Listening, (Some("run"), None), both),
        ] {
            let card = card(card_type);
            assert_eq!(readable(&card, shown, false), before, "{card_type:?}");
            assert_eq!(readable(&card, shown, true), after, "{card_type:?}");
        }
    }

    #[test]
    fn a_listening_card_plays_once_when_focused() {
        let store = Store::open_in_memory().unwrap();
        store
            .save_cards_for_word("run", "chạy", None, None, "en", 0)
            .unwrap();
        let mut cards = store.due_cards(10 * 86_400, 10, 10, 10).unwrap();
        cards.retain(|c| c.card_type == CardType::Listening);
        let id = cards[0].id;
        let mut session = SessionState {
            db_path: PathBuf::new(),
            cards,
            index: 0,
            revealed: false,
            completed: 0,
            save_failed: false,
            missing_voice: None,
        };
        let play = Some((id, "run".to_string()));
        assert_eq!(question_to_play(&session, true, None), play);
        assert_eq!(question_to_play(&session, false, None), None);
        assert_eq!(question_to_play(&session, true, Some(id)), None);
        session.revealed = true;
        assert_eq!(question_to_play(&session, true, None), None);
        session.revealed = false;
        session.cards[0].card_type = CardType::WordToMeaning;
        assert_eq!(question_to_play(&session, true, None), None);
    }

    #[test]
    fn formats_intervals_concisely() {
        assert_eq!(format_interval(0.2, true), "10p");
        assert_eq!(format_interval(1.0, false), "1d");
        assert_eq!(format_interval(3.2, false), "3.2d");
        assert_eq!(format_interval(15.7, false), "16d");
        assert_eq!(format_interval(45.0, false), "1.5th");
    }
}
