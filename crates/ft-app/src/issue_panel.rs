//! Панель задачи: заголовок с правкой на месте, поля, вложения, комментарии.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
    text_edit::TextEditState,
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, TextEdit, Vec2,
};
use ft_core::{Attachment, Comment, EntityRef, HistoryChange, IssueKey, Link, LinkDirection, User};

use crate::description::{self, DescriptionContext};
use crate::model::{Dictionaries, IssueTab, OpenIssue};
use crate::theme::*;
use crate::widgets::{assignee_combo, avatar, dots_menu_button, icon_button, status_color, Icon};
use crate::worker::DraftTarget;

#[derive(Debug)]
pub enum PanelAction {
    Close,
    SaveTitle(String),
    StartEditTitle,
    CancelEditTitle,
    StartEditDescription,
    CancelEditDescription,
    SaveDescription,
    SubmitComment,
    /// Перевести задачу в выбранный статус: то же, что перетаскивание.
    SetStatus(String),
    SetAssignee(Option<String>),
    SetPriority(String),
    SetIssueType(String),
    /// Пустая строка снимает срок.
    SetDeadline(String),
    /// Открыть связанную задачу.
    OpenIssue(IssueKey),
    /// Удалить связь.
    RemoveLink(String),
    /// Начать правку комментария: идентификатор и текущий текст.
    StartEditComment(String, String),
    /// Ответить на комментарий: вставить цитату в поле нового комментария.
    ReplyToComment(String),
    /// Сохранить изменённый комментарий.
    SaveCommentEdit,
    /// Отменить правку комментария.
    CancelCommentEdit,
    /// Загрузить вставленное из буфера и вставить ссылки в черновик.
    Paste {
        target: DraftTarget,
        /// Позиция каретки в символах на момент вставки.
        at: usize,
        paste: crate::clipboard::Paste,
    },
    /// Открыть окно просмотра вложения.
    OpenAttachment(Attachment),
    /// Сохранить вложение на диск.
    DownloadAttachment(Attachment),
    /// Удалить вложение (с подтверждением).
    RemoveAttachment(Attachment),
    /// Открыть диалог добавления связи.
    OpenLinkDialog,
    /// Сменить тип связи: связь пересоздаётся с тем же адресатом.
    ChangeLinkType {
        link_id: String,
        target: IssueKey,
        relationship: String,
    },
    /// Открыть задачу в браузере.
    OpenInBrowser,
    /// Скопировать ссылку на задачу в буфер обмена.
    CopyLink,
}

pub fn show(
    ui: &mut egui::Ui,
    open: &mut OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
    dictionaries: &Dictionaries,
    statuses: &[EntityRef],
    active: &std::collections::HashSet<String>,
    me: Option<&ft_core::User>,
) -> Option<PanelAction> {
    let mut action = None;

    Frame::NONE
        .fill(BG())
        .inner_margin(Margin::symmetric(16, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(open.key.as_str())
                        .font(mono(12.0))
                        .color(ACCENT()),
                );
                if open.validating {
                    ui.label(
                        RichText::new("обновляю…")
                            .font(regular(10.5))
                            .color(MUTED()),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let close =
                        egui::Button::new(RichText::new("×").font(regular(18.0))).frame(false);
                    if ui.add(close).on_hover_text("Закрыть").clicked() {
                        action = Some(PanelAction::Close);
                    }
                    if icon_button(ui, Icon::Copy, "Скопировать ссылку") {
                        action = Some(PanelAction::CopyLink);
                    }
                    if icon_button(ui, Icon::ExternalLink, "Открыть в браузере") {
                        action = Some(PanelAction::OpenInBrowser);
                    }
                });
            });
        });

    let Some(issue) = open.issue.as_ref() else {
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Загружаю задачу…")
                    .font(regular(13.0))
                    .color(MUTED()),
            );
        });
        return action;
    };

    // Заголовок и остальные поля разводим по разным заимствованиям: правка
    // заголовка меняет состояние панели.
    let summary = issue.summary.clone();
    let status = issue.status.clone();
    let priority = issue.priority.clone();
    let queue = issue.queue.clone();
    let kind = issue.issue_type.clone();
    let editing = open.title_editing;

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    if let Some(next) = title(ui, open, &summary) {
                        action = Some(next);
                    }

                    ui.add_space(10.0);
                    chips(
                        ui,
                        &status,
                        priority.as_ref(),
                        queue.as_ref(),
                        kind.as_ref(),
                    );

                    // Сначала текст задачи: он важнее полей под ним.
                    ui.add_space(16.0);
                    // У карточки с доски описания нет: показываем заглушку,
                    // пока не придёт полная задача.
                    if open.full {
                        if let Some(next) =
                            description_section(ui, open, images, &dictionaries.users)
                        {
                            action = Some(next);
                        }
                    } else {
                        loading(ui, "Описание");
                    }

                    // Правка свойств — ниже текста и свёрнута: чаще всего
                    // задачу открывают читать, а не менять поля.
                    ui.add_space(14.0);
                    let arrow = if open.parameters_open { "v" } else { ">" };
                    let header = ui.add(
                        egui::Button::new(
                            RichText::new(format!("{arrow} Параметры задачи"))
                                .font(bold(13.0))
                                .color(MUTED()),
                        )
                        .frame(false),
                    );
                    if header.clicked() {
                        open.parameters_open = !open.parameters_open;
                    }

                    if open.parameters_open {
                        ui.add_space(10.0);
                        if let Some(next) =
                            fields_block(ui, open, dictionaries, statuses, active, me)
                        {
                            action = Some(next);
                        }
                    }

                    ui.add_space(16.0);
                    if let Some(next) = attachments(ui, open, images) {
                        action = Some(next);
                    }
                    ui.add_space(16.0);
                    if let Some(next) = links_section(ui, open, images, me) {
                        action = Some(next);
                    }
                    ui.add_space(16.0);
                    if let Some(tab) = issue_tabs(ui, open) {
                        open.bottom_tab = tab;
                    }
                    ui.add_space(8.0);
                    match open.bottom_tab {
                        IssueTab::Comments => {
                            if let Some(next) = comments(ui, open, images, me, &dictionaries.users)
                            {
                                action = Some(next);
                            }
                        }
                        IssueTab::History => history(ui, open, images, me),
                    }
                });
        });

    let _ = editing;
    action
}

