//! Отрисовка описания задачи: заголовки, списки, таблицы, код, картинки.
//!
//! Разметка разбирается в [`ft_wiki`], здесь она превращается в элементы egui.
//! Картинки берутся из общего кеша изображений по ключу, который строит
//! [`image_key`]; ключ не зависит от адреса, поэтому смена подписанной ссылки
//! не сбрасывает кеш.

use std::collections::HashMap;
use std::ops::Range;

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke, TextFormat,
    Ui, Vec2,
};
use ft_core::{Attachment, IssueKey};
use ft_wiki::{
    Block, BlockAlign, BlockBorder, BlockBorderColor, DesignBlockStyle, Document, Inline, ListItem,
};

use crate::theme::*;

// Ключи кеша и разбор адресов картинок живут в `attachments`: те же ключи
// нужны плиткам вложений и окну просмотра.
pub use crate::attachments::attachment_id_from_source;

/// Что нужно отрисовке, кроме самого текста.
pub struct DescriptionContext<'a> {
    pub issue: &'a IssueKey,
    pub attachments: &'a [Attachment],
    /// Загруженные картинки: обложки и изображения из описания.
    pub images: &'a HashMap<String, egui::TextureHandle>,
    /// К какому тексту относится разметка: описание или конкретный
    /// комментарий. Вместе с путём блока даёт стабильный id для ката.
    pub scope: egui::Id,
}

/// Рисует разметку и возвращает номер вложения, по картинке которого щёлкнули.
pub fn show(ui: &mut Ui, document: &Document, context: &DescriptionContext<'_>) -> Option<u64> {
    blocks(ui, &document.blocks, context, &mut Vec::new())
}

fn blocks(
    ui: &mut Ui,
    blocks: &[Block],
    context: &DescriptionContext<'_>,
    path: &mut Vec<usize>,
) -> Option<u64> {
    let mut clicked = None;
    for (index, block) in blocks.iter().enumerate() {
        path.push(index);
        if let Some(id) = block_view(ui, block, context, path) {
            clicked = Some(id);
        }
        path.pop();
        ui.add_space(6.0);
    }
    clicked
}

fn block_view(
    ui: &mut Ui,
    block: &Block,
    context: &DescriptionContext<'_>,
    path: &mut Vec<usize>,
) -> Option<u64> {
    match block {
        Block::Heading { level, content } => {
            let size = match level {
                1 => 20.0,
                2 => 17.0,
                3 => 15.5,
                _ => 14.0,
            };
            ui.add_space(4.0);
            inline(ui, content, Style::heading(size), context);
        }
        Block::Paragraph(content) => {
            return paragraph(ui, content, context);
        }
        Block::List { ordered, items } => {
            return list(ui, *ordered, items, context);
        }
        Block::Quote(inner) => {
            return Frame::NONE
                .fill(BG())
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let bar = Vec2::new(3.0, ui.available_height());
                        let (rect, _) = ui.allocate_exact_size(bar, Sense::hover());
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(2), MUTED());
                        ui.vertical(|ui| blocks(ui, inner, context, path)).inner
                    })
                    .inner
                })
                .inner;
        }
        Block::Code(code) => {
            Frame::NONE
                .fill(BG())
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(code).font(mono(12.0)).color(TEXT()));
                });
        }
        Block::Rule => {
            ui.add_space(2.0);
            ui.separator();
        }
        Block::Table(rows) => {
            return table(ui, rows, context);
        }
        Block::Image { source, alt, width } => {
            return image(ui, source, alt, *width, context);
        }
        Block::Cut { title, content } => {
            return cut(ui, title, content, context, path);
        }
        Block::DesignBlock { style, content } => {
            return design_block(ui, style, content, context, path);
        }
    }

    None
}

