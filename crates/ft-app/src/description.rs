//! Отрисовка описания задачи: заголовки, списки, таблицы, код, картинки.
//!
//! Разметка разбирается в [`ft_wiki`], здесь она превращается в элементы egui.
//! Картинки берутся из общего кеша изображений по ключу, который строит
//! [`image_key`]; ключ не зависит от адреса, поэтому смена подписанной ссылки
//! не сбрасывает кеш.

use std::collections::HashMap;
use std::ops::Range;

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, TextFormat, Ui, Vec2,
};
use ft_core::{Attachment, IssueKey};
use ft_wiki::{Block, Inline, ListItem};

use crate::theme::*;

// Ключи кеша и разбор адресов картинок живут в `attachments`: те же ключи
// нужны плиткам вложений и окну просмотра.
pub use crate::attachments::{attachment_id_from_source, image_key};

/// Что нужно отрисовке, кроме самого текста.
pub struct DescriptionContext<'a> {
    pub issue: &'a IssueKey,
    pub attachments: &'a [Attachment],
    /// Загруженные картинки: обложки и изображения из описания.
    pub images: &'a HashMap<String, egui::TextureHandle>,
}

/// Рисует разметку и возвращает номер вложения, по картинке которого щёлкнули.
pub fn show(ui: &mut Ui, text: &str, context: &DescriptionContext<'_>) -> Option<u64> {
    let document = ft_wiki::parse(text);
    blocks(ui, &document.blocks, context)
}

fn blocks(ui: &mut Ui, blocks: &[Block], context: &DescriptionContext<'_>) -> Option<u64> {
    let mut clicked = None;
    for block in blocks {
        if let Some(id) = block_view(ui, block, context) {
            clicked = Some(id);
        }
        ui.add_space(6.0);
    }
    clicked
}

fn block_view(ui: &mut Ui, block: &Block, context: &DescriptionContext<'_>) -> Option<u64> {
    match block {
        Block::Heading { level, content } => {
            let size = match level {
                1 => 20.0,
                2 => 17.0,
                3 => 15.5,
                _ => 14.0,
            };
            ui.add_space(4.0);
            inline(ui, content, Style::heading(size));
        }
        Block::Paragraph(content) => {
            inline(ui, content, Style::body());
        }
        Block::List { ordered, items } => {
            list(ui, *ordered, items, context);
        }
        Block::Quote(inner) => {
            Frame::NONE
                .fill(BG)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let bar = Vec2::new(3.0, ui.available_height());
                        let (rect, _) = ui.allocate_exact_size(bar, Sense::hover());
                        ui.painter().rect_filled(rect, CornerRadius::same(2), MUTED);
                        ui.vertical(|ui| blocks(ui, inner, context));
                    });
                });
        }
        Block::Code(code) => {
            Frame::NONE
                .fill(BG)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(code).font(mono(12.0)).color(TEXT));
                });
        }
        Block::Rule => {
            ui.add_space(2.0);
            ui.separator();
        }
        Block::Table(rows) => table(ui, rows),
        Block::Image { source, alt, width } => {
            return image(ui, source, alt, *width, context);
        }
    }

    None
}

fn list(ui: &mut Ui, ordered: bool, items: &[ListItem], context: &DescriptionContext<'_>) {
    for (index, item) in items.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(8.0 * f32::from(item.depth));
            let marker = if ordered {
                format!("{}.", index + 1)
            } else {
                "•".to_owned()
            };
            ui.label(RichText::new(marker).font(regular(13.0)).color(MUTED));
            ui.vertical(|ui| inline(ui, &item.content, Style::body()));
        });
    }
    let _ = context;
}

fn table(ui: &mut Ui, rows: &[Vec<Vec<Inline>>]) {
    if rows.is_empty() {
        return;
    }

    egui::Grid::new(ui.next_auto_id())
        .num_columns(rows[0].len())
        .spacing(Vec2::new(16.0, 6.0))
        .show(ui, |ui| {
            for (row_index, row) in rows.iter().enumerate() {
                for cell in row {
                    let style = if row_index == 0 {
                        Style::strong_body()
                    } else {
                        Style::body()
                    };
                    ui.vertical(|ui| inline(ui, cell, style));
                }
                ui.end_row();
            }
        });
}

fn image(
    ui: &mut Ui,
    source: &str,
    alt: &str,
    width: Option<u32>,
    context: &DescriptionContext<'_>,
) -> Option<u64> {
    let texture = attachment_id_from_source(source)
        .filter(|id| {
            context
                .attachments
                .iter()
                .any(|attachment| attachment.id == id.to_string())
        })
        .and_then(|id| {
            context
                .images
                .get(&image_key(context.issue, &id.to_string()))
        });

    let Some(texture) = texture else {
        placeholder(ui, alt);
        return None;
    };

    let native = texture.resolution_vec2();
    let limit = width
        .map(|width| width as f32)
        .unwrap_or(f32::INFINITY)
        .min(ui.available_width());
    let scale = if native.x > limit {
        limit / native.x
    } else {
        1.0
    };

    // Картинка кликабельна: открывает окно просмотра вложения.
    let response = ui
        .add(
            egui::Image::new(texture)
                .fit_to_exact_size(native * scale)
                .sense(Sense::click()),
        )
        .on_hover_text("Открыть превью");

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if response.clicked() {
        return attachment_id_from_source(source);
    }

    None
}