/// Поля задачи, которые можно менять: статус, исполнитель, приоритет, тип, срок.
fn fields_block(
    ui: &mut egui::Ui,
    open: &mut OpenIssue,
    dictionaries: &Dictionaries,
    statuses: &[EntityRef],
    active: &std::collections::HashSet<String>,
    me: Option<&ft_core::User>,
) -> Option<PanelAction> {
    let Some(issue) = &open.issue else {
        return None;
    };

    if !dictionaries.loaded {
        loading(ui, "Справочники полей");
        return None;
    }

    let status_key = issue.status.key.clone();
    let status_display = issue.status.display.clone();
    let assignee_login = issue
        .assignee
        .as_ref()
        .and_then(|user| user.login.clone())
        .unwrap_or_default();
    let my_login = me.and_then(|user| user.login.clone());
    let assignee_display = issue
        .assignee
        .as_ref()
        .map_or_else(|| "не назначен".to_owned(), |user| user.display.clone());
    let priority_key = issue.priority.as_ref().map(|value| value.key.clone());
    let priority_display = issue
        .priority
        .as_ref()
        .map_or_else(|| "не задан".to_owned(), |value| value.display.clone());
    let type_key = issue.issue_type.as_ref().map(|value| value.key.clone());
    let type_display = issue
        .issue_type
        .as_ref()
        .map_or_else(|| "не задан".to_owned(), |value| value.display.clone());
    // В очереди разрешены не все типы организации: показываем только её.
    let issue_types = dictionaries
        .issue_types_for_queue(issue.queue.as_ref().map_or("", |queue| queue.key.as_str()));
    let has_deadline = issue.deadline.is_some();

    let mut action = None;

    egui::Grid::new("issue_fields")
        .num_columns(2)
        .spacing(egui::Vec2::new(12.0, 6.0))
        .show(ui, |ui| {
            ui.label(RichText::new("Статус").font(regular(12.0)).color(MUTED()));
            egui::ComboBox::from_id_salt("status_combo")
                .selected_text(RichText::new(&status_display).font(regular(12.5)))
                .width(240.0)
                .show_ui(ui, |ui| {
                    let current = EntityRef::new("", &status_key, &status_display);
                    for status in status_choices(statuses, &current) {
                        let selected = status.key == status_key;
                        if ui.selectable_label(selected, &status.display).clicked() && !selected {
                            action = Some(PanelAction::SetStatus(status.key.clone()));
                        }
                    }
                });
            ui.end_row();

            ui.label(
                RichText::new("Исполнитель")
                    .font(regular(12.0))
                    .color(MUTED()),
            );
            ui.horizontal(|ui| {
                if let Some(choice) = assignee_combo(
                    ui,
                    "assignee_combo",
                    &assignee_display,
                    &assignee_login,
                    &dictionaries.users,
                    active,
                ) {
                    action = Some(PanelAction::SetAssignee(choice));
                }
                if let Some(login) = &my_login {
                    if *login != assignee_login
                        && ui
                            .button("назначить меня")
                            .on_hover_text(format!("Назначить исполнителем {login}"))
                            .clicked()
                    {
                        action = Some(PanelAction::SetAssignee(Some(login.clone())));
                    }
                }
                if !assignee_login.is_empty() && ui.small_button("снять").clicked() {
                    action = Some(PanelAction::SetAssignee(None));
                }
            });
            ui.end_row();

            ui.label(
                RichText::new("Приоритет")
                    .font(regular(12.0))
                    .color(MUTED()),
            );
            egui::ComboBox::from_id_salt("priority_combo")
                .selected_text(RichText::new(&priority_display).font(regular(12.5)))
                .width(240.0)
                .show_ui(ui, |ui| {
                    for priority in &dictionaries.priorities {
                        let selected = priority_key.as_deref() == Some(priority.key.as_str());
                        if ui.selectable_label(selected, &priority.display).clicked() {
                            action = Some(PanelAction::SetPriority(priority.key.clone()));
                        }
                    }
                });
            ui.end_row();

            ui.label(RichText::new("Тип").font(regular(12.0)).color(MUTED()));
            egui::ComboBox::from_id_salt("type_combo")
                .selected_text(RichText::new(&type_display).font(regular(12.5)))
                .width(240.0)
                .show_ui(ui, |ui| {
                    for kind in issue_types {
                        let selected = type_key.as_deref() == Some(kind.key.as_str());
                        if ui.selectable_label(selected, &kind.display).clicked() {
                            action = Some(PanelAction::SetIssueType(kind.key.clone()));
                        }
                    }
                });
            ui.end_row();

            ui.label(RichText::new("Срок").font(regular(12.0)).color(MUTED()));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut open.deadline_draft)
                        .desired_width(120.0)
                        .hint_text("ГГГГ-ММ-ДД"),
                );
                if ui.small_button("Применить").clicked() {
                    action = Some(PanelAction::SetDeadline(open.deadline_draft.clone()));
                }
                if has_deadline && ui.small_button("снять").clicked() {
                    open.deadline_draft.clear();
                    action = Some(PanelAction::SetDeadline(String::new()));
                }
            });
            ui.end_row();
        });

    let _ = open;

    action
}

/// Варианты статуса для выпадающего списка.
///
/// Порядок задаёт доска, повторов быть не должно — статус может стоять в
/// нескольких колонках. Текущий статус добавляем, даже если его нет на доске:
/// иначе в списке не было бы выбранного пункта.
fn status_choices<'a>(statuses: &'a [EntityRef], current: &'a EntityRef) -> Vec<&'a EntityRef> {
    let mut choices: Vec<&EntityRef> = Vec::new();
    for status in statuses {
        if !choices.iter().any(|known| known.key == status.key) {
            choices.push(status);
        }
    }
    if !choices.iter().any(|known| known.key == current.key) {
        choices.insert(0, current);
    }
    choices
}

/// Заголовок: текст без рамки, по клику — поле ввода с кнопками.
///
/// Панель не меняет состояние сама: она сообщает о намерении, а решает модель.
fn title(ui: &mut egui::Ui, open: &mut OpenIssue, summary: &str) -> Option<PanelAction> {
    if !open.title_editing {
        let label = ui.add(
            egui::Label::new(RichText::new(summary).font(bold(18.0)).color(TEXT()))
                .sense(Sense::click()),
        );
        if label.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }
        return label.clicked().then_some(PanelAction::StartEditTitle);
    }

    ui.add(
        TextEdit::multiline(&mut open.title_draft)
            .font(bold(18.0))
            .desired_rows(2)
            .desired_width(ui.available_width()),
    );

    let mut action = None;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let saving = open.title_state.is_saving();
        let draft = open.title_draft.trim();
        let changed = draft != summary.trim();
        let can_save = changed && !draft.is_empty() && !saving;

        if ui
            .add_enabled(can_save, egui::Button::new("Сохранить"))
            .clicked()
        {
            action = Some(PanelAction::SaveTitle(draft.to_owned()));
        }
        if ui
            .add_enabled(!saving, egui::Button::new("Отмена"))
            .clicked()
        {
            action = Some(PanelAction::CancelEditTitle);
        }
        if saving {
            ui.spinner();
            ui.label(
                RichText::new("Сохраняю…")
                    .font(regular(10.5))
                    .color(MUTED()),
            );
        }
    });

    // Ошибка — у самого поля: правка не потеряна, но и не сохранена, и это
    // должно быть видно на месте, а не только в нижней строке окна.
    if let Some(error) = open.title_state.error() {
        ui.label(RichText::new(error).font(regular(11.0)).color(DANGER()));
        ui.label(
            RichText::new("Текст остался здесь: повторите, когда появится сеть")
                .font(regular(10.5))
                .color(MUTED()),
        );
    }

    action
}

