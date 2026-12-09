//! Доска: колонки, карточки, обложки, перетаскивание и растягивание колонок.
//!
//! Доска — одно полотно: и вертикальная, и горизонтальная прокрутка двигают
//! всё сразу, а не отдельные колонки. Поэтому колонки не имеют собственной
//! прокрутки и растут по высоте содержимого.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense,
    Stroke, Vec2,
};
use ft_core::{Board, BoardColumn, Issue, IssueKey};

use crate::theme::*;
use crate::widgets::{avatar, human_duration, priority_color, status_color};

/// Ширина колонки по умолчанию и пределы растягивания.
pub const COLUMN_WIDTH_DEFAULT: f32 = 300.0;
pub const COLUMN_WIDTH_MIN: f32 = 220.0;
pub const COLUMN_WIDTH_MAX: f32 = 640.0;

const COLUMN_GAP: f32 = 12.0;
const COLUMN_PADDING: f32 = 10.0;
const CARD_GAP: f32 = 8.0;
/// Пределы высоты превью на карточке: ниже — мелко, выше — карточка тонет.
const COVER_HEIGHT_MIN: f32 = 90.0;
const COVER_HEIGHT_MAX: f32 = 190.0;
/// Полоса, за которую тянут край колонки.
const RESIZE_HANDLE: f32 = 8.0;

/// Что тащат: только ключ задачи, остальное доска и так знает.
#[derive(Clone, Debug)]
struct CardDrag {
    key: IssueKey,
}

#[derive(Debug)]
pub enum BoardAction {
    Select(IssueKey),
    Move {
        key: IssueKey,
        status_key: String,
    },
    /// Клик мимо карточек: выделение и панель задачи закрываются.
    Deselect,
}

/// Рисует доску и возвращает действие пользователя, если оно было.
///
/// `widths` хранит ширину колонок, изменённую пользователем: значение живёт
/// между кадрами и переживает переключение доски в пределах сеанса.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    board: &Board,
    issues: &[Issue],
    images: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    widths: &mut HashMap<String, f32>,
    height_hint: &mut f32,
) -> Option<BoardAction> {
    let mut action = None;
    // Колонки одинаковой высоты: фон самой длинной задаёт высоту всей доски.
    // Высоту узнаём по прошлому кадру — за кадр это незаметно.
    let viewport = ui.available_height();
    let min_height = height_hint.max(viewport).max(240.0);
    let mut tallest: f32 = 0.0;

    egui::ScrollArea::both()
        .auto_shrink([false, false])
        // Иначе перетаскивание карточки или края колонки прокручивает доску.
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;

                for column in &board.columns {
                    let width = widths
                        .get(&column.id)
                        .copied()
                        .unwrap_or(COLUMN_WIDTH_DEFAULT);

                    let in_column: Vec<&Issue> = issues
                        .iter()
                        .filter(|issue| {
                            column
                                .statuses
                                .iter()
                                .any(|status| status.key == issue.status.key)
                        })
                        .collect();

                    let (column_action, rendered) = column_view(
                        ui,
                        column,
                        &in_column,
                        images,
                        organization,
                        selected,
                        width,
                        min_height,
                    );
                    if let Some(next) = column_action {
                        action = Some(next);
                    }
                    tallest = tallest.max(rendered);

                    resize_handle(ui, column, width, widths, min_height);

                    ui.add_space(COLUMN_GAP);
                }
            });
        });

    // Высоту самой длинной колонки применяем на следующем кадре. Без просьбы
    // перерисовать этот кадр может не наступить: окно рисуется только на
    // события мыши и клавиатуры.
    let previous = *height_hint;
    let measured = tallest.max(viewport);
    if (measured - previous).abs() > 1.0 {
        ui.ctx().request_repaint();
    }
    *height_hint = measured;

    drag_ghost(ui);

    // Клик по пустому месту доски закрывает панель задачи. Проверяем после
    // отрисовки: если ни карточка, ни зона приёма клик не забрали — значит он
    // пришёлся на фон.
    if action.is_none() {
        let clicked = ui.input(|input| input.pointer.any_click());
        let inside = ui
            .input(|input| input.pointer.interact_pos())
            .is_some_and(|position| ui.max_rect().contains(position));
        if clicked && inside {
            action = Some(BoardAction::Deselect);
        }
    }

    action
}