/// Заглушка на месте ещё не загруженной картинки.
fn placeholder(ui: &mut Ui, alt: &str) {
    Frame::NONE
        .fill(BG)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(if alt.is_empty() {
                        "картинка"
                    } else {
                        alt
                    })
                    .font(regular(12.0))
                    .color(MUTED),
                );
            });
        });
}

/// Оформление строчного текста на текущем уровне вложенности.
#[derive(Clone, Copy)]
struct Style {
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    highlight: bool,
    color: Color32,
    code: bool,
}

impl Style {
    fn body() -> Self {
        Self {
            size: 13.0,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            highlight: false,
            color: TEXT,
            code: false,
        }
    }

    fn strong_body() -> Self {
        Self {
            bold: true,
            ..Self::body()
        }
    }

    fn heading(size: f32) -> Self {
        Self {
            size,
            bold: true,
            ..Self::body()
        }
    }

    fn format(&self) -> TextFormat {
        let font = if self.code {
            mono(self.size - 0.5)
        } else if self.bold {
            bold(self.size)
        } else {
            regular(self.size)
        };

        TextFormat {
            font_id: font,
            color: if self.code { ACCENT } else { self.color },
            italics: self.italic,
            underline: if self.underline {
                Stroke::new(1.0, self.color)
            } else {
                Stroke::NONE
            },
            strikethrough: if self.strike {
                Stroke::new(1.0, self.color)
            } else {
                Stroke::NONE
            },
            background: if self.code {
                Color32::from_rgb(0xEC, 0xF0, 0xF7)
            } else if self.highlight {
                Color32::from_rgb(0xFF, 0xF3, 0xB8)
            } else {
                Color32::TRANSPARENT
            },
            ..Default::default()
        }
    }
}

/// Рисует строку и открывает ссылки по клику.
fn inline(ui: &mut Ui, inlines: &[Inline], style: Style) {
    let mut job = egui::text::LayoutJob::default();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut chars = 0;

    append(&mut job, &mut links, &mut chars, inlines, style);

    if job.text.is_empty() {
        return;
    }

    job.wrap.max_width = ui.available_width();
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());

    ui.painter().galley(rect.min, galley.clone(), TEXT);

    if response.hovered() && !links.is_empty() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if response.clicked() {
        if let Some(position) = response.interact_pointer_pos() {
            let cursor = galley.cursor_from_pos(position - rect.min);
            let index = cursor.index.0;
            if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&index)) {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }
}

fn append(
    job: &mut egui::text::LayoutJob,
    links: &mut Vec<(Range<usize>, String)>,
    chars: &mut usize,
    inlines: &[Inline],
    style: Style,
) {
    let format = style.format();

    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                job.append(text, 0.0, format.clone());
                *chars += text.chars().count();
            }
            Inline::Bold(inner) => append(
                job,
                links,
                chars,
                inner,
                Style {
                    bold: true,
                    ..style
                },
            ),
            Inline::Italic(inner) => append(
                job,
                links,
                chars,
                inner,
                Style {
                    italic: true,
                    ..style
                },
            ),
            Inline::Underline(inner) => append(
                job,
                links,
                chars,
                inner,
                Style {
                    underline: true,
                    ..style
                },
            ),
            Inline::Strike(inner) => append(
                job,
                links,
                chars,
                inner,
                Style {
                    strike: true,
                    ..style
                },
            ),
            Inline::Highlight(inner) => append(
                job,
                links,
                chars,
                inner,
                Style {
                    highlight: true,
                    ..style
                },
            ),
            Inline::Code(code) => {
                job.append(
                    code,
                    0.0,
                    Style {
                        code: true,
                        ..style
                    }
                    .format(),
                );
                *chars += code.chars().count();
            }
            Inline::Link { url, content } => {
                let start = *chars;
                let link_style = Style {
                    color: ACCENT,
                    underline: true,
                    ..style
                };
                append(job, links, chars, content, link_style);
                links.push((start..*chars, url.clone()));
            }
            Inline::Image { alt, .. } => {
                // Картинка посреди строки показывается пометкой: настоящий
                // размер в тексте всё равно не сохранить.
                let label = if alt.is_empty() {
                    "картинка"
                } else {
                    alt
                };
                job.append(&format!("[{label}]"), 0.0, format.clone());
                *chars += label.chars().count() + 2;
            }
            Inline::LineBreak => {
                job.append("\n", 0.0, format.clone());
                *chars += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_id_is_taken_from_relative_source() {
        assert_eq!(
            attachment_id_from_source("/ajax/v2/attachments/1311?inline=true"),
            Some(1311)
        );
        assert_eq!(
            attachment_id_from_source(
                "https://api.tracker.yandex.net/v3/issues/A-1/attachments/42/image.png"
            ),
            Some(42)
        );
    }

    #[test]
    fn source_without_attachment_gives_none() {
        assert_eq!(
            attachment_id_from_source("https://example/картинка.png"),
            None
        );
        assert_eq!(attachment_id_from_source("/ajax/v2/attachments/"), None);
    }

    #[test]
    fn image_key_is_stable_for_issue() {
        let key = IssueKey::parse("ARCHGAN-5").expect("ключ корректен");
        assert_eq!(image_key(&key, "1311"), "inline:ARCHGAN-5:1311");
    }
}