fn chips(
    ui: &mut egui::Ui,
    status: &ft_core::EntityRef,
    priority: Option<&ft_core::EntityRef>,
    queue: Option<&ft_core::EntityRef>,
    kind: Option<&ft_core::EntityRef>,
) {
    ui.horizontal_wrapped(|ui| {
        chip(ui, &status.display, &status.key);
        if let Some(priority) = priority {
            chip(ui, &priority.display, &priority.key);
        }
        if let Some(queue) = queue {
            chip(ui, &queue.display, "queue");
        }
        if let Some(kind) = kind {
            chip(ui, &kind.display, "type");
        }
    });
}

fn chip(ui: &mut egui::Ui, text: &str, kind: &str) {
    let color = match kind {
        "closed" | "resolved" => SUCCESS(),
        "inProgress" => ACCENT(),
        _ => MUTED(),
    };

    Frame::NONE
        .fill(BG())
        .corner_radius(CornerRadius::same(6))
        .stroke(Stroke::new(1.0, BORDER()))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            // Метка не переносится внутри рамки: иначе «Задача» ломается
            // пополам у края панели вместо переноса целиком.
            ui.add(
                egui::Label::new(RichText::new(text).font(regular(12.0)).color(color))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
        });
}

fn description_section(
    ui: &mut egui::Ui,
    open: &mut OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
    users: &[User],
) -> Option<PanelAction> {
    let (description_empty, key, document) = {
        let Some(issue) = &open.issue else {
            return None;
        };
        let document = match &open.description_doc {
            Some(document) => Arc::clone(document),
            None => Arc::new(ft_wiki::parse(&issue.description)),
        };
        (
            issue.description.trim().is_empty(),
            issue.key.clone(),
            document,
        )
    };
    let editing = open.description_editing;
    let mut action = None;

    ui.horizontal(|ui| {
        ui.label(RichText::new("Описание").font(bold(13.0)).color(MUTED()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !editing
                && ui
                    .add(
                        egui::Button::new(RichText::new("Редактировать").font(regular(11.0)))
                            .frame(false),
                    )
                    .clicked()
            {
                action = Some(PanelAction::StartEditDescription);
            }
        });
    });
    ui.add_space(6.0);

    if editing {
        let editor_id = ui.make_persistent_id(("description-editor", key.as_str()));
        if let Some(paste) = markdown_field(
            ui,
            editor_id,
            DraftTarget::Description,
            &mut open.description_draft,
            10,
            "Markdown. Ctrl+V — вложить файл или картинку",
            users,
        ) {
            action = Some(paste);
        }
        ui.add_space(6.0);

        let uploading = open.is_uploading(&DraftTarget::Description);
        let saving = open.description_state.is_saving();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!saving && !uploading, egui::Button::new("Сохранить"))
                .clicked()
            {
                action = Some(PanelAction::SaveDescription);
            }
            if ui
                .add_enabled(!saving && !uploading, egui::Button::new("Отмена"))
                .clicked()
            {
                action = Some(PanelAction::CancelEditDescription);
            }
            if saving {
                ui.spinner();
                ui.label(
                    RichText::new("Сохраняю…")
                        .font(regular(10.5))
                        .color(MUTED()),
                );
            }
            if uploading {
                ui.spinner();
                ui.label(
                    RichText::new("Загружаю вложение…")
                        .font(regular(10.5))
                        .color(MUTED()),
                );
            }
        });

        // Редактор описывает состояние правки сам: текст никуда не делся,
        // и повторять есть что.
        if let Some(error) = open.description_state.error() {
            ui.label(RichText::new(error).font(regular(11.0)).color(DANGER()));
            ui.label(
                RichText::new("Текст остался здесь: повторите, когда появится сеть")
                    .font(regular(10.5))
                    .color(MUTED()),
            );
        }

        return action;
    }

    if description_empty {
        ui.label(
            RichText::new("Описание пустое")
                .font(regular(12.0))
                .color(MUTED()),
        );
        return action;
    }

    // В обычном режиме текст рисуется как есть, без рамки: рамка — признак
    // того, что поле можно править, и появляется только в редакторе.
    // В описании задачи имеют смысл только её собственные вложения: файлы
    // комментариев показываются под своими комментариями.
    let attachments: Vec<Attachment> = open
        .attachments
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|attachment| attachment.is_task_level())
        .cloned()
        .collect();
    let context = DescriptionContext {
        issue: &key,
        attachments: &attachments,
        images,
        scope: egui::Id::unique(("description", key.as_str())),
    };

    if let Some(id) = description::show(ui, document.as_ref(), &context) {
        if let Some(attachment) = attachments
            .iter()
            .find(|attachment| attachment.id == id.to_string())
        {
            action = Some(PanelAction::OpenAttachment(attachment.clone()));
        }
    }

    action
}

fn attachments(
    ui: &mut egui::Ui,
    open: &OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
) -> Option<PanelAction> {
    let Some(all_attachments) = &open.attachments else {
        loading(ui, "Вложения");
        return None;
    };
    // `GET /issues/{key}/attachments` отдаёт и файлы комментариев. В блоке
    // вложений самой задачи им не место: у каждого комментария свой ряд.
    let attachments: Vec<Attachment> = all_attachments
        .iter()
        .filter(|attachment| attachment.is_task_level())
        .cloned()
        .collect();
    if attachments.is_empty() {
        return None;
    }

    let key = open.key.clone();
    let mut tiles: Vec<(Rect, String)> = Vec::new();

    // Плитки в строку: столбец с именами файлов отодвигал комментарии
    // за нижний край окна. Кнопки «скачать» и «удалить» появляются при
    // наведении поверх ряда, поэтому место под них не резервируется.
    ui.horizontal_wrapped(|ui| {
        let mut action = None;
        ui.label(
            RichText::new(format!("Вложения · {}", attachments.len()))
                .font(bold(13.0))
                .color(MUTED()),
        );
        ui.add_space(6.0);

        for attachment in &attachments {
            let texture = images.get(&crate::attachments::image_key(&key, &attachment.id));
            let (rect, clicked) = crate::attachments::tile(ui, attachment, texture);
            if clicked {
                action = Some(PanelAction::OpenAttachment(attachment.clone()));
            }
            tiles.push((rect, attachment.id.clone()));
        }

        if let Some(index) = crate::attachments::shown_action(ui, key.as_str(), &tiles) {
            let attachment = &attachments[index];
            if let Some(next) = crate::attachments::actions(ui, tiles[index].0, attachment) {
                action = Some(match next {
                    crate::attachments::AttachmentAction::Download => {
                        PanelAction::DownloadAttachment(attachment.clone())
                    }
                    crate::attachments::AttachmentAction::Remove => {
                        PanelAction::RemoveAttachment(attachment.clone())
                    }
                });
            }
        }

        action
    })
    .inner
}