/// Кат YFM: строка-заголовок со стрелкой и сворачиваемое содержимое.
///
/// Состояние лежит в памяти egui по id документа и пути блока: тогда у
/// одинаковых катов в разных комментариях оно своё, а перерисовка его не
/// сбрасывает.
fn cut(
    ui: &mut Ui,
    title: &[Inline],
    content: &[Block],
    context: &DescriptionContext<'_>,
    path: &mut Vec<usize>,
) -> Option<u64> {
    let state_id = egui::Id::unique(("yfm-cut", context.scope, path.as_slice()));
    let mut open = ui
        .data(|data| data.get_temp::<bool>(state_id))
        .unwrap_or(false);

    let mut job = egui::text::LayoutJob::default();
    let mut targets = Targets::default();
    let mut chars = 0;
    append(
        &mut job,
        &mut targets,
        &mut chars,
        title,
        Style::body(),
        context,
    );
    let arrow_width = 22.0;
    let available = ui.available_width();
    job.wrap.max_width = (available - arrow_width).max(40.0);
    let galley = ui.painter().layout_job(job);
    let height = (galley.size().y + 6.0).max(24.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(available, height), Sense::click());

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let painter = ui.painter();
    if response.hovered() || open {
        painter.rect_filled(
            rect,
            CornerRadius::same(4),
            if open { ACCENT_SOFT() } else { GHOST() },
        );
    }

    let center = egui::pos2(rect.left() + 10.0, rect.center().y);
    let arrow = if open {
        vec![
            center + Vec2::new(-4.0, -2.0),
            center + Vec2::new(4.0, -2.0),
            center + Vec2::new(0.0, 3.0),
        ]
    } else {
        vec![
            center + Vec2::new(-3.0, -4.0),
            center + Vec2::new(3.0, 0.0),
            center + Vec2::new(-3.0, 4.0),
        ]
    };
    let arrow_color = if response.hovered() || open {
        ACCENT()
    } else {
        MUTED()
    };
    painter.add(egui::Shape::convex_polygon(
        arrow,
        arrow_color,
        Stroke::NONE,
    ));
    painter.galley(
        egui::pos2(
            rect.left() + arrow_width,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        TEXT(),
    );

    if response.clicked() {
        open = !open;
        ui.data_mut(|data| data.insert_temp(state_id, open));
    }
    if !open {
        return None;
    }

    ui.indent(state_id.with("content"), |ui| {
        blocks(ui, content, context, path)
    })
    .inner
}

/// Блок оформления YFM: рамка с отступами, цветом и выравниванием.
fn design_block(
    ui: &mut Ui,
    style: &DesignBlockStyle,
    content: &[Block],
    context: &DescriptionContext<'_>,
    path: &mut Vec<usize>,
) -> Option<u64> {
    let available = ui.available_width().max(40.0);
    let desired = style
        .width
        .map(|width| width as f32)
        .unwrap_or(available)
        .clamp(40.0, available);
    let padding = f32::from(style.padding);
    let border = if style.border == BlockBorder::None {
        0.0
    } else {
        f32::from(style.border_size.max(1))
    };
    let inset = padding + border;
    let content_width = (desired - inset * 2.0).max(20.0);
    let leading = match style.align {
        BlockAlign::Left => 0.0,
        BlockAlign::Center => (available - desired) / 2.0,
        BlockAlign::Right => available - desired,
    }
    .max(0.0);

    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if leading > 0.0 {
            ui.add_space(leading);
        }
        let frame = Frame::NONE
            .fill(BG())
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::same(inset.round() as i8))
            .show(ui, |ui| {
                ui.set_width(content_width);
                ui.vertical(|ui| blocks(ui, content, context, path)).inner
            });
        paint_design_block_border(ui.painter(), frame.response.rect, style);
        clicked = frame.inner;
    });
    clicked
}

