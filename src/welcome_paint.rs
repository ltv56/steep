//! Draws the setup window.

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget,
    ID2D1Factory, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory,
    IDWriteFactory,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::w;

use crate::overlay::RectF;
use crate::theme::{self, rgba};
use crate::welcome::{
    Action, BASE_BOX, Download, INNER, KEY_BOX, MODEL_BOX, PAD, PROVIDERS, View, WIDTH,
};

pub(crate) struct Painter {
    dwrite: IDWriteFactory,
    pub(crate) target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
}

impl Painter {
    pub(crate) fn new(dpi: f32) -> windows::core::Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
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

    fn round(&self, r: RectF, radius: f32, fill: D2D1_COLOR_F, line: Option<D2D1_COLOR_F>) {
        let shape = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            },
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

    /// Draws `text` centred vertically in `r`, wrapping at its width.
    fn text(&self, text: &str, size: f32, bold: bool, color: D2D1_COLOR_F, align: Align, r: RectF) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let weight = if bold {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let drawn = || -> windows::core::Result<()> {
            unsafe {
                let format = self.dwrite.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                format.SetTextAlignment(match align {
                    Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                    Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                })?;
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                let layout = self.dwrite.CreateTextLayout(
                    &wide,
                    &format,
                    r.right - r.left,
                    r.bottom - r.top,
                )?;
                self.brush.SetColor(&color);
                self.target.DrawTextLayout(
                    Vector2 {
                        x: r.left,
                        y: r.top,
                    },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
            Ok(())
        };
        if let Err(e) = drawn() {
            eprintln!("steep: draw text: {e}");
        }
    }

    fn button(&self, label: &str, r: RectF, primary: bool) {
        let (fill, line, color) = if primary {
            (theme::SAGE, None, theme::ON_SAGE)
        } else {
            (theme::FILL, Some(theme::LINE), theme::TEXT)
        };
        self.round(r, 9.0, fill, line);
        self.text(label, 13.5, true, color, Align::Center, r);
    }

    /// Draws the window and returns what can be clicked.
    pub(crate) fn paint(&self, view: &View) -> Vec<(RectF, Action)> {
        use Align::{Center, Left};
        let boxed = |[x, y, w, h]: [f32; 4]| rect(x, y, w, h);
        let line = |text: &str, size, color, y, h| {
            self.text(text, size, false, color, Left, rect(PAD, y, INNER, h));
        };
        let mut hits = Vec::new();
        unsafe { self.target.Clear(Some(&theme::BG)) };

        self.text(
            "Chào mừng đến steep",
            20.0,
            true,
            theme::INK,
            Left,
            rect(PAD, 18.0, INNER, 30.0),
        );
        line(
            "Bôi đen chữ ở bất kỳ app nào, rồi nhấn CapsLock hai lần.",
            13.0,
            theme::MUTED,
            52.0,
            22.0,
        );

        self.round(rect(PAD, 92.0, INNER, 40.0), 11.0, theme::FILL, None);
        let half = (INNER - 8.0) / 2.0;
        for (i, label) in ["Offline, miễn phí", "Dùng API key"].iter().enumerate() {
            let tab = rect(PAD + 4.0 + i as f32 * half, 96.0, half, 32.0);
            let on = view.with_key == (i == 1);
            if on {
                self.round(tab, 8.0, rgba(149, 184, 156, 0.20), None);
            }
            let color = if on { theme::INK } else { theme::MUTED };
            self.text(label, 13.0, on, color, Center, tab);
            hits.push((tab, Action::Tab(i == 1)));
        }

        if view.with_key {
            let chip = (INNER - 8.0 * 3.0) / 4.0;
            for (i, provider) in PROVIDERS.iter().enumerate() {
                let r = rect(PAD + i as f32 * (chip + 8.0), 148.0, chip, 32.0);
                let on = view.provider == Some(i);
                let (fill, edge, color) = if on {
                    (rgba(149, 184, 156, 0.14), theme::SAGE, theme::INK)
                } else {
                    (theme::FILL, theme::LINE, theme::MUTED)
                };
                self.round(r, 16.0, fill, Some(edge));
                self.text(provider.name, 13.0, on, color, Center, r);
                hits.push((r, Action::Pick(i)));
            }
            let key = boxed(KEY_BOX);
            self.round(key, 9.0, theme::FIELD, Some(theme::LINE));
            let reveal = rect(key.right - 48.0, key.top, 44.0, key.bottom - key.top);
            let label = if view.revealed { "Ẩn" } else { "Hiện" };
            self.text(label, 12.0, false, theme::MUTED, Center, reveal);
            hits.push((reveal, Action::Reveal));

            let r = boxed(MODEL_BOX);
            line("Model", 12.5, theme::MUTED, r.top, r.bottom - r.top);
            self.round(r, 8.0, theme::FIELD, Some(theme::LINE));
            let list = rect(PAD + 76.0, 270.0, INNER - 76.0, 20.0);
            let service = view.provider.map(|i| PROVIDERS[i].name);
            if let Some(name) = service {
                let text = format!("Xem tên model của {name} ↗");
                self.text(&text, 12.0, false, theme::SAGE, Left, list);
                hits.push((list, Action::ModelList));
            }

            let more = rect(PAD, 296.0, 160.0, 22.0);
            let arrow = if view.advanced { "▾" } else { "▸" };
            self.text(
                &format!("{arrow} Địa chỉ API"),
                12.0,
                false,
                theme::MUTED,
                Left,
                more,
            );
            hits.push((more, Action::Advanced));
            if view.advanced {
                let r = boxed(BASE_BOX);
                self.round(r, 8.0, theme::FIELD, Some(theme::LINE));
            }

            let save = rect(PAD, 362.0, INNER, 36.0);
            self.button("Lưu key", save, true);
            hits.push((save, Action::Save));
            let (note, color) = match &view.error {
                Some(error) => (error.as_str(), rgba(255, 192, 140, 1.0)),
                None if view.saved => (
                    "Đã lưu. Bôi đen một từ rồi nhấn CapsLock hai lần để thử.",
                    theme::SAGE,
                ),
                None if view.has_key => ("Đã có key. Lưu sẽ thay key cũ.", theme::MUTED),
                None => (
                    "Dịch được cả câu. Chữ bạn tra sẽ được gửi tới dịch vụ đã chọn.",
                    theme::MUTED,
                ),
            };
            line(note, 12.0, color, 404.0, 34.0);
        } else {
            self.dictionaries(view, &mut hits);
        }

        line(
            "steep nằm ở khay, cạnh đồng hồ.",
            12.0,
            theme::MUTED,
            446.0,
            22.0,
        );
        let close = rect(WIDTH - PAD - 70.0, 444.0, 70.0, 26.0);
        let done = view.has_key || view.installed;
        let label = if done { "Đóng" } else { "Để sau" };
        self.text(label, 12.5, false, theme::TEXT, Center, close);
        hits.push((close, Action::Close));
        hits
    }

    /// The offline tab: what will be fetched, how far it is, or how it went.
    fn dictionaries(&self, view: &View, hits: &mut Vec<(RectF, Action)>) {
        use Align::Left;
        self.round(
            rect(PAD, 148.0, INNER, 220.0),
            12.0,
            theme::FILL,
            Some(theme::LINE),
        );
        let inside = |y, h| rect(PAD + 18.0, y, INNER - 36.0, h);
        let text = |text: &str, size, color, y, h| {
            self.text(text, size, false, color, Left, inside(y, h));
        };
        self.text(
            "Từ điển Anh và Trung",
            15.0,
            true,
            theme::INK,
            Left,
            inside(160.0, 24.0),
        );
        text(
            "Tra từ ngay trên máy, không gửi gì đi. Chưa dịch được cả câu.",
            13.0,
            theme::MUTED,
            188.0,
            40.0,
        );
        let button = inside(314.0, 36.0);
        match &view.download {
            Some(Download::Running {
                step,
                detail,
                percent,
            }) => {
                text(step, 13.0, theme::TEXT, 232.0, 20.0);
                let bar = inside(258.0, 8.0);
                self.round(bar, 4.0, theme::LINE, None);
                let width = (bar.right - bar.left) * *percent as f32 / 100.0;
                if width >= 8.0 {
                    let filled = RectF {
                        right: bar.left + width,
                        ..bar
                    };
                    self.round(filled, 4.0, theme::SAGE, None);
                }
                text(detail, 12.0, theme::MUTED, 272.0, 20.0);
                self.button("Huỷ", button, false);
                hits.push((button, Action::Cancel));
            }
            Some(Download::Done(installed)) => {
                text(
                    &format!("Đã cài {installed}. Dùng được ngay."),
                    13.0,
                    theme::SAGE,
                    232.0,
                    70.0,
                );
                self.button("Xong", button, true);
                hits.push((button, Action::Close));
            }
            Some(Download::Failed(reason)) => {
                text(
                    &format!("Chưa tải được: {reason}. Kiểm tra mạng rồi thử lại."),
                    12.0,
                    rgba(255, 192, 140, 1.0),
                    232.0,
                    76.0,
                );
                self.button("Thử lại", button, true);
                hits.push((button, Action::Download));
            }
            None => {
                text(
                    "CVDICT khoảng 11 MB và Wiktionary tiếng Việt khoảng 35 MB, giấy phép CC BY-SA 4.0.",
                    12.0,
                    theme::MUTED,
                    232.0,
                    40.0,
                );
                if view.installed {
                    text(
                        "Máy đã có từ điển; tải lại sẽ thay file cùng tên.",
                        12.0,
                        theme::MUTED,
                        276.0,
                        30.0,
                    );
                }
                let label = if view.installed {
                    "Tải lại"
                } else {
                    "Tải từ điển"
                };
                self.button(label, button, true);
                hits.push((button, Action::Download));
            }
        }
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectF {
    RectF {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