/// Зона приёма карточек для одного статуса.
///
/// `dnd_drop_zone` из egui здесь не подходит: он закрашивает область фоном
/// виджета, и пустые колонки выглядят как белые прямоугольники. Поэтому зону
/// делаем сами — подсветка появляется только пока тащат карточку.
fn drop_zone(
    ui: &mut egui::Ui,
    status_key: &str,
    filled: bool,
    contents: impl FnOnce(&mut egui::Ui) -> Option<IssueKey>,
) -> (Option<IssueKey>, Option<std::sync::Arc<CardDrag>>) {
    let inner = ui.scope(|ui| {
        ui.set_width(ui.available_width());
        if !filled {
            // Пустая зона должна оставаться видимой целью перетаскивания.
            ui.set_min_height(28.0);
        }
        contents(ui)
    });

    let rect = inner.response.rect;
    let response = ui.interact(
        rect,
        ui.scope_id().with(("drop_zone", status_key)),
        Sense::hover(),
    );

    let dragging = egui::DragAndDrop::has_payload_of_type::<CardDrag>(ui.ctx());
    if dragging && response.contains_pointer() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.5, ACCENT),
            egui::StrokeKind::Inside,
        );
    }

    (inner.inner, response.dnd_release_payload::<CardDrag>())
}
fn resize_handle(
    ui: &mut egui::Ui,
    column: &BoardColumn,
    width: f32,
    widths: &mut HashMap<String, f32>,
    height: f32,
) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(RESIZE_HANDLE, height.max(240.0)), Sense::drag());

    let hot = response.hovered() || response.dragged();
    if hot {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }

    if response.dragged() {
        let entry = widths.entry(column.id.clone()).or_insert(width);
        let next = clamp_width(*entry + response.drag_delta().x);
        *entry = next;
    }

    if hot {
        let line = Rect::from_min_max(
            egui::pos2(rect.center().x - 1.0, rect.top() + 8.0),
            egui::pos2(rect.center().x + 1.0, rect.bottom() - 8.0),
        );
        ui.painter()
            .rect_filled(line, CornerRadius::same(1), ACCENT);
    }
}

/// Держит ширину колонки в разумных пределах.
pub fn clamp_width(width: f32) -> f32 {
    width.clamp(COLUMN_WIDTH_MIN, COLUMN_WIDTH_MAX)
}

#[allow(clippy::too_many_arguments)]
fn column_view(
    ui: &mut egui::Ui,
    column: &BoardColumn,
    issues: &[&Issue],
    images: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    width: f32,
    min_height: f32,
) -> (Option<BoardAction>, f32) {
    let mut action = None;
    // Колонка может объединять несколько статусов: тогда у каждого своя зона
    // перетаскивания, и статус берётся от той зоны, куда отпустили карточку.
    let multiple = column.statuses.len() > 1;

    // Высоту не задаём: колонка должна уметь вырасти по содержимому —
    // иначе не измерить самую длинную.
    let inner = ui.vertical(|ui| {
        ui.set_width(width);
        Frame::NONE
            .fill(COLUMN)
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(COLUMN_PADDING as i8))
            .show(ui, |ui| {
                ui.set_width(width - 2.0 * COLUMN_PADDING);
                // Колонка растёт по содержимому: прокручивается вся доска.
                ui.set_min_height(min_height - 2.0 * COLUMN_PADDING);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(&column.name).font(bold(14.0)).color(TEXT));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(issues.len().to_string())
                            .font(mono(11.0))
                            .color(MUTED),
                    );
                });
                ui.add_space(6.0);

                for status in &column.statuses {
                    let in_status: Vec<&Issue> = issues
                        .iter()
                        .copied()
                        .filter(|issue| issue.status.key == status.key)
                        .collect();

                    if multiple {
                        ui.label(
                            RichText::new(&status.display)
                                .font(regular(11.0))
                                .color(MUTED),
                        );
                    }

                    let (clicked, dropped) =
                        drop_zone(ui, &status.key, !in_status.is_empty(), |ui| {
                            let mut clicked = None;
                            for issue in &in_status {
                                let cover = issue
                                    .cover
                                    .as_ref()
                                    .and_then(|cover| images.get(&cover.cache_key(organization)));
                                let is_selected = selected.is_some_and(|key| key == &issue.key);
                                if card(ui, issue, cover, is_selected) {
                                    clicked = Some(issue.key.clone());
                                }
                            }
                            clicked
                        });

                    if let Some(payload) = dropped {
                        action = Some(BoardAction::Move {
                            key: payload.key.clone(),
                            status_key: status.key.clone(),
                        });
                    } else if let Some(key) = clicked {
                        action = Some(BoardAction::Select(key));
                    }

                    if multiple {
                        ui.add_space(6.0);
                    }
                }
            });
    });

    (action, inner.response.rect.height())
}

