//! Панель задачи: поля, описание, вложения, комментарии.

use std::collections::HashMap;

use eframe::egui::{
    self, Align, CornerRadius, Frame, Layout, Margin, RichText, ScrollArea, Stroke,
};

use crate::theme::*;
use crate::widgets::{avatar, human_size};
use crate::worker::Details;

#[derive(Debug)]
pub enum PanelAction {
    Close,
}

pub fn show(ui: &mut egui::Ui, details: &Details) -> Option<PanelAction> {
    let mut action = None;
    let issue = &details.issue;

    Frame::NONE
        .fill(BG)
        .inner_margin(Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(issue.key.as_str())
                        .font(mono(12.0))
                        .color(ACCENT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close =
                        egui::Button::new(RichText::new("×").font(regular(18.0))).frame(false);
                    if ui.add(close).on_hover_text("Закрыть").clicked() {
                        action = Some(PanelAction::Close);
                    }
                });
            });
        });

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.label(RichText::new(&issue.summary).font(bold(18.0)).color(TEXT));
                    ui.add_space(10.0);
                    fields(ui, details);
                    ui.add_space(16.0);
                    description(ui, details);
                    ui.add_space(16.0);
                    attachments(ui, details);
                    ui.add_space(16.0);
                    comments(ui, details);
                });
        });

    action
}

fn fields(ui: &mut egui::Ui, details: &Details) {
    let issue = &details.issue;

    ui.horizontal_wrapped(|ui| {
        chip(ui, &issue.status.display, issue.status.key.as_str());
        if let Some(priority) = &issue.priority {
            chip(ui, &priority.display, &priority.key);
        }
        if let Some(queue) = &issue.queue {
            chip(ui, &queue.display, "queue");
        }
        if let Some(kind) = &issue.issue_type {
            chip(ui, &kind.display, "type");
        }
    });

    if let Some(assignee) = &issue.assignee {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            avatar(ui, assignee, 22.0);
            ui.label(
                RichText::new(&assignee.display)
                    .font(regular(13.0))
                    .color(TEXT),
            );
        });
    }
}

fn chip(ui: &mut egui::Ui, text: &str, kind: &str) {
    let color = match kind {
        "closed" | "resolved" => egui::Color32::from_rgb(0x1E, 0x9E, 0x62),
        "inProgress" => ACCENT,
        "open" => MUTED,
        _ => MUTED,
    };

    Frame::NONE
        .fill(BG)
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(regular(12.0)).color(color));
        });
}

fn description(ui: &mut egui::Ui, details: &Details) {
    if details.issue.description.trim().is_empty() {
        return;
    }

    ui.label(RichText::new("Описание").font(bold(13.0)).color(MUTED));
    ui.add_space(6.0);
    Frame::NONE
        .fill(PANEL)
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(&details.issue.description)
                    .font(regular(13.0))
                    .color(TEXT),
            );
        });
}

fn attachments(ui: &mut egui::Ui, details: &Details) {
    if details.attachments.is_empty() {
        return;
    }

    ui.label(
        RichText::new(format!("Вложения · {}", details.attachments.len()))
            .font(bold(13.0))
            .color(MUTED),
    );
    ui.add_space(6.0);

    for attachment in &details.attachments {
        ui.horizontal(|ui| {
            let mark = if attachment.is_image() {
                "картинка"
            } else {
                "файл"
            };
            ui.label(
                RichText::new(&attachment.name)
                    .font(regular(12.5))
                    .color(TEXT),
            );
            ui.label(
                RichText::new(format!("{mark}, {}", human_size(attachment.size)))
                    .font(regular(11.0))
                    .color(MUTED),
            );
        });
    }
}

fn comments(ui: &mut egui::Ui, details: &Details) {
    ui.label(
        RichText::new(format!("Комментарии · {}", details.comments.len()))
            .font(bold(13.0))
            .color(MUTED),
    );
    ui.add_space(6.0);

    if details.comments.is_empty() {
        ui.label(
            RichText::new("Комментариев нет")
                .font(regular(12.0))
                .color(MUTED),
        );
        return;
    }

    for comment in &details.comments {
        Frame::NONE
            .fill(PANEL)
            .corner_radius(CornerRadius::same(8))
            .stroke(Stroke::new(1.0, BORDER))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if let Some(author) = &comment.author {
                        avatar(ui, author, 20.0);
                        ui.label(RichText::new(&author.display).font(bold(12.5)).color(TEXT));
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(&comment.text).font(regular(13.0)).color(TEXT));
            });
        ui.add_space(6.0);
    }
}

/// Список обложек панели пока не нужен, но параметр держим для единообразия.
#[allow(dead_code)]
fn unused(_: &HashMap<String, egui::TextureHandle>) {}
