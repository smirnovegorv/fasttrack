//! Доска: колонки, карточки, обложки.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, Sense,
    Stroke, Vec2,
};
use ft_core::{Board, Issue, IssueKey};

use crate::theme::*;
use crate::widgets::{avatar, priority_badge, priority_color};

const COLUMN_WIDTH: f32 = 300.0;
const COLUMN_GAP: f32 = 12.0;
const COLUMN_PADDING: f32 = 10.0;
const CARD_GAP: f32 = 8.0;
const COVER_HEIGHT: f32 = 96.0;
/// Высота строки с названием колонки: нужна, чтобы посчитать высоту списка.
const HEADER_HEIGHT: f32 = 30.0;

#[derive(Debug)]
pub enum BoardAction {
    Select(IssueKey),
}

/// Рисует доску и возвращает действие пользователя, если оно было.
///
/// Высота передаётся снаружи: внутри горизонтальной прокрутки
/// `available_height` не ограничена, и колонка без явной высоты растягивается
/// вместо того, чтобы прокручиваться.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    board: &Board,
    issues: &[Issue],
    covers: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    height: f32,
) -> Option<BoardAction> {
    let mut action = None;

    egui::ScrollArea::horizontal()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = COLUMN_GAP;
                for column in &board.columns {
                    let in_column: Vec<&Issue> = issues
                        .iter()
                        .filter(|issue| {
                            column
                                .statuses
                                .iter()
                                .any(|status| status.key == issue.status.key)
                        })
                        .collect();

                    if let Some(clicked) = column_view(
                        ui,
                        column.name.as_str(),
                        &in_column,
                        covers,
                        organization,
                        selected,
                        height,
                    ) {
                        action = Some(BoardAction::Select(clicked));
                    }
                }
            });
        });

    action
}

#[allow(clippy::too_many_arguments)]
fn column_view(
    ui: &mut egui::Ui,
    name: &str,
    issues: &[&Issue],
    covers: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    height: f32,
) -> Option<IssueKey> {
    let height = height.max(240.0);
    let mut clicked = None;

    ui.allocate_ui_with_layout(
        Vec2::new(COLUMN_WIDTH, height),
        Layout::top_down(Align::Min),
        |ui| {
            Frame::NONE
                .fill(COLUMN)
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(COLUMN_PADDING as i8))
                .show(ui, |ui| {
                    ui.set_width(COLUMN_WIDTH - 2.0 * COLUMN_PADDING);
                    ui.set_min_height(height - 2.0 * COLUMN_PADDING);
                    // Ограничение по высоте обязательно: без него список
                    // карточек растягивает колонку за пределы окна, и
                    // прокрутка не появляется.
                    ui.set_max_height(height - 2.0 * COLUMN_PADDING);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new(name).font(bold(14.0)).color(TEXT));
                        ui.label(
                            RichText::new(issues.len().to_string())
                                .font(mono(11.0))
                                .color(MUTED),
                        );
                    });
                    ui.add_space(6.0);

                    let body = (height - 2.0 * COLUMN_PADDING - HEADER_HEIGHT).max(120.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("column", name))
                        .max_height(body)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for issue in issues {
                                let cover = issue
                                    .cover
                                    .as_ref()
                                    .and_then(|cover| covers.get(&cover.cache_key(organization)));
                                let is_selected = selected.is_some_and(|key| key == &issue.key);
                                if card(ui, issue, cover, is_selected) {
                                    clicked = Some(issue.key.clone());
                                }
                            }
                        });
                });
        },
    );

    clicked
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
        if let Some(texture) = cover {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, COVER_HEIGHT), Sense::hover());
            ui.painter().image(
                texture.id(),
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        Frame::NONE
            .inner_margin(Margin::same(12))
            .show(ui, |ui| card_body(ui, issue));
    });

    let id = ui.make_persistent_id(("card", issue.key.as_str()));
    let response = ui.interact(inner.response.rect, id, Sense::click());
    ui.add_space(CARD_GAP);

    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn card_body(ui: &mut egui::Ui, issue: &Issue) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(issue.key.as_str())
                .font(mono(11.0))
                .color(MUTED),
        );

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(priority) = &issue.priority {
                ui.label(
                    RichText::new(priority_badge(&priority.key))
                        .font(mono(10.0))
                        .color(priority_color(&priority.key)),
                );
            }
        });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new(&issue.summary)
            .font(regular(14.0))
            .color(TEXT),
    );
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if issue.comments_count > 0 {
            ui.label(
                RichText::new(format!("{} комм.", issue.comments_count))
                    .font(regular(11.0))
                    .color(MUTED),
            );
        }
        if let Some(queue) = &issue.queue {
            ui.label(RichText::new(&queue.key).font(mono(10.0)).color(MUTED));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(assignee) = &issue.assignee {
                avatar(ui, assignee, 22.0);
            }
        });
    });
}