fn comments(
    ui: &mut egui::Ui,
    open: &mut OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
    me: Option<&ft_core::User>,
    users: &[User],
) -> Option<PanelAction> {
    let Some(count) = open.comments.as_ref().map(Vec::len) else {
        loading(ui, "Комментарии");
        return None;
    };

    if count == 0 {
        ui.label(
            RichText::new("Комментариев нет")
                .font(regular(12.0))
                .color(MUTED()),
        );
        ui.add_space(8.0);
    }

    let mut action = None;
    let attachment_list = open.attachments.clone().unwrap_or_default();

    if let Some(comments) = &open.comments {
        for comment in comments {
            let editing = open.editing_comment.as_deref() == Some(comment.id.as_str());
            let mine = match (&comment.author, me) {
                (Some(author), Some(me)) => author.id == me.id,
                _ => false,
            };
            let document = open
                .comment_docs
                .get(&comment.id)
                .map(Arc::clone)
                .unwrap_or_else(|| Arc::new(ft_wiki::parse(&comment.text)));
            let context = DescriptionContext {
                issue: &open.key,
                attachments: &attachment_list,
                images,
                scope: egui::Id::unique(("comment", open.key.as_str(), comment.id.as_str())),
            };

            Frame::NONE
                .fill(PANEL())
                .corner_radius(CornerRadius::same(8))
                .stroke(Stroke::new(
                    if editing { 1.5 } else { 1.0 },
                    if editing { ACCENT() } else { BORDER() },
                ))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let avatar_texture = if mine {
                        me.and_then(|me| me.avatar_url.as_ref())
                            .and_then(|url| images.get(&crate::attachments::avatar_key(url)))
                    } else {
                        None
                    };

                    ui.horizontal(|ui| {
                        if let Some(author) = &comment.author {
                            avatar(ui, author, 20.0, avatar_texture);
                            ui.label(
                                RichText::new(&author.display)
                                    .font(bold(12.5))
                                    .color(TEXT()),
                            );
                        }
                        if let Some(at) = comment.created_at.as_ref() {
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format_comment_date(Some(at)))
                                    .font(regular(10.5))
                                    .color(MUTED()),
                            );
                        }

                        if !editing {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if mine
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("изменить").font(regular(11.0)),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                {
                                    action = Some(PanelAction::StartEditComment(
                                        comment.id.clone(),
                                        comment.text.clone(),
                                    ));
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("ответить").font(regular(11.0)),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    action = Some(PanelAction::ReplyToComment(comment.id.clone()));
                                }
                            });
                        }
                    });
                    ui.add_space(4.0);

                    if editing {
                        let target = DraftTarget::Comment(comment.id.clone());
                        let editor_id =
                            ui.make_persistent_id(("comment-edit", comment.id.as_str()));
                        if let Some(paste) = markdown_field(
                            ui,
                            editor_id,
                            target.clone(),
                            &mut open.comment_edit_draft,
                            3,
                            "Markdown. Ctrl+V — файл или картинка",
                            users,
                        ) {
                            action = Some(paste);
                        }
                        ui.add_space(6.0);

                        let uploading = open.uploads.iter().any(|pending| pending.target == target);
                        ui.horizontal(|ui| {
                            let ready = !open.comment_edit_draft.trim().is_empty() && !uploading;
                            if ui
                                .add_enabled(ready, egui::Button::new("Сохранить"))
                                .clicked()
                            {
                                action = Some(PanelAction::SaveCommentEdit);
                            }
                            if ui
                                .add_enabled(!uploading, egui::Button::new("Отмена"))
                                .clicked()
                            {
                                action = Some(PanelAction::CancelCommentEdit);
                            }
                            if uploading {
                                ui.spinner();
                                ui.label(
                                    RichText::new("Загружаю вложение…")
                                        .font(regular(10.5))
                                        .color(MUTED()),
                                );
                            }
                        });
                    } else {
                        let clicked = description::show(ui, document.as_ref(), &context);
                        if let Some(attachment) = clicked.and_then(|id| {
                            context
                                .attachments
                                .iter()
                                .find(|attachment| attachment.id == id.to_string())
                        }) {
                            action = Some(PanelAction::OpenAttachment(attachment.clone()));
                        }
                    }
                });

            // Вложения комментария — тот же ряд плиток, что и у задачи:
            // по клику превью, при наведении — «скачать».
            if !editing {
                if let Some(next) =
                    comment_attachments(ui, comment, &attachment_list, &open.key, images)
                {
                    action = Some(next);
                }
            }
            ui.add_space(6.0);
        }
    }

    // Поле нового комментария.
    let editor_id = ui.make_persistent_id(("comment-draft", open.key.as_str()));
    if let Some(paste) = markdown_field(
        ui,
        editor_id,
        DraftTarget::NewComment,
        &mut open.comment_draft,
        3,
        "Написать комментарий… Ctrl+V — файл или картинка",
        users,
    ) {
        action = Some(paste);
    }
    if open.focus_comment {
        open.focus_comment = false;
        ui.memory_mut(|memory| memory.request_focus(editor_id));
        if let Some(mut state) = TextEditState::load(ui.ctx(), editor_id) {
            let end = open.comment_draft.chars().count();
            state
                .cursor
                .set_char_range(Some(CCursorRange::one(CCursor::new(end))));
            state.store(ui.ctx(), editor_id);
        }
    }
    ui.add_space(6.0);

    let uploading = open.is_uploading(&DraftTarget::NewComment);
    ui.horizontal(|ui| {
        let ready = !open.comment_draft.trim().is_empty() && !uploading;
        if ui
            .add_enabled(ready, egui::Button::new("Отправить"))
            .clicked()
            && action.is_none()
        {
            action = Some(PanelAction::SubmitComment);
        }
        if uploading {
            ui.spinner();
            ui.label(
                RichText::new("Загружаю вложение…")
                    .font(regular(10.5))
                    .color(MUTED()),
            );
        }
    });

    action
}

/// Вкладки в нижней части карточки: обсуждение и история изменений.
///
/// Возвращает выбранную вкладку, только если пользователь переключил её.
fn issue_tabs(ui: &mut egui::Ui, open: &OpenIssue) -> Option<IssueTab> {
    let comments = match &open.comments {
        Some(comments) => format!("Комментарии · {}", comments.len()),
        None => "Комментарии".to_owned(),
    };
    let history = match &open.history {
        Some(Ok(entries)) => format!("История · {}", entries.len()),
        _ => "История".to_owned(),
    };

    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        for (tab, label) in [(IssueTab::Comments, comments), (IssueTab::History, history)] {
            let selected = open.bottom_tab == tab;
            let color = if selected { ACCENT() } else { MUTED() };
            let font = if selected { bold(13.0) } else { regular(13.0) };
            let response = ui
                .add(egui::Button::new(RichText::new(label).font(font).color(color)).frame(false))
                .on_hover_cursor(CursorIcon::PointingHand);
            if selected {
                let rect = response.rect;
                let y = rect.bottom() + 2.0;
                ui.painter().line_segment(
                    [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
                    Stroke::new(2.0, ACCENT()),
                );
            }
            if response.clicked() && !selected {
                picked = Some(tab);
            }
        }
    });
    picked
}