fn paint_design_block_border(painter: &egui::Painter, rect: egui::Rect, style: &DesignBlockStyle) {
    if style.border == BlockBorder::None {
        return;
    }
    let color = match style.border_color {
        BlockBorderColor::Default => TEXT(),
        BlockBorderColor::Info => ACCENT(),
        BlockBorderColor::Tip => SUCCESS(),
        BlockBorderColor::Warning => WARNING(),
        BlockBorderColor::Alert => DANGER(),
    };
    let stroke = Stroke::new(f32::from(style.border_size.max(1)), color);

    match style.border {
        BlockBorder::Solid => {
            painter.rect_stroke(
                rect,
                CornerRadius::same(4),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        BlockBorder::Dashed => {
            let rect = rect.shrink(stroke.width / 2.0);
            let dash = (stroke.width * 3.0).max(5.0);
            let gap = (stroke.width * 2.0).max(3.0);
            let edges = [
                [rect.left_top(), rect.right_top()],
                [rect.right_top(), rect.right_bottom()],
                [rect.right_bottom(), rect.left_bottom()],
                [rect.left_bottom(), rect.left_top()],
            ];
            for edge in edges {
                painter.extend(egui::Shape::dashed_line(&edge, stroke, dash, gap));
            }
        }
        BlockBorder::None => {}
    }
}

/// Абзац: текст с карточками файлов.
///
/// Ссылку на вложение и роль `:file` показываем не строкой, а превью файла.
/// Карточка занимает отдельную строку, поэтому текст вокруг неё остаётся
/// обычным абзацем до и после.
fn paragraph(ui: &mut Ui, content: &[Inline], context: &DescriptionContext<'_>) -> Option<u64> {
    let mut start = 0;
    let mut clicked = None;

    for (index, inline) in content.iter().enumerate() {
        // Картинка из вложения посреди абзаца — такой же блок, как и файл:
        // в строке текста её не показать, а `[alt]` выглядел бы как ссылка.
        if let Some((source, alt, width)) = inline_image(inline, context) {
            if let Some(id) = inline_run(ui, &content[start..index], Style::body(), context) {
                clicked = Some(id);
            }
            if let Some(id) = image(ui, source, alt, width, context) {
                clicked = Some(id);
            }
            start = index + 1;
            continue;
        }

        let Some(attachment) = attachment_of(inline, context) else {
            continue;
        };

        if let Some(id) = inline_run(ui, &content[start..index], Style::body(), context) {
            clicked = Some(id);
        }
        if let Some(id) = file_card(ui, attachment, inline) {
            return Some(id);
        }
        start = index + 1;
    }

    inline_run(ui, &content[start..], Style::body(), context).or(clicked)
}

/// Рисует строку, если в ней есть что показать: пробелы вокруг карточки файла
/// не должны превращаться в пустую строку.
fn inline_run(
    ui: &mut Ui,
    inlines: &[Inline],
    style: Style,
    context: &DescriptionContext<'_>,
) -> Option<u64> {
    let has_text = inlines.iter().any(|inline| match inline {
        Inline::Text(text) => !text.trim().is_empty(),
        Inline::LineBreak => false,
        _ => true,
    });

    if !has_text {
        return None;
    }

    inline(ui, inlines, style, context)
}

/// Вложение, на которое ведёт строчный элемент.
///
/// Ссылка считается файлом, только если вложение действительно приложено
/// к этой задаче: адрес вложения чужой задачи открывать нечем.
fn attachment_of<'a>(
    inline: &Inline,
    context: &'a DescriptionContext<'_>,
) -> Option<&'a Attachment> {
    let source = match inline {
        Inline::File { source, .. } => source,
        Inline::Link { url, .. } => url,
        _ => return None,
    };

    attachment_for_source(source, context)
}

/// Картинка из вложения, встретившаяся внутри абзаца.
///
/// Возвращает адрес, подпись и ширину (у строчной картинки её нет): по ним
/// `image` нарисует обычную картинку. Чужой адрес сюда не попадает — его
/// показать нечем, и он останется текстом.
fn inline_image<'a>(
    inline: &'a Inline,
    context: &DescriptionContext<'_>,
) -> Option<(&'a str, &'a str, Option<u32>)> {
    let Inline::Image { source, alt } = inline else {
        return None;
    };
    let id = attachment_id_from_source(source)?;
    context
        .attachments
        .iter()
        .any(|attachment| attachment.id == id.to_string())
        .then_some((source.as_str(), alt.as_str(), None))
}

fn attachment_for_source<'a>(
    source: &str,
    context: &'a DescriptionContext<'_>,
) -> Option<&'a Attachment> {
    let id = attachment_id_from_source(source)?;
    let id = id.to_string();
    context
        .attachments
        .iter()
        .find(|attachment| attachment.id == id)
}

