//! Draws the wordbook window.

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows::core::{PCWSTR, Result, w};

use crate::chinese::{detect_tone_from_marked, tone_rgb};
use crate::overlay::RectF;
use crate::review::find_ignoring_case;
use crate::storage::{ContextSource, SenseDetail, WordSummary};
use crate::theme::{self, rgba};
use crate::tts::MissingVoice;
use crate::wordbook::{
    ACTIONS_HEIGHT, Action, FILTER_BOX, FOOT_HEIGHT, Hits, LANGS, LIST_TOP, LIST_WIDTH, ROW_STEP,
    SEARCH_BOX,
};
use crate::wordbook_view::{Confirm, FieldId, Status, View, due_label, memory_level};

const SIDE: D2D1_COLOR_F = rgba(14, 15, 18, 1.0);
const HAIR: D2D1_COLOR_F = rgba(255, 255, 255, 0.05);
const PICKED: D2D1_COLOR_F = rgba(149, 184, 156, 0.12);
const SENTENCE: D2D1_COLOR_F = rgba(169, 167, 161, 1.0);
const PAD: f32 = 24.0;
const CORAL: D2D1_COLOR_F = rgba(224, 142, 121, 1.0);
const ON_CORAL: D2D1_COLOR_F = rgba(29, 13, 9, 1.0);

const UI: PCWSTR = w!("Segoe UI");
const MONO: PCWSTR = w!("Consolas");
/// Ships with Windows.
const ICONS: PCWSTR = w!("Segoe MDL2 Assets");
const ICON_SEARCH: &str = "\u{E721}";
const ICON_CLOSE: &str = "\u{E711}";
const ICON_SPEAK: &str = "\u{E767}";

#[derive(Clone, Copy)]
struct Font {
    family: PCWSTR,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
}

const fn font(size: f32) -> Font {
    Font {
        family: UI,
        size,
        weight: DWRITE_FONT_WEIGHT_NORMAL,
    }
}

const fn bold(size: f32) -> Font {
    Font {
        family: UI,
        size,
        weight: DWRITE_FONT_WEIGHT_SEMI_BOLD,
    }
}

/// The start of a long meaning, enough to know it by.
fn shortened(meaning: &str) -> String {
    match meaning.char_indices().nth(60) {
        Some((end, _)) => format!("{}…", &meaning[..end]),
        None => meaning.to_string(),
    }
}

const fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// What was drawn that the window needs to know.
pub(crate) struct Drawn {
    /// Height of the detail text and of the space it scrolls in.
    pub(crate) detail_height: f32,
    pub(crate) detail_room: f32,
    pub(crate) hits: Hits,
    /// Where the text of the field being edited goes.
    pub(crate) field_area: Option<RectF>,
}

/// How a button stands out.
#[derive(Clone, Copy)]
enum Look {
    Primary,
    /// A primary button with nothing to do.
    Off,
    Plain,
    /// No frame until it is wanted.
    Quiet,
    Danger,
}