/// История изменений карточки: автор, действие, время и подробности.
fn history(
    ui: &mut egui::Ui,
    open: &OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
    me: Option<&ft_core::User>,
) {
    let entries = match &open.history {
        None => {
            loading(ui, "История");
            return;
        }
        Some(Err(message)) => {
            ui.label(
                RichText::new("Не удалось загрузить историю")
                    .font(bold(12.0))
                    .color(DANGER()),
            );
            ui.label(RichText::new(message).font(regular(11.5)).color(MUTED()));
            return;
        }
        Some(Ok(entries)) => entries,
    };

    if entries.is_empty() {
        ui.label(
            RichText::new("Событий пока нет")
                .font(regular(12.0))
                .color(MUTED()),
        );
        return;
    }

    for entry in entries {
        ui.horizontal(|ui| {
            if let Some(author) = &entry.author {
                let texture = author
                    .avatar_url
                    .as_ref()
                    .or_else(|| {
                        me.filter(|me| me.id == author.id)
                            .and_then(|me| me.avatar_url.as_ref())
                    })
                    .and_then(|url| images.get(&crate::attachments::avatar_key(url)));
                avatar(ui, author, 22.0, texture);
            } else {
                ui.add_space(22.0);
            }

            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(author) = &entry.author {
                        ui.label(
                            RichText::new(&author.display)
                                .font(bold(12.5))
                                .color(TEXT()),
                        );
                    } else {
                        ui.label(
                            RichText::new("Автор не указан")
                                .font(bold(12.5))
                                .color(MUTED()),
                        );
                    }
                    ui.label(
                        RichText::new(entry.kind.label())
                            .font(regular(12.0))
                            .color(TEXT()),
                    );
                    if let Some(at) = entry.at.as_ref() {
                        ui.label(
                            RichText::new(format!("· {}", format_comment_date(Some(at))))
                                .font(regular(11.0))
                                .color(MUTED()),
                        );
                    }
                });
                for change in &entry.changes {
                    history_change(ui, change);
                }
            });
        });
        ui.add_space(10.0);
    }
}

/// Одна строка «что изменилось» внутри события истории.
fn history_change(ui: &mut egui::Ui, change: &HistoryChange) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("{}:", change.title))
                .font(regular(11.5))
                .color(MUTED()),
        );
        if let Some(before) = &change.before {
            let text = RichText::new(before).font(regular(11.5)).color(MUTED());
            ui.label(if change.removed && change.after.is_none() {
                text.strikethrough()
            } else {
                text
            });
        }
        if change.before.is_some() && change.after.is_some() {
            ui.label(RichText::new("→").font(regular(11.5)).color(MUTED()));
        }
        if let Some(after) = &change.after {
            ui.label(RichText::new(after).font(regular(11.5)).color(TEXT()));
        }
    });
}

/// Поле Markdown, общее для описания и комментариев.
///
/// Одинаковые шрифт, подсказка и обработка `Ctrl+V`: иначе поля незаметно
/// расходились — в одном вставка картинки работала, в другом нет.
fn markdown_field(
    ui: &mut egui::Ui,
    id: egui::Id,
    target: DraftTarget,
    text: &mut String,
    rows: usize,
    hint: &str,
    users: &[User],
) -> Option<PanelAction> {
    // Список пользователей рисуем до поля, обычным виджетом: всплывающее
    // окно поверх панели не получало нажатий, и выбрать человека было нельзя.
    if let Some(pick) = mention_menu(ui, id, text, users) {
        apply_mention(ui, id, text, pick);
    }

    let paste = paste_action(ui, id, target, text);
    TextEdit::multiline(text)
        .id(id)
        .desired_rows(rows)
        .desired_width(ui.available_width())
        .font(regular(13.0))
        .hint_text(hint)
        .show(ui);
    paste
}

/// Выбранный в списке пользователь и границы набранного `@…`.
struct MentionPick {
    login: String,
    start: usize,
    end: usize,
}

/// Список пользователей после `@`: подсказка для призыва.
///
/// Рисуется обычным виджетом над полем: так нажатие гарантированно доходит
/// до строки списка. Выбранный логин подставляет [`apply_mention`].
fn mention_menu(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &str,
    users: &[User],
) -> Option<MentionPick> {
    if !ui.memory(|memory| memory.has_focus(id)) {
        return None;
    }
    let state = TextEditState::load(ui.ctx(), id)?;
    let range = state.cursor.char_range()?;
    if range.primary.index != range.secondary.index {
        return None;
    }
    let at: usize = range.primary.index.into();

    let before: String = text.chars().take(at).collect();
    let at_sign = before.rfind('@')?;
    let query = &before[at_sign + 1..];
    if query.chars().count() > 24 || query.contains(char::is_whitespace) {
        return None;
    }
    if let Some(previous) = before[..at_sign].chars().next_back() {
        if previous.is_alphanumeric() || matches!(previous, '@' | '.') {
            return None;
        }
    }

    let query = query.to_lowercase();
    let matches: Vec<&User> = users
        .iter()
        .filter(|user| {
            user.login.as_deref().is_some_and(|login| {
                login.to_lowercase().contains(&query)
                    || user.display.to_lowercase().contains(&query)
            })
        })
        .take(8)
        .collect();
    if matches.is_empty() {
        return None;
    }

    let start = before[..at_sign].chars().count();
    let mut pick = None;
    egui::Frame::popup(ui.style()).show(ui, |ui| {
        ui.set_min_width(240.0);
        for user in &matches {
            let login = user.login.as_deref().unwrap_or_default();
            let label = format!("{}  @{login}", user.display);
            if ui.selectable_label(false, label).clicked() {
                pick = Some(MentionPick {
                    login: login.to_owned(),
                    start,
                    end: at,
                });
            }
        }
    });
    pick
}

/// Заменяет набранное `@…` логином и ставит каретку после пробела.
fn apply_mention(ui: &mut egui::Ui, id: egui::Id, text: &mut String, pick: MentionPick) {
    let mut chars: Vec<char> = text.chars().collect();
    let insertion: Vec<char> = format!("@{} ", pick.login).chars().collect();
    let end = pick.end.min(chars.len());
    let start = pick.start.min(end);
    chars.splice(start..end, insertion.iter().copied());
    *text = chars.into_iter().collect();

    let cursor = start + insertion.len();
    if let Some(mut state) = TextEditState::load(ui.ctx(), id) {
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(cursor))));
        state.store(ui.ctx(), id);
    }
    ui.memory_mut(|memory| memory.request_focus(id));
}

/// Вложения, на которые ссылается комментарий.
///
/// Показываем те же плитки, что и под задачей: клик открывает превью, а при
/// наведении появляется «скачать». Удалять вложение из комментария нельзя —
/// это сделало бы текст битым, поэтому кнопки удаления здесь нет.
fn comment_attachments(
    ui: &mut egui::Ui,
    comment: &Comment,
    attachments: &[Attachment],
    issue: &IssueKey,
    images: &HashMap<String, egui::TextureHandle>,
) -> Option<PanelAction> {
    // Владелец файла указан сервером: вложение с `commentId` этого
    // комментария и есть его вложение, даже если в тексте на него не сослались.
    let shown: Vec<&Attachment> = attachments
        .iter()
        .filter(|attachment| comment.owns_attachment(attachment))
        .collect();
    if shown.is_empty() {
        return None;
    }

    let salt = format!("comment:{}", comment.id);
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!("Вложения · {}", shown.len()))
                .font(regular(11.0))
                .color(MUTED()),
        );
        ui.add_space(4.0);

        let mut tiles: Vec<(Rect, String)> = Vec::new();
        for attachment in &shown {
            let texture = images.get(&crate::attachments::image_key(issue, &attachment.id));
            let (rect, clicked) = crate::attachments::tile(ui, attachment, texture);
            if clicked {
                action = Some(PanelAction::OpenAttachment((*attachment).clone()));
            }
            tiles.push((rect, attachment.id.clone()));
        }

        if let Some(index) = crate::attachments::shown_action(ui, &salt, &tiles) {
            if crate::attachments::download_in(ui, tiles[index].0, shown[index], &salt) {
                action = Some(PanelAction::DownloadAttachment(shown[index].clone()));
            }
        }
    });
    action
}