/// Превью файла: значок, имя и размер. По клику открывается окно вложения.
fn file_card(ui: &mut Ui, attachment: &Attachment, inline: &Inline) -> Option<u64> {
    let fallback = match inline {
        Inline::File { name, .. } => name.clone(),
        Inline::Link { content, .. } => ft_wiki::plain_text(content),
        _ => String::new(),
    };
    let name = if attachment.name.trim().is_empty() {
        fallback
    } else {
        attachment.name.clone()
    };
    let id = attachment.id.parse::<u64>().ok()?;

    let width = ui.available_width().min(460.0);
    let response = Frame::NONE
        .fill(PANEL())
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER()))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width((width - 20.0).max(40.0));
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                crate::attachments::file_badge(ui, rect, &name);
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(&name).font(regular(12.5)).color(TEXT()))
                            .truncate(),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            file_kind(attachment),
                            crate::attachments::human_size(attachment.size)
                        ))
                        .font(regular(10.5))
                        .color(MUTED()),
                    );
                });
            });
        })
        .response
        .interact(Sense::click());

    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let response = response.on_hover_text(format!("Открыть превью: {name}"));
    response.clicked().then_some(id)
}

/// Короткое обозначение типа файла: PDF, GEOJSON, RTPROJ.
fn file_kind(attachment: &Attachment) -> String {
    attachment
        .name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_uppercase())
        .filter(|extension| !extension.is_empty() && extension.len() <= 8)
        .or_else(|| {
            attachment
                .mime_type
                .split_once('/')
                .map(|(_, subtype)| subtype.to_uppercase())
                .filter(|subtype| !subtype.is_empty())
        })
        .unwrap_or_else(|| "файл".to_owned())
}

fn list(
    ui: &mut Ui,
    ordered: bool,
    items: &[ListItem],
    context: &DescriptionContext<'_>,
) -> Option<u64> {
    let mut clicked = None;

    for (index, item) in items.iter().enumerate() {
        let inner = ui
            .horizontal(|ui| {
                ui.add_space(8.0 * f32::from(item.depth));
                let marker = if ordered {
                    format!("{}.", index + 1)
                } else {
                    "•".to_owned()
                };
                ui.label(RichText::new(marker).font(regular(13.0)).color(MUTED()));
                ui.vertical(|ui| inline(ui, &item.content, Style::body(), context))
                    .inner
            })
            .inner;

        if inner.is_some() {
            clicked = inner;
        }
    }

    clicked
}

/// Таблица во всю ширину текста.
///
/// `egui::Grid` брал ширину колонки по самому длинному слову, поэтому
/// заголовок ломался посередине («Первы / й / прого / н»). Здесь ширина
/// колонок считается по содержимому и растягивается на всю доступную ширину,
/// а текст переносится уже по ней.
fn table(ui: &mut Ui, rows: &[Vec<Vec<Inline>>], context: &DescriptionContext<'_>) -> Option<u64> {
    const GAP: f32 = 14.0;

    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return None;
    }

    let available = ui.available_width();
    let usable = (available - GAP * (columns - 1) as f32).max(32.0);
    let mut natural = vec![0.0f32; columns];

    for (row_index, row) in rows.iter().enumerate() {
        let style = if row_index == 0 {
            Style::strong_body()
        } else {
            Style::body()
        };
        for (column, cell) in row.iter().enumerate() {
            natural[column] = natural[column].max(natural_width(ui, cell, style));
        }
    }

    let widths = column_widths(&natural, usable);
    let mut clicked = None;

    for (row_index, row) in rows.iter().enumerate() {
        let style = if row_index == 0 {
            Style::strong_body()
        } else {
            Style::body()
        };

        let inner = ui
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                let mut row_clicked = None;
                for (column, cell) in row.iter().enumerate() {
                    let width = widths
                        .get(column)
                        .copied()
                        .unwrap_or(usable / columns as f32);
                    let result = ui
                        .allocate_ui_with_layout(
                            Vec2::new(width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(width);
                                inline(ui, cell, style, context)
                            },
                        )
                        .inner;
                    if result.is_some() {
                        row_clicked = result;
                    }
                }
                row_clicked
            })
            .inner;

        if inner.is_some() {
            clicked = inner;
        }

        // Под заголовком — линия: без неё строки таблицы читаются как абзацы.
        if row_index == 0 && rows.len() > 1 {
            ui.add_space(3.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(available, 1.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::ZERO, BORDER());
            ui.add_space(3.0);
        }
    }

    clicked
}