fn card(
    ui: &mut egui::Ui,
    issue: &Issue,
    cover: Option<&egui::TextureHandle>,
    selected: bool,
) -> bool {
    let frame = Frame::NONE
        .fill(if selected { CARD_DRAGGED } else { CARD })
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { ACCENT } else { BORDER },
        ))
        .inner_margin(Margin::same(0));

    let inner = frame.show(ui, |ui| {
        // Карточка занимает всю ширину колонки, текст переносится по ней.
        ui.set_width(ui.available_width());

        if let Some(texture) = cover {
            let width = ui.available_width();
            let native = texture.resolution_vec2();

            // Превью масштабируется по ширине, высота — по пропорциям картинки
            // в разумных пределах; что не влезло по высоте, обрезается по
            // центру. Так изображение не растягивается.
            let natural = width * native.y / native.x;
            let height = natural.clamp(COVER_HEIGHT_MIN, COVER_HEIGHT_MAX);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

            let spare_y = ((natural - height) / natural).max(0.0) / 2.0;
            let uv = Rect::from_min_max(egui::pos2(0.0, spare_y), egui::pos2(1.0, 1.0 - spare_y));

            ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
        }

        Frame::NONE
            .inner_margin(Margin::same(12))
            .show(ui, |ui| card_body(ui, issue))
            .inner
    });

    let header = inner.inner;

    // Вся карточка — клик: курсор-рука, как у ссылки.
    let body = ui.interact(
        inner.response.rect,
        ui.make_persistent_id(("card", issue.key.as_str())),
        Sense::click(),
    );

    // Перетаскивание — только за заголовок: там же значок с полосками.
    let grip = ui.interact(
        header,
        ui.make_persistent_id(("card_head", issue.key.as_str())),
        Sense::click_and_drag(),
    );
    grip.dnd_set_drag_payload(CardDrag {
        key: issue.key.clone(),
    });

    if grip.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if grip.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    } else if body.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    ui.add_space(CARD_GAP);
    body.clicked()
}

fn card_body(ui: &mut egui::Ui, issue: &Issue) -> Rect {
    let header = ui
        .horizontal(|ui| {
            ui.label(
                RichText::new(issue.key.as_str())
                    .font(mono(11.0))
                    .color(MUTED),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                drag_grip(ui);
                if let Some(priority) = &issue.priority {
                    ui.label(
                        RichText::new(&priority.display)
                            .font(regular(10.5))
                            .color(priority_color(&priority.key)),
                    );
                }
            });
        })
        .response
        .rect;

    ui.add_space(4.0);
    ui.label(
        RichText::new(&issue.summary)
            .font(regular(14.0))
            .color(TEXT),
    );
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        // Статус цветом и время в нём — как на карточке веб-клиента.
        let color = status_color(issue.status_category.as_deref());
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.5, color);
        ui.add_space(5.0);
        ui.label(
            RichText::new(&issue.status.display)
                .font(regular(10.5))
                .color(color),
        );

        if let Some(start) = issue.status_start {
            let seconds = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds();
            ui.add_space(4.0);
            ui.label(
                RichText::new(human_duration(seconds))
                    .font(regular(10.5))
                    .color(MUTED),
            );
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(assignee) = &issue.assignee {
                avatar(ui, assignee, 22.0);
            }
            if issue.comments_count > 0 {
                ui.label(
                    RichText::new(format!("{} комм.", issue.comments_count))
                        .font(regular(11.0))
                        .color(MUTED),
                );
            }
        });
    });

    header
}

/// Значок с полосками: за него карточку удобно тянуть.
fn drag_grip(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
    let color = if response.hovered() { TEXT } else { MUTED };

    for index in 0..3 {
        let y = rect.center().y - 3.0 + index as f32 * 3.0;
        ui.painter().line_segment(
            [
                egui::pos2(rect.center().x - 4.0, y),
                egui::pos2(rect.center().x + 4.0, y),
            ],
            Stroke::new(1.4, color),
        );
    }
}

/// Подсказка под курсором: какую задачу тащат.
fn drag_ghost(ui: &egui::Ui) {
    let Some(payload) = egui::DragAndDrop::payload::<CardDrag>(ui.ctx()) else {
        return;
    };
    let Some(position) = ui.ctx().pointer_interact_pos() else {
        return;
    };

    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("drag_ghost"),
    ));
    let rect = Rect::from_min_size(position + Vec2::new(14.0, 10.0), Vec2::new(200.0, 32.0));

    painter.rect_filled(rect, CornerRadius::same(8), CARD);
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, ACCENT),
        egui::StrokeKind::Outside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        payload.key.as_str(),
        mono(12.0),
        TEXT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_is_clamped_to_readable_range() {
        assert_eq!(clamp_width(100.0), COLUMN_WIDTH_MIN);
        assert_eq!(clamp_width(400.0), 400.0);
        assert_eq!(clamp_width(2000.0), COLUMN_WIDTH_MAX);
    }
}