pub(crate) struct Painter {
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl Painter {
    pub(crate) fn new(dpi: f32) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // Drawn on the CPU: no video memory for a window that is mostly text.
            let target = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            })?;
            let brush = target.CreateSolidColorBrush(&theme::TEXT, None)?;
            Ok(Self {
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                target,
                brush,
            })
        }
    }

    pub(crate) fn set_dpi(&self, dpi: f32) {
        unsafe { self.target.SetDpi(dpi, dpi) };
    }

    /// Draws a window `(width, height)` big.
    pub(crate) fn paint(
        &self,
        hdc: HDC,
        pixels: &RECT,
        (width, height): (f32, f32),
        view: &View,
    ) -> Result<Drawn> {
        unsafe {
            self.target.BindDC(hdc, pixels)?;
            self.target.BeginDraw();
            self.target.Clear(Some(&theme::BG));
        }
        let mut drawn = Drawn {
            detail_height: 0.0,
            detail_room: height,
            hits: Hits::new(),
            field_area: None,
        };
        let done = if view.words.is_empty() {
            self.empty(width, height)
        } else {
            self.list(height, view, &mut drawn.hits)
                .and_then(|()| self.detail(width, height, view, &mut drawn))
        };
        unsafe { self.target.EndDraw(None, None)? };
        done.map(|()| drawn)
    }

    fn fill(&self, r: RectF, color: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&color);
            self.target.FillRectangle(&d2d_rect(r), &self.brush);
        }
    }

    fn round(&self, r: RectF, radius: f32, fill: D2D1_COLOR_F, line: Option<D2D1_COLOR_F>) {
        let shape = D2D1_ROUNDED_RECT {
            rect: d2d_rect(r),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&fill);
            self.target.FillRoundedRectangle(&shape, &self.brush);
            if let Some(line) = line {
                self.brush.SetColor(&line);
                self.target
                    .DrawRoundedRectangle(&shape, &self.brush, 1.0, None);
            }
        }
    }

    /// Text wrapped at `width`, or cut with an ellipsis if it must stay on one line.
    fn layout(&self, text: &str, font: Font, width: f32, wrap: bool) -> Result<IDWriteTextLayout> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                font.family,
                None,
                font.weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font.size,
                w!(""),
            )?;
            if wrap {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                format.SetTrimming(&trimming, &ellipsis)?;
            }
            self.dwrite
                .CreateTextLayout(&wide, &format, width.max(1.0), 10_000.0)
        }
    }

    fn size(layout: &IDWriteTextLayout) -> Result<(f32, f32)> {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok((metrics.width, metrics.height))
    }

    fn put(&self, layout: &IDWriteTextLayout, x: f32, y: f32, color: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&color);
            self.target.DrawTextLayout(
                Vector2 { x, y },
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// Draws one block of text and returns its size.
    fn text(
        &self,
        text: &str,
        font: Font,
        color: D2D1_COLOR_F,
        (x, y): (f32, f32),
        width: f32,
        wrap: bool,
    ) -> Result<(f32, f32)> {
        let layout = self.layout(text, font, width, wrap)?;
        self.put(&layout, x, y, color);
        Self::size(&layout)
    }

    fn centred(&self, text: &str, font: Font, color: D2D1_COLOR_F, r: RectF) -> Result<()> {
        let layout = self.layout(text, font, r.right - r.left, false)?;
        let (w, h) = Self::size(&layout)?;
        let x = r.left + (r.right - r.left - w) / 2.0;
        let y = r.top + (r.bottom - r.top - h) / 2.0;
        self.put(&layout, x, y, color);
        Ok(())
    }

    /// Draws `body` only inside `area`.
    fn clipped<T>(&self, area: RectF, body: impl FnOnce() -> Result<T>) -> Result<T> {
        unsafe {
            self.target
                .PushAxisAlignedClip(&d2d_rect(area), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        let out = body();
        unsafe { self.target.PopAxisAlignedClip() };
        out
    }

    /// Shows how far a list of `content` height is scrolled in `area`.
    fn scrollbar(&self, area: RectF, scroll: f32, content: f32) {
        let visible = area.bottom - area.top;
        if content <= visible {
            return;
        }
        let length = (visible * visible / content).max(24.0);
        let top = area.top + (visible - length) * scroll / (content - visible);
        self.round(
            rect(area.right - 6.0, top, 4.0, length),
            2.0,
            theme::LINE,
            None,
        );
    }

    fn empty(&self, width: f32, height: f32) -> Result<()> {
        let middle = height / 2.0;
        self.centred(
            "Chưa lưu từ nào.",
            bold(15.0),
            theme::TEXT,
            rect(0.0, middle - 28.0, width, 24.0),
        )?;
        self.centred(
            "Bôi một từ, bấm CapsLock hai lần rồi bấm +.",
            font(13.0),
            theme::MUTED,
            rect(0.0, middle + 2.0, width, 22.0),
        )
    }

    fn list(&self, height: f32, view: &View, hits: &mut Hits) -> Result<()> {
        self.fill(rect(0.0, 0.0, LIST_WIDTH, height), SIDE);
        self.fill(rect(LIST_WIDTH - 1.0, 0.0, 1.0, height), HAIR);
        self.search_box()?;
        self.filter(view, hits)?;
        let foot = height - FOOT_HEIGHT;
        let area = rect(0.0, LIST_TOP, LIST_WIDTH, (foot - LIST_TOP).max(0.0));
        self.clipped(area, || {
            // Only the rows in sight are laid out.
            let first = (view.list_scroll / ROW_STEP) as usize;
            for (row, &index) in view.shown.iter().enumerate().skip(first) {
                let y = LIST_TOP + row as f32 * ROW_STEP - view.list_scroll;
                if y > foot {
                    break;
                }
                let word = &view.words[index];
                self.row(y, word, view.selected == Some(index), view.due_today(word))?;
            }
            if view.shown.is_empty() {
                self.centred(
                    "Không có từ nào khớp.",
                    font(13.0),
                    theme::MUTED,
                    rect(0.0, LIST_TOP + 20.0, LIST_WIDTH, 22.0),
                )?;
            }
            Ok(())
        })?;
        self.scrollbar(area, view.list_scroll, view.shown.len() as f32 * ROW_STEP);

        self.fill(rect(0.0, foot, LIST_WIDTH - 1.0, 1.0), HAIR);
        let listed = view.shown.iter().map(|&i| &view.words[i]);
        let due = listed.filter(|w| view.due_today(w)).count();
        let mut x = 14.0;
        if due > 0 {
            self.round(rect(x, foot + 19.0, 7.0, 7.0), 3.5, theme::SAGE, None);
            x += 14.0;
        }
        let text = if due > 0 {
            format!("{due} từ ôn hôm nay")
        } else {
            format!("{} từ", view.shown.len())
        };
        self.text(
            &text,
            font(11.5),
            theme::MUTED,
            (x, foot + 14.0),
            240.0,
            false,
        )?;
        Ok(())
    }

    /// The frame around the search box; the typing happens in a native control inside it.
    fn search_box(&self) -> Result<()> {
        let [x, y, width, height] = SEARCH_BOX;
        self.round(
            rect(x, y, width, height),
            9.0,
            theme::FIELD,
            Some(theme::LINE),
        );
        let icon = Font {
            family: ICONS,
            ..font(12.0)
        };
        self.centred(
            ICON_SEARCH,
            icon,
            theme::MUTED,
            rect(x + 6.0, y, 20.0, height),
        )
    }

    /// The three language choices, side by side.
    fn filter(&self, view: &View, hits: &mut Hits) -> Result<()> {
        let [x, y, width, height] = FILTER_BOX;
        self.round(rect(x, y, width, height), 9.0, theme::FIELD, None);
        let part = (width - 6.0) / LANGS.len() as f32;
        for (i, (lang, name)) in LANGS.into_iter().enumerate() {
            let area = rect(x + 3.0 + i as f32 * part, y + 3.0, part, height - 6.0);
            let picked = view.lang == lang;
            if picked {
                self.round(area, 7.0, rgba(255, 255, 255, 0.07), None);
            }
            let ink = if picked { theme::INK } else { theme::MUTED };
            let text = format!("{name}  {}", view.count(lang));
            self.centred(&text, font(12.0), ink, area)?;
            hits.push((area, Action::Lang(lang)));
        }
        Ok(())
    }

    fn row(&self, y: f32, word: &WordSummary, picked: bool, due: bool) -> Result<()> {
        if picked {
            self.round(rect(8.0, y, LIST_WIDTH - 16.0, 50.0), 9.0, PICKED, None);
        }
        let zh = word.lang == "zh";
        let (label, fill, ink, size) = match (picked, zh) {
            (true, _) => (
                if zh { "中" } else { "En" },
                theme::SAGE,
                theme::ON_SAGE,
                11.0,
            ),
            (false, true) => (
                "中",
                rgba(212, 178, 106, 0.11),
                rgba(212, 178, 106, 1.0),
                13.0,
            ),
            (false, false) => (
                "En",
                rgba(154, 168, 199, 0.11),
                rgba(174, 187, 216, 1.0),
                11.0,
            ),
        };
        let badge = rect(16.0, y + 10.0, 30.0, 30.0);
        self.round(badge, 8.0, fill, None);
        self.centred(label, bold(size), ink, badge)?;

        let room = LIST_WIDTH - 56.0 - 34.0;
        self.text(
            &word.headword,
            bold(13.5),
            theme::INK,
            (56.0, y + 6.0),
            room,
            false,
        )?;
        // A line break would draw the second line over the next row.
        let meaning = word.meaning.replace(['\r', '\n'], " ");
        self.text(
            &meaning,
            font(12.0),
            theme::MUTED,
            (56.0, y + 26.0),
            room,
            false,
        )?;
        if due {
            self.round(
                rect(LIST_WIDTH - 27.0, y + 21.5, 7.0, 7.0),
                3.5,
                theme::SAGE,
                None,
            );
        }
        Ok(())
    }

    fn detail(&self, width: f32, height: f32, view: &View, drawn: &mut Drawn) -> Result<()> {
        let Some(word) = view.current() else {
            if !view.shown.is_empty() {
                self.centred(
                    "Chọn một từ ở bên trái.",
                    font(13.0),
                    theme::MUTED,
                    rect(LIST_WIDTH, height / 2.0 - 12.0, width - LIST_WIDTH, 24.0),
                )?;
            }
            return Ok(());
        };
        let bar = self.actions(width, height, word, view, &mut drawn.hits)?;
        drawn.detail_room = height - bar;
        let area = rect(LIST_WIDTH, 0.0, width - LIST_WIDTH, drawn.detail_room);
        let x = LIST_WIDTH + PAD;
        let room = width - x - PAD;
        let content = self.clipped(area, || {
            let top = -view.detail_scroll;
            let mut y = top + 18.0;
            // The speaker button sits to the right of the word.
            let speak = rect(x + room - 30.0, y + 6.0, 30.0, 30.0);
            let icon = Font {
                family: ICONS,
                ..font(13.0)
            };
            self.round(speak, 8.0, theme::FILL, Some(theme::LINE));
            self.centred(ICON_SPEAK, icon, theme::TEXT, speak)?;
            Self::clickable(speak, Action::Speak, drawn);
            let title = room - 42.0;
            let (_, h) = self.text(&word.headword, bold(30.0), theme::INK, (x, y), title, true)?;
            y += h;
            if let Some(ipa) = word.ipa.as_deref().filter(|s| !s.is_empty()) {
                y += self.ipa(ipa, &word.lang, (x, y), room)?;
            }
            y += 12.0;
            y += self.stats(word, view, (x, y))? + 16.0;
            if let Some(missing) = view.missing_voice {
                y += self.no_voice(missing, (x, y), room, drawn)? + 14.0;
            }

            if let Some(error) = &view.error {
                y += self.text(error, font(13.0), CORAL, (x, y), room, true)?.1 + 10.0;
            }
            for (index, sense) in view.senses.iter().enumerate() {
                // A word's only meaning goes with the word.
                y +=
                    self.sense(index + 1, sense, &word.headword, (x, y), room, view, drawn)? + 10.0;
            }
            y += 6.0;
            y += self
                .text("GHI CHÚ", font(11.0), theme::MUTED, (x, y), room, false)?
                .1
                + 4.0;
            y += self.note(view, (x, y), room, drawn)?;
            Ok(y + PAD - top)
        })?;
        self.scrollbar(area, view.detail_scroll, content);
        drawn.detail_height = content;
        Ok(())
    }

    /// Says why nothing was read, with the way to fix it. Returns its height.
    fn no_voice(
        &self,
        missing: MissingVoice,
        (x, y): (f32, f32),
        room: f32,
        drawn: &mut Drawn,
    ) -> Result<f32> {
        let name = match missing {
            MissingVoice::English => "Anh",
            MissingVoice::Chinese => "Trung",
        };
        let text = format!("Chưa có giọng tiếng {name} trên máy này.");
        let (_, text_height) = self.text(&text, font(13.0), theme::TEXT, (x, y), room, true)?;
        let label = "Mở cài đặt giọng nói";
        let button = rect(x, y + text_height + 6.0, self.button_width(label)?, 31.0);
        self.round(button, 8.0, theme::FILL, Some(theme::LINE));
        self.centred(label, font(13.0), theme::TEXT, button)?;
        Self::clickable(button, Action::VoiceSettings, drawn);
        Ok(button.bottom - y)
    }

    /// The note, or the room for one. Returns its height.
    fn note(&self, view: &View, (x, y): (f32, f32), room: f32, drawn: &mut Drawn) -> Result<f32> {
        let field = FieldId::Note;
        let note = view.value(field);
        let editor = view.editor.filter(|e| e.field == field);
        let (text, ink) = if note.is_empty() {
            ("Thêm ghi chú…", theme::MUTED)
        } else {
            (note, theme::TEXT)
        };
        let inner = room - 20.0;
        let layout = self.layout(text, font(13.0), inner, true)?;
        let height = editor.map_or(Self::size(&layout)?.1, |e| e.height.max(18.0));
        let area = rect(x, y, room, height + 16.0);
        if editor.is_some() {
            self.editing(area, rect(x + 10.0, y + 8.0, inner, height), drawn);
        } else {
            self.round(area, 8.0, rgba(255, 255, 255, 0.025), None);
            self.put(&layout, x + 10.0, y + 8.0, ink);
        }
        Self::clickable(area, Action::Edit(field), drawn);
        Ok(area.bottom - area.top)
    }

    /// The frame of a field that has the text box over it; `text` is where the box goes.
    fn editing(&self, area: RectF, text: RectF, drawn: &mut Drawn) {
        let line = rgba(149, 184, 156, 0.5);
        self.round(area, 8.0, theme::FIELD, Some(line));
        // The box is a window of its own, so it must stay inside the detail.
        let inside = RectF {
            top: text.top.max(0.0),
            bottom: text.bottom.min(drawn.detail_room),
            ..text
        };
        drawn.field_area = (inside.bottom > inside.top).then_some(inside);
    }

    /// A part of the detail that takes clicks where it is in sight.
    fn clickable(area: RectF, action: Action, drawn: &mut Drawn) {
        if area.bottom > 0.0 && area.top < drawn.detail_room {
            drawn.hits.push((area, action));
        }
    }

    /// The bar of buttons under the detail, or the question it asks. Returns its height.
    fn actions(
        &self,
        width: f32,
        height: f32,
        word: &WordSummary,
        view: &View,
        hits: &mut Hits,
    ) -> Result<f32> {
        let (left, right) = (LIST_WIDTH + 20.0, width - 20.0);
        let Some(confirm) = view.confirm else {
            // Why a save failed takes a line of its own above the buttons.
            let failed = match &view.status {
                Some(Status::Failed(why)) => {
                    Some(self.layout(why, font(12.0), right - left, true)?)
                }
                _ => None,
            };
            let extra = match &failed {
                Some(layout) => Self::size(layout)?.1 + 4.0,
                None => 0.0,
            };
            let top = height - ACTIONS_HEIGHT - extra;
            self.fill(rect(LIST_WIDTH, top, width - LIST_WIDTH, 1.0), HAIR);
            if let Some(layout) = &failed {
                self.put(layout, left, top + 8.0, CORAL);
            }
            let buttons = top + extra + 11.0;
            let look = if view.dirty() {
                Look::Primary
            } else {
                Look::Off
            };
            let save = rect(left, buttons, 84.0, 31.0);
            self.draw_button(save, "Lưu", look, Action::Save, hits)?;
            if matches!(view.status, Some(Status::Saved)) {
                let at = (save.right + 12.0, buttons + 7.0);
                self.text("Đã lưu", font(12.0), theme::SAGE, at, 100.0, false)?;
            }
            let delete = ("Xoá từ", Look::Quiet, Action::DeleteWord);
            self.button(delete, right, buttons, hits)?;
            return Ok(ACTIONS_HEIGHT + extra);
        };
        let delete = |question: String, cards: usize| {
            (
                format!("{question} Mất {cards} thẻ và lịch ôn, không hoàn tác được."),
                format!("Xoá {cards} thẻ"),
                "Giữ lại",
            )
        };
        let (text, yes, no) = match confirm {
            Confirm::Word => delete(format!("Xoá từ “{}”?", word.headword), word.card_count),
            Confirm::Sense(id) => {
                let sense = view.senses.iter().find(|s| s.sense == id);
                let (meaning, cards) = sense.map_or(("", 0), |s| (s.meaning.as_str(), s.cards));
                delete(format!("Xoá nghĩa “{}”?", shortened(meaning)), cards)
            }
            Confirm::Close => (
                format!("Còn chữ chưa lưu ở “{}”. Đóng thì mất.", word.headword),
                "Đóng, bỏ thay đổi".to_string(),
                "Ở lại",
            ),
        };
        // The buttons move under the question when it would be squeezed beside them.
        let buttons = self.button_width(no)? + self.button_width(&yes)? + 8.0;
        let beside = right - left - buttons - 14.0;
        let stacked = beside < 240.0;
        let layout = self.layout(
            &text,
            font(12.5),
            if stacked { right - left } else { beside },
            true,
        )?;
        let text_height = Self::size(&layout)?.1;
        let bar = if stacked {
            text_height + 52.0
        } else {
            (text_height + 20.0).max(ACTIONS_HEIGHT)
        };
        let top = height - bar;
        let across = rect(LIST_WIDTH, top, width - LIST_WIDTH, bar);
        self.fill(across, rgba(224, 142, 121, 0.08));
        self.fill(
            rect(LIST_WIDTH, top, width - LIST_WIDTH, 1.0),
            rgba(224, 142, 121, 0.25),
        );
        let text_top = if stacked {
            top + 9.0
        } else {
            top + (bar - text_height) / 2.0
        };
        self.put(&layout, left, text_top, theme::TEXT);
        let button_top = if stacked {
            top + bar - 40.0
        } else {
            top + (bar - 31.0) / 2.0
        };
        let at = self.button(
            (&yes, Look::Danger, Action::Confirm),
            right,
            button_top,
            hits,
        )?;
        let keep = (no, Look::Plain, Action::Keep);
        self.button(keep, at - 8.0, button_top, hits)?;
        Ok(bar)
    }

    fn button_width(&self, label: &str) -> Result<f32> {
        let layout = self.layout(label, font(13.0), 300.0, false)?;
        Ok(Self::size(&layout)?.0 + 26.0)
    }

    /// A button that ends at `right`. Returns where it starts.
    fn button(
        &self,
        (label, look, action): (&str, Look, Action),
        right: f32,
        top: f32,
        hits: &mut Hits,
    ) -> Result<f32> {
        let width = self.button_width(label)?;
        let area = rect(right - width, top, width, 31.0);
        self.draw_button(area, label, look, action, hits)?;
        Ok(area.left)
    }

    fn draw_button(
        &self,
        area: RectF,
        label: &str,
        look: Look,
        action: Action,
        hits: &mut Hits,
    ) -> Result<()> {
        let ink = match look {
            Look::Primary => {
                self.round(area, 8.0, theme::SAGE, None);
                theme::ON_SAGE
            }
            Look::Off => {
                self.round(area, 8.0, theme::FILL, None);
                theme::MUTED
            }
            Look::Plain => {
                self.round(area, 8.0, theme::FILL, Some(theme::LINE));
                theme::TEXT
            }
            Look::Quiet => theme::MUTED,
            Look::Danger => {
                self.round(area, 8.0, CORAL, None);
                ON_CORAL
            }
        };
        self.centred(label, font(13.0), ink, area)?;
        if !matches!(look, Look::Off) {
            hits.push((area, action));
        }
        Ok(())
    }

    /// Pinyin keeps the popup's tone colours.
    fn ipa(&self, ipa: &str, lang: &str, (x, y): (f32, f32), room: f32) -> Result<f32> {
        let mono = Font {
            family: MONO,
            ..font(12.5)
        };
        let layout = self.layout(ipa, mono, room, true)?;
        if lang == "zh" {
            let mut start = 0u32;
            for part in ipa.split_inclusive([' ', '·']) {
                let syllable = part.trim_end_matches([' ', '·']);
                let length = syllable.encode_utf16().count() as u32;
                if length > 0 {
                    let (r, g, b) = tone_rgb(detect_tone_from_marked(syllable));
                    unsafe {
                        let brush = self
                            .target
                            .CreateSolidColorBrush(&rgba(r, g, b, 1.0), None)?;
                        let range = DWRITE_TEXT_RANGE {
                            startPosition: start,
                            length,
                        };
                        layout.SetDrawingEffect(&brush, range)?;
                    }
                }
                start += part.encode_utf16().count() as u32;
            }
        }
        self.put(&layout, x, y, theme::MUTED);
        Ok(Self::size(&layout)?.1)
    }

    /// The due day, the number of cards and the memory bars, on one line.
    fn stats(&self, word: &WordSummary, view: &View, (x, y): (f32, f32)) -> Result<f32> {
        let chip = |text: &str, x: f32, now: bool| -> Result<f32> {
            let layout = self.layout(text, font(12.0), 300.0, false)?;
            let width = Self::size(&layout)?.0 + 20.0;
            let (fill, ink) = if now {
                (rgba(149, 184, 156, 0.14), rgba(188, 216, 194, 1.0))
            } else {
                (theme::FILL, theme::MUTED)
            };
            self.round(rect(x, y, width, 22.0), 11.0, fill, None);
            self.put(&layout, x + 10.0, y + 3.0, ink);
            Ok(x + width + 8.0)
        };
        let due = format!(
            "Ôn {}",
            due_label(word.due_at, view.now, view.utc_offset_secs)
        );
        let mut at = chip(&due, x, view.due_today(word))?;
        at = chip(&format!("{} thẻ", word.card_count), at, false)? + 6.0;

        let (bars, name) = memory_level(word.stability);
        for i in 0..4 {
            let color = if i < bars { theme::SAGE } else { theme::LINE };
            self.round(
                rect(at + i as f32 * 21.0, y + 8.5, 18.0, 5.0),
                2.5,
                color,
                None,
            );
        }
        self.text(
            name,
            font(12.0),
            theme::MUTED,
            (at + 92.0, y + 3.0),
            120.0,
            false,
        )?;
        Ok(22.0)
    }

    /// One numbered meaning with its sentence, in a box. Returns the box height.
    #[allow(clippy::too_many_arguments)]
    fn sense(
        &self,
        number: usize,
        sense: &SenseDetail,
        headword: &str,
        (x, y): (f32, f32),
        room: f32,
        view: &View,
        drawn: &mut Drawn,
    ) -> Result<f32> {
        // A word's only meaning goes with the word.
        let cross = view.senses.len() > 1;
        let left = x + 46.0;
        let inner = room - 46.0 - if cross { 40.0 } else { 14.0 };
        let field = FieldId::Meaning(sense.sense);
        let editor = view.editor.filter(|e| e.field == field);
        let meaning = self.layout(view.value(field), font(14.5), inner, true)?;
        let meaning_height = editor.map_or(Self::size(&meaning)?.1, |e| e.height.max(19.0));

        let sentence = match &sense.sentence {
            None => None,
            Some(text) => {
                let layout = self.layout(text, font(13.0), inner - 12.0, true)?;
                if let Some(found) = find_ignoring_case(text, headword) {
                    let range = DWRITE_TEXT_RANGE {
                        startPosition: text[..found.start].encode_utf16().count() as u32,
                        length: text[found].encode_utf16().count() as u32,
                    };
                    unsafe {
                        layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range)?;
                        let ink = self.target.CreateSolidColorBrush(&theme::INK, None)?;
                        layout.SetDrawingEffect(&ink, range)?;
                    }
                }
                let height = Self::size(&layout)?.1;
                Some((layout, height))
            }
        };
        let label = (sense.sentence.is_some() && sense.source == ContextSource::AiExample)
            .then(|| self.layout("AI Example", font(11.0), inner, false))
            .transpose()?;

        let mut height = 12.0 + meaning_height + 14.0;
        if let Some((_, h)) = &sentence {
            height += 6.0 + h;
        }
        if label.is_some() {
            height += 17.0;
        }
        self.round(rect(x, y, room, height), 12.0, theme::FILL, Some(HAIR));
        let dot = rect(x + 14.0, y + 12.0, 20.0, 20.0);
        self.round(dot, 10.0, rgba(149, 184, 156, 0.14), None);
        self.centred(&number.to_string(), bold(11.0), theme::SAGE, dot)?;
        // The box takes clicks a little around the text.
        let frame = rect(left - 6.0, y + 9.0, inner + 12.0, meaning_height + 6.0);
        if editor.is_some() {
            self.editing(frame, rect(left, y + 12.0, inner, meaning_height), drawn);
        } else {
            self.put(&meaning, left, y + 12.0, theme::INK);
        }
        Self::clickable(frame, Action::Edit(field), drawn);
        if cross {
            let area = rect(x + room - 36.0, y + 9.0, 26.0, 26.0);
            let icon = Font {
                family: ICONS,
                ..font(10.0)
            };
            self.centred(ICON_CLOSE, icon, theme::MUTED, area)?;
            Self::clickable(area, Action::DeleteSense(sense.sense), drawn);
        }
        let mut at = y + 12.0 + meaning_height + 6.0;
        if let Some((layout, h)) = &sentence {
            self.fill(rect(left, at, 2.0, *h), rgba(149, 184, 156, 0.4));
            self.put(layout, left + 12.0, at, SENTENCE);
            at += h;
        }
        if let Some(label) = &label {
            self.put(label, left + 12.0, at + 2.0, theme::MUTED);
        }
        Ok(height)
    }
}