/// Ширина колонки без переноса: по самому длинному её тексту.
fn natural_width(ui: &Ui, inlines: &[Inline], style: Style) -> f32 {
    let text = ft_wiki::plain_text(inlines);
    if text.trim().is_empty() {
        return 0.0;
    }

    let format = style.format();
    ui.painter()
        .layout_no_wrap(text, format.font_id.clone(), format.color)
        .size()
        .x
}

/// Делит доступную ширину между колонками.
///
/// Колонки получают ширину по содержимому, а остаток — пропорционально
/// содержимому. Пустая колонка остаётся пустой и места не занимает: так
/// таблица из Трекера с лишней чертой в заголовке не разъезжается.
fn column_widths(natural: &[f32], usable: f32) -> Vec<f32> {
    let count = natural.len();
    if count == 0 {
        return Vec::new();
    }

    let total: f32 = natural.iter().map(|width| width.max(0.0)).sum();
    if total <= 0.0 {
        return vec![usable / count as f32; count];
    }

    natural
        .iter()
        .map(|width| (width.max(0.0) / total) * usable)
        .collect()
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
            context.images.get(&crate::attachments::full_image_key(
                context.issue,
                &id.to_string(),
            ))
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
        .fill(BG())
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER()))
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
                    .color(MUTED()),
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
    /// Файл в строке: плашка с именем вложения.
    file: bool,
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
            color: TEXT(),
            code: false,
            file: false,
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
            color: if self.code || self.file {
                ACCENT()
            } else {
                self.color
            },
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
                CODE_BG()
            } else if self.file {
                FILE_BG()
            } else if self.highlight {
                HIGHLIGHT_BG()
            } else {
                Color32::TRANSPARENT
            },
            ..Default::default()
        }
    }
}

/// Что можно нажать в нарисованной строке.
#[derive(Default)]
struct Targets {
    /// Обычные ссылки: диапазон символов и адрес.
    links: Vec<(Range<usize>, String)>,
    /// Превью вложений: диапазон символов и номер вложения.
    files: Vec<(Range<usize>, u64)>,
}