/// Перехватывает Ctrl+V, когда в буфере файлы или картинка.
///
/// Обычный текст и дальше вставляет `TextEdit`. Файлы из Проводника он
/// подставил бы путями, а картинку не умеет вовсе, поэтому такое событие
/// забираем себе и не даём ему дойти до поля.
fn paste_action(
    ui: &mut egui::Ui,
    id: egui::Id,
    target: DraftTarget,
    draft: &str,
) -> Option<PanelAction> {
    if !ui.memory(|memory| memory.has_focus(id)) {
        return None;
    }
    // Нажатие ищется в событиях: при выключенных подсказках eframe Ctrl+V
    // приходит обычной клавишей (см. `clipboard::translate`).
    let pressed = ui.input(|input| {
        input.events.iter().any(|event| {
            matches!(
                event,
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if (*key == egui::Key::V && modifiers.command)
                    || (*key == egui::Key::Insert && modifiers.shift)
            )
        })
    });
    if !pressed {
        return None;
    }

    let paste = crate::clipboard::read()?;
    ui.input_mut(|input| {
        input
            .events
            .retain(|event| !matches!(event, egui::Event::Paste(_)));
    });

    // egui считает позицию каретки в символах, а не в байтах.
    let at = TextEditState::load(ui.ctx(), id)
        .and_then(|state| state.cursor.char_range())
        .map_or_else(|| draft.chars().count(), |range| range.primary.index.into());

    Some(PanelAction::Paste { target, at, paste })
}

/// Типы связей, которые предлагаем.
///
/// API принимает английскую фразу (`depends on`), а не id из `/linktypes`
/// (`depends`): на id Трекер отвечает `400 Unrecognized value`. Ключ здесь —
/// именно фраза для создания. У пришедшей связи в `link_type` лежит id,
/// а направление и id переводит обратно в фразу [`link_relationship`].
///
/// «Родительская» называет выбранную задачу, как в веб-клиенте: она станет
/// родительской для открытой, а открытая — её подзадачей. Поэтому фраза для
/// API — `is subtask for`, а не `is parent task for` (последняя делала бы
/// родительской, наоборот, открытую задачу). «Подзадача» — обратный выбор.
pub const LINK_TYPES: [(&str, &str); 6] = [
    ("relates", "связана с"),
    ("depends on", "зависит от"),
    ("is dependent by", "блокирует"),
    ("duplicates", "дублирует"),
    ("is subtask for", "родительская"),
    ("is parent task for", "подзадача"),
];

/// Какая фраза API соответствует уже пришедшей связи.
///
/// У пришедшей связи в `type` лежит id, а направление показывает, кто
/// родитель. Для иерархии название в интерфейсе называет связанную задачу:
/// «родительская» значит, что она родитель, а открытая — подзадача.
pub fn link_relationship(link: &Link) -> Option<&'static str> {
    match link.link_type.as_str() {
        "relates" => Some("relates"),
        "dependsOn" | "depends" => Some(match link.direction {
            LinkDirection::Inward => "depends on",
            LinkDirection::Outward => "is dependent by",
        }),
        "subtask" => Some(match link.direction {
            LinkDirection::Inward => "is subtask for",
            LinkDirection::Outward => "is parent task for",
        }),
        _ => None,
    }
}

/// Как называется тип связи для интерфейса.
pub fn link_type_title(key: &str) -> String {
    LINK_TYPES
        .iter()
        .find(|(known, _)| *known == key)
        .map_or_else(|| key.to_owned(), |(_, title)| (*title).to_owned())
}

/// Ширины колонок строки связи.
///
/// Считаются от ширины панели, чтобы таблица подстраивалась под её размер.
#[derive(Clone, Copy)]
struct LinkColumns {
    key: f32,
    summary: f32,
    status: f32,
    assignee: f32,
    menu: f32,
}

fn link_columns(ui: &egui::Ui) -> LinkColumns {
    let available = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let menu = 22.0;
    let key = (available * 0.17).clamp(58.0, 84.0);
    let status = (available * 0.18).clamp(76.0, 112.0);
    let assignee = (available * 0.24).clamp(90.0, 150.0);
    let summary = (available - key - status - assignee - menu - gap * 4.0).max(90.0);

    LinkColumns {
        key,
        summary,
        status,
        assignee,
        menu,
    }
}

/// Группа связей одного типа.
struct LinkGroup {
    key: String,
    title: String,
    links: Vec<Link>,
}

/// Название группы в интерфейсе.
///
/// В веб-клиенте группа называется по типу связи; для иерархии это
/// «Подзадачи» и «Родительская задача».
fn link_group_title(relationship: Option<&str>, fallback: &str) -> String {
    match relationship {
        Some("relates") => "Связанные".to_owned(),
        Some("depends on") => "Зависит от".to_owned(),
        Some("is dependent by") => "Блокирует".to_owned(),
        Some("duplicates") => "Дублирует".to_owned(),
        Some("is subtask for") => "Родительская задача".to_owned(),
        Some("is parent task for") => "Подзадачи".to_owned(),
        _ => fallback.to_owned(),
    }
}

/// Группирует связи по типу, сохраняя порядок первого появления.
fn group_links(links: Vec<Link>) -> Vec<LinkGroup> {
    let mut groups: Vec<LinkGroup> = Vec::new();
    for link in links {
        let relationship = link_relationship(&link);
        let key = relationship
            .map(|key| key.to_owned())
            .unwrap_or_else(|| link.label.clone());
        let title = link_group_title(relationship, &link.label);

        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.links.push(link);
        } else {
            groups.push(LinkGroup {
                key,
                title,
                links: vec![link],
            });
        }
    }
    groups
}

/// Шапка таблицы связей: те же колонки, что и у строк.
fn link_column_header(ui: &mut egui::Ui) {
    Frame::NONE
        .inner_margin(Margin::symmetric(10, 0))
        .show(ui, |ui| {
            let columns = link_columns(ui);
            ui.horizontal(|ui| {
                let mut column = |width: f32, text: &str| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(width, 18.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(RichText::new(text).font(regular(10.5)).color(MUTED()));
                        },
                    );
                };
                column(columns.key, "Ключ");
                column(columns.summary, "Задача");
                column(columns.status, "Статус");
                column(columns.assignee, "Исполнитель");
            });
        });
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(4.0);
}

/// Одна строка связи: ключ, название, статус, исполнитель и меню.
fn link_row(
    ui: &mut egui::Ui,
    link: &Link,
    relationship: Option<&str>,
    images: &HashMap<String, egui::TextureHandle>,
    me: Option<&ft_core::User>,
    action: &mut Option<PanelAction>,
) {
    let columns = link_columns(ui);
    let closed = link.is_closed();

    Frame::NONE
        .fill(PANEL())
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0, BORDER()))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(columns.key, 22.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let target = ui.add(
                            egui::Label::new(
                                RichText::new(link.target_key.as_str())
                                    .font(mono(11.5))
                                    .color(ACCENT()),
                            )
                            .sense(Sense::click()),
                        );
                        if target.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if target.clicked() {
                            *action = Some(PanelAction::OpenIssue(link.target_key.clone()));
                        }
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(columns.summary, 22.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        if !link.target_summary.is_empty() {
                            let mut summary = RichText::new(&link.target_summary)
                                .font(regular(12.0))
                                .color(TEXT());
                            if closed {
                                summary = summary.strikethrough();
                            }
                            ui.add(egui::Label::new(summary).truncate())
                                .on_hover_text(&link.target_summary);
                        }
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(columns.status, 22.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        link_status_badge(
                            ui,
                            link.target_status.as_ref(),
                            link.target_status_category.as_deref(),
                        );
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(columns.assignee, 22.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        link_assignee(ui, link.target_assignee.as_ref(), images, me);
                    },
                );

                ui.add_space(columns.menu - 22.0);
                dots_menu_button(ui, "Действия со связью", |ui| {
                    ui.menu_button("Изменить тип связи", |ui| {
                        for (key, title) in LINK_TYPES {
                            let picked = relationship == Some(key);
                            if ui.add_enabled(!picked, egui::Button::new(title)).clicked() {
                                *action = Some(PanelAction::ChangeLinkType {
                                    link_id: link.id.clone(),
                                    target: link.target_key.clone(),
                                    relationship: (*key).to_owned(),
                                });
                                ui.close();
                            }
                        }
                    });
                    if ui
                        .button(RichText::new("Удалить связь").color(DANGER()))
                        .clicked()
                    {
                        *action = Some(PanelAction::RemoveLink(link.id.clone()));
                        ui.close();
                    }
                });
            });
        });
}

/// Связи задачи: строки сгруппированы по типу, как в веб-клиенте.
///
/// Каждая группа сворачивается отдельно; состояние помнит egui, поэтому
/// после перерисовки и повторного открытия задачи группы остаются как были.
fn links_section(
    ui: &mut egui::Ui,
    open: &mut OpenIssue,
    images: &HashMap<String, egui::TextureHandle>,
    me: Option<&ft_core::User>,
) -> Option<PanelAction> {
    let Some(links) = open.links.clone() else {
        loading(ui, "Связи");
        return None;
    };
    let issue_key = open.key.clone();
    let mut action = None;

    ui.label(
        RichText::new(if links.is_empty() {
            "Связанные задачи".to_owned()
        } else {
            format!("Связанные задачи · {}", links.len())
        })
        .font(bold(13.0))
        .color(MUTED()),
    );
    ui.add_space(6.0);

    // Новая связь добавляется в диалоге: найти задачу или создать новую.
    if ui
        .button(RichText::new("Добавить связь").font(regular(12.0)))
        .clicked()
    {
        action = Some(PanelAction::OpenLinkDialog);
    }
    ui.add_space(6.0);

    if links.is_empty() {
        return action;
    }

    link_column_header(ui);

    for group in group_links(links) {
        let title = format!("{} {}", group.title, group.links.len());
        egui::CollapsingHeader::new(RichText::new(title).font(bold(12.5)).color(TEXT()))
            .id_salt(("link_group", issue_key.as_str(), group.key.as_str()))
            .default_open(true)
            .show_unindented(ui, |ui| {
                ui.add_space(4.0);
                for link in group.links {
                    let relationship = link_relationship(&link);
                    link_row(ui, &link, relationship, images, me, &mut action);
                    ui.add_space(4.0);
                }
            });
        ui.add_space(6.0);
    }

    action
}

/// Статус связанной задачи: цветная плашка, как в веб-клиенте.
fn link_status_badge(ui: &mut egui::Ui, status: Option<&EntityRef>, category: Option<&str>) {
    let Some(status) = status else {
        ui.label(RichText::new("—").font(regular(11.5)).color(MUTED()));
        return;
    };

    let color = status_color(category);
    let background = if crate::theme::is_high_contrast() {
        // В контрастной схеме полупрозрачная подложка может слиться с фоном;
        // берём системный цвет кнопок, который гарантированно отличим.
        GHOST()
    } else {
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28)
    };
    Frame::NONE
        .fill(background)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 2.5, color);
                ui.add(
                    egui::Label::new(
                        RichText::new(&status.display)
                            .font(regular(11.0))
                            .color(color),
                    )
                    .truncate(),
                );
            });
        });
}

/// Исполнитель связанной задачи: аватарка и имя, как на карточке.
fn link_assignee(
    ui: &mut egui::Ui,
    assignee: Option<&ft_core::User>,
    images: &HashMap<String, egui::TextureHandle>,
    me: Option<&ft_core::User>,
) {
    let Some(assignee) = assignee else {
        ui.label(RichText::new("—").font(regular(11.5)).color(MUTED()));
        return;
    };

    let texture = assignee
        .avatar_url
        .as_ref()
        .or_else(|| {
            me.filter(|me| me.id == assignee.id)
                .and_then(|me| me.avatar_url.as_ref())
        })
        .and_then(|url| images.get(&crate::attachments::avatar_key(url)));

    avatar(ui, assignee, 20.0, texture);
    ui.add(
        egui::Label::new(
            RichText::new(&assignee.display)
                .font(regular(11.5))
                .color(TEXT()),
        )
        .truncate(),
    );
}

/// Дата события в заголовке комментария или истории.
///
/// Трекер присылает время со смещением `+0000`, а человек ждёт привычные
/// часы своего компьютера — как в веб-клиенте.
fn format_comment_date(at: Option<&chrono::DateTime<chrono::FixedOffset>>) -> String {
    at.map(|at| {
        at.with_timezone(&chrono::Local)
            .format("%d.%m.%Y %H:%M")
            .to_string()
    })
    .unwrap_or_default()
}