/// Рисует строку, открывает ссылки и превью файлов по клику.
fn inline(
    ui: &mut Ui,
    inlines: &[Inline],
    style: Style,
    context: &DescriptionContext<'_>,
) -> Option<u64> {
    let mut job = egui::text::LayoutJob::default();
    let mut targets = Targets::default();
    let mut chars = 0;

    append(&mut job, &mut targets, &mut chars, inlines, style, context);

    if job.text.is_empty() {
        return None;
    }

    job.wrap.max_width = ui.available_width();
    let galley = ui.painter().layout_job(job);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());

    ui.painter().galley(rect.min, galley.clone(), TEXT());

    if response.hovered() && !(targets.links.is_empty() && targets.files.is_empty()) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    if response.clicked() {
        if let Some(position) = response.interact_pointer_pos() {
            let cursor = galley.cursor_from_pos(position - rect.min);
            let index = cursor.index.0;

            if let Some((_, id)) = targets
                .files
                .iter()
                .find(|(range, _)| range.contains(&index))
            {
                return Some(*id);
            }

            if let Some((_, url)) = targets
                .links
                .iter()
                .find(|(range, _)| range.contains(&index))
            {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    }

    None
}

fn append(
    job: &mut egui::text::LayoutJob,
    targets: &mut Targets,
    chars: &mut usize,
    inlines: &[Inline],
    style: Style,
    context: &DescriptionContext<'_>,
) {
    let format = style.format();

    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                // Упоминания @login подсвечиваем как ссылки: так они видны
                // и в описании, и в комментарии.
                let mut start = 0;
                let mut count = 0;
                for range in ft_core::mention::ranges(text) {
                    if start < range.start {
                        let part = &text[start..range.start];
                        job.append(part, 0.0, format.clone());
                        count += part.chars().count();
                    }
                    let part = &text[range.clone()];
                    job.append(
                        part,
                        0.0,
                        Style {
                            color: ACCENT(),
                            underline: true,
                            ..style
                        }
                        .format(),
                    );
                    count += part.chars().count();
                    start = range.end;
                }
                if start < text.len() {
                    let part = &text[start..];
                    job.append(part, 0.0, format.clone());
                    count += part.chars().count();
                }
                *chars += count;
            }
            Inline::Bold(inner) => append(
                job,
                targets,
                chars,
                inner,
                Style {
                    bold: true,
                    ..style
                },
                context,
            ),
            Inline::Italic(inner) => append(
                job,
                targets,
                chars,
                inner,
                Style {
                    italic: true,
                    ..style
                },
                context,
            ),
            Inline::Underline(inner) => append(
                job,
                targets,
                chars,
                inner,
                Style {
                    underline: true,
                    ..style
                },
                context,
            ),
            Inline::Strike(inner) => append(
                job,
                targets,
                chars,
                inner,
                Style {
                    strike: true,
                    ..style
                },
                context,
            ),
            Inline::Highlight(inner) => append(
                job,
                targets,
                chars,
                inner,
                Style {
                    highlight: true,
                    ..style
                },
                context,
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
                // Ссылка на вложение задачи — это файл: показываем плашку
                // с именем, по клику откроется превью.
                if let Some(attachment) = attachment_for_source(url, context) {
                    append_file(
                        job,
                        targets,
                        chars,
                        &ft_wiki::plain_text(content),
                        Some(attachment),
                        style,
                    );
                    continue;
                }

                let start = *chars;
                let link_style = Style {
                    color: ACCENT(),
                    underline: true,
                    ..style
                };
                append(job, targets, chars, content, link_style, context);
                targets.links.push((start..*chars, url.clone()));
            }
            Inline::File { source, name } => {
                let attachment = attachment_for_source(source, context);
                if attachment.is_none() {
                    // Файл не из этой задачи: оставляем обычной ссылкой,
                    // чтобы адрес не потерялся.
                    let start = *chars;
                    let link_style = Style {
                        color: ACCENT(),
                        underline: true,
                        ..style
                    };
                    job.append(name, 0.0, link_style.format());
                    *chars += name.chars().count();
                    targets.links.push((start..*chars, source.clone()));
                    continue;
                }

                append_file(job, targets, chars, name, attachment, style);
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

/// Плашка файла в строке текста: имя в подложке и клик по превью.
fn append_file(
    job: &mut egui::text::LayoutJob,
    targets: &mut Targets,
    chars: &mut usize,
    name: &str,
    attachment: Option<&Attachment>,
    style: Style,
) {
    let label = if name.trim().is_empty() {
        "файл"
    } else {
        name.trim()
    };
    let text = format!(" {label} ");
    let start = *chars;

    job.append(
        &text,
        0.0,
        Style {
            file: true,
            ..style
        }
        .format(),
    );
    *chars += text.chars().count();

    if let Some(id) = attachment.and_then(|attachment| attachment.id.parse().ok()) {
        targets.files.push((start..*chars, id));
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
        assert_eq!(
            crate::attachments::image_key(&key, "1311"),
            "inline:ARCHGAN-5:1311"
        );
    }

    #[test]
    fn table_columns_take_the_whole_text_width() {
        let widths = column_widths(&[100.0, 50.0, 10.0], 400.0);

        assert!((widths.iter().sum::<f32>() - 400.0).abs() < 0.01);
        assert!(
            widths[0] > widths[1] && widths[1] > widths[2],
            "шире та колонка, где больше текста"
        );
    }

    #[test]
    fn empty_table_column_does_not_take_space() {
        // В таблице из Трекера лишняя черта в заголовке даёт пустую колонку:
        // она не должна отнимать ширину у содержательных.
        let widths = column_widths(&[0.0, 200.0], 300.0);

        assert_eq!(widths[0], 0.0);
        assert!((widths[1] - 300.0).abs() < 0.01);
    }

    #[test]
    fn table_without_content_shares_width_evenly() {
        let widths = column_widths(&[0.0, 0.0], 300.0);

        assert_eq!(widths, vec![150.0, 150.0]);
    }

    fn attachment(name: &str, mime: &str) -> Attachment {
        Attachment {
            id: "1".to_owned(),
            name: name.to_owned(),
            mime_type: mime.to_owned(),
            size: 1024,
            content_url: "https://example/attachments/1".to_owned(),
            thumbnail_url: None,
            width: None,
            height: None,
            comment_id: None,
        }
    }

    #[test]
    fn inline_image_of_the_issue_is_drawn_as_a_picture() {
        let key = IssueKey::parse("A-1").expect("ключ корректен");
        let attachments = vec![attachment("image.png", "image/png")];
        let images = HashMap::new();
        let context = DescriptionContext {
            issue: &key,
            attachments: &attachments,
            images: &images,
            scope: egui::Id::unique("description-test"),
        };

        let own = Inline::Image {
            source: "/ajax/v2/attachments/1?inline=true".to_owned(),
            alt: "image.png".to_owned(),
        };
        assert_eq!(
            inline_image(&own, &context).map(|(source, _, _)| source),
            Some("/ajax/v2/attachments/1?inline=true")
        );

        let foreign = Inline::Image {
            source: "/ajax/v2/attachments/2?inline=true".to_owned(),
            alt: "чужое.png".to_owned(),
        };
        assert!(
            inline_image(&foreign, &context).is_none(),
            "чужую картинку показать нечем"
        );
    }

    #[test]
    fn design_block_with_cut_renders_and_cut_toggles() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let key = IssueKey::parse("BACKEND-1384").expect("ключ корректен");
        let attachments = Vec::new();
        let images = HashMap::new();
        let scope = egui::Id::unique("description-test-cut");
        let context = DescriptionContext {
            issue: &key,
            attachments: &attachments,
            images: &images,
            scope,
        };
        let document = ft_wiki::parse(
            "{% block padding=s border=dashed %}\n\n\
             {% cut \"**Заголовок**\" %}\n\n\
             Скрытый текст.\n\n\
             {% endcut %}\n\n\
             {% endblock %}",
        );
        let state_id = egui::Id::unique(("yfm-cut", scope, &[0usize, 0usize][..]));

        let frame = |events: Vec<egui::Event>| -> Option<u64> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(700.0, 500.0),
                )),
                events,
                ..Default::default()
            };
            let mut clicked = None;
            let mut output = ctx.run_ui(input, |ui| {
                clicked = show(ui, &document, &context);
            });
            output.textures_delta.clear();
            clicked
        };

        assert_eq!(frame(Vec::new()), None);
        assert_eq!(
            ctx.data(|data| data.get_temp::<bool>(state_id)),
            None,
            "по умолчанию кат свёрнут"
        );

        let rects = ctx.interactive_rects_last_pass();
        assert_eq!(rects.len(), 1, "в свёрнутом кате кликабельна шапка");
        let header_pos = rects[0].center();

        let press = |pressed| egui::Event::PointerButton {
            pos: header_pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(vec![egui::Event::PointerMoved(header_pos)]);
        frame(vec![press(true)]);
        frame(vec![press(false)]);
        frame(Vec::new());
        assert_eq!(
            ctx.data(|data| data.get_temp::<bool>(state_id)),
            Some(true),
            "клик по шапке раскрывает кат"
        );

        let rects = ctx.interactive_rects_last_pass();
        assert!(
            rects.len() > 1,
            "раскрытый кат показывает содержимое под шапкой"
        );
        let press = |pressed| egui::Event::PointerButton {
            pos: header_pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(vec![egui::Event::PointerMoved(header_pos)]);
        frame(vec![press(true)]);
        frame(vec![press(false)]);
        frame(Vec::new());
        assert_eq!(
            ctx.data(|data| data.get_temp::<bool>(state_id)),
            Some(false),
            "повторный клик сворачивает кат"
        );
    }

    #[test]
    fn file_kind_is_short_and_recognisable() {
        assert_eq!(
            file_kind(&attachment("BACKEND-1243-thinning.pdf", "application/pdf")),
            "PDF"
        );
        assert_eq!(
            file_kind(&attachment("126955_blocks_upd.geojson", "application/json")),
            "GEOJSON"
        );
        assert_eq!(
            file_kind(&attachment("Area 8_relief.rtproj", "application/zip")),
            "RTPROJ"
        );
    }
}