fn loading(ui: &mut egui::Ui, what: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(12.0));
        ui.label(
            RichText::new(format!("{what}: загружаю…"))
                .font(regular(11.5))
                .color(MUTED()),
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::model::{BoardModel, FieldState};
    use crate::worker::Event;
    use ft_core::{EntityRef, Issue};

    #[test]
    fn comment_date_is_shown_in_the_header() {
        let at = chrono::DateTime::parse_from_str(
            "2026-12-08T19:35:00.000+0300",
            "%Y-%m-%dT%H:%M:%S%.3f%z",
        )
        .expect("дата разбирается");

        let local = at
            .with_timezone(&chrono::Local)
            .format("%d.%m.%Y %H:%M")
            .to_string();
        assert_eq!(format_comment_date(Some(&at)), local);
        assert_eq!(format_comment_date(None), "");
    }

    fn issue() -> Issue {
        Issue {
            key: IssueKey::parse("A-1").expect("ключ корректен"),
            summary: "Задача".to_owned(),
            description: "Описание".to_owned(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    /// API принимает фразу, а не id из `/linktypes`: на id он отвечает 400.
    #[test]
    fn link_types_send_api_phrases() {
        for (key, _) in LINK_TYPES {
            assert!(
                !matches!(key, "dependsOn" | "blocks" | "parent"),
                "id из справочника Трекер отвергает: {key}"
            );
        }
        assert!(LINK_TYPES.iter().any(|(key, _)| *key == "relates"));
        assert!(LINK_TYPES.iter().any(|(key, _)| *key == "depends on"));
        assert_eq!(link_type_title("depends on"), "зависит от");
    }

    /// «Родительская» — это выбранная задача, поэтому открытая становится
    /// подзадачей. Фраза `is parent task for` делала бы наоборот.
    #[test]
    fn parent_relationship_makes_the_picked_issue_the_parent() {
        let (key, _) = LINK_TYPES
            .iter()
            .find(|(_, title)| *title == "родительская")
            .expect("тип «родительская» есть");

        assert_eq!(*key, "is subtask for");
    }

    /// В списке связей подпись называет связанную задачу: «родительская»
    /// значит, что она родитель, а не что открытая задача — родитель.
    #[test]
    fn parent_link_title_follows_the_linked_issue() {
        let link = |direction| Link {
            id: "7".to_owned(),
            direction,
            link_type: "subtask".to_owned(),
            label: "Подпись API".to_owned(),
            target_key: IssueKey::parse("A-2").expect("ключ корректен"),
            target_summary: "Другая".to_owned(),
            target_status: None,
            target_status_category: None,
            target_assignee: None,
        };

        let parent = link(LinkDirection::Inward);
        let relationship = link_relationship(&parent).expect("тип связи известен");
        assert_eq!(relationship, "is subtask for");
        assert_eq!(link_type_title(relationship), "родительская");

        let child = link(LinkDirection::Outward);
        let relationship = link_relationship(&child).expect("тип связи известен");
        assert_eq!(relationship, "is parent task for");
        assert_eq!(link_type_title(relationship), "подзадача");
    }

    /// В списке статусов нет повторов, а текущий виден, даже если его нет
    /// среди статусов доски.
    #[test]
    fn status_choices_keep_board_order_and_add_current() {
        let board = vec![
            EntityRef::new("1", "open", "Открыт"),
            EntityRef::new("2", "inProgress", "В работе"),
            EntityRef::new("3", "open", "Открыт"),
        ];
        let current = EntityRef::new("1", "open", "Открыт");
        let keys: Vec<&str> = status_choices(&board, &current)
            .iter()
            .map(|status| status.key.as_str())
            .collect();
        assert_eq!(keys, ["open", "inProgress"]);

        let closed = EntityRef::new("4", "closed", "Закрыт");
        let keys: Vec<&str> = status_choices(&board, &closed)
            .iter()
            .map(|status| status.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["closed", "open", "inProgress"],
            "текущий статус добавляется первым, если его нет на доске"
        );
    }

    /// Панель с ошибкой сохранения: раскладка не должна падать.
    ///
    /// Глазами такой кадр проверяют по снимку окна, а этот тест ловит
    /// поломки раскладки, которые в модели не видны.
    #[test]
    fn failed_save_renders_without_panic() {
        let mut model = BoardModel::new(Config::default());
        model.open_issue(issue().key.clone());
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue()),
            cached: false,
        });

        let open = model.open.as_mut().expect("задача открыта");
        open.title_editing = true;
        open.title_draft = "Новый заголовок".to_owned();
        open.title_state = FieldState::Failed("сетевая ошибка".to_owned());
        open.description_editing = true;
        open.description_draft = "Новый текст".to_owned();
        open.description_state = FieldState::Failed("сетевая ошибка".to_owned());

        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(900.0, 700.0),
            )),
            ..Default::default()
        };

        let mut action = None;
        let mut output = ctx.run_pass(input, |ctx| {
            egui::Window::new("Задача").show(ctx, |ui| {
                action = show(
                    ui,
                    open,
                    &HashMap::new(),
                    &Dictionaries::default(),
                    &[],
                    &std::collections::HashSet::new(),
                    None,
                );
            });
        });
        // Текстуры — забота настоящего окна: в тесте их некому применить.
        output.textures_delta.clear();

        assert!(action.is_none(), "без ввода панель ничего не нажимает");
    }

    /// Связи группируются по типу в порядке первого появления, чтобы
    /// «Подзадачи» не перемешивались с «Связанными».
    #[test]
    fn links_are_grouped_by_type_in_first_seen_order() {
        let link = |id: &str, link_type: &str, direction, label: &str| Link {
            id: id.to_owned(),
            direction,
            link_type: link_type.to_owned(),
            label: label.to_owned(),
            target_key: IssueKey::parse("A-2").expect("ключ корректен"),
            target_summary: "Задача".to_owned(),
            target_status: None,
            target_status_category: None,
            target_assignee: None,
        };

        let groups = group_links(vec![
            link("1", "subtask", LinkDirection::Outward, "Подзадача"),
            link("2", "relates", LinkDirection::Inward, "Связана с"),
            link("3", "subtask", LinkDirection::Outward, "Подзадача"),
        ]);

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].title, "Подзадачи");
        assert_eq!(groups[0].links.len(), 2);
        assert_eq!(groups[1].title, "Связанные");
        assert_eq!(groups[1].links.len(), 1);
    }

    /// Строка связи с исполнителем и статусом должна раскладываться без
    /// паники: ширины колонок считаются от ширины панели.
    #[test]
    fn link_rows_render_with_status_and_assignee() {
        let mut model = BoardModel::new(Config::default());
        model.open_issue(issue().key.clone());
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue()),
            cached: false,
        });
        model.open.as_mut().expect("задача открыта").links = Some(vec![Link {
            id: "7".to_owned(),
            direction: LinkDirection::Inward,
            link_type: "subtask".to_owned(),
            label: "Подзадача".to_owned(),
            target_key: IssueKey::parse("A-2").expect("ключ корректен"),
            target_summary: "Готовая задача".to_owned(),
            target_status: Some(EntityRef::new("5", "closed", "Закрыт")),
            target_status_category: Some("done".to_owned()),
            target_assignee: Some(ft_core::User::new("42", "Иван Петров")),
        }]);

        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(900.0, 700.0),
            )),
            ..Default::default()
        };

        let mut action = None;
        let mut output = ctx.run_pass(input, |ctx| {
            egui::Window::new("Задача").show(ctx, |ui| {
                action = show(
                    ui,
                    model.open.as_mut().expect("задача открыта"),
                    &HashMap::new(),
                    &Dictionaries::default(),
                    &[],
                    &std::collections::HashSet::new(),
                    None,
                );
            });
        });
        output.textures_delta.clear();

        assert!(action.is_none(), "без ввода панель ничего не нажимает");
    }
}
