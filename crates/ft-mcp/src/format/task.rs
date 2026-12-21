//! Карточка задачи целиком.

use ft_core::{Attachment, Board, Comment, Issue, Link, Transition};

use super::helpers::{clip_block, date, dimensions, human_size};
use super::{MAX_COMMENT, MAX_DESCRIPTION};
use crate::scan::{InlineFile, InlineImage};

/// Всё, что нужно для карточки задачи.
#[derive(Debug)]
pub struct TaskView<'a> {
    pub issue: &'a Issue,
    pub board: Option<&'a Board>,
    pub comments: &'a [Comment],
    pub attachments: &'a [Attachment],
    pub transitions: &'a [Transition],
    pub links: &'a [Link],
    pub images: &'a [InlineImage],
    pub files: &'a [InlineFile],
}

pub fn task(view: &TaskView<'_>) -> String {
    let issue = view.issue;
    let mut text = format!("{} · {}\n", issue.key, issue.summary);

    let column = view
        .board
        .and_then(|board| board.column_of_status(&issue.status.key))
        .map(|column| format!(" · Колонка: {}", column.name))
        .unwrap_or_default();
    text.push_str(&format!(
        "Статус: {} ({}){column}\n",
        issue.status.display, issue.status.key
    ));

    let mut fields = Vec::new();
    if let Some(issue_type) = &issue.issue_type {
        fields.push(format!("Тип: {}", issue_type.display));
    }
    if let Some(priority) = &issue.priority {
        fields.push(format!("Приоритет: {}", priority.display));
    }
    if let Some(queue) = &issue.queue {
        fields.push(format!("Очередь: {}", queue.key));
    }
    if let Some(deadline) = issue.deadline {
        fields.push(format!("Срок: {}", deadline.format("%d.%m.%Y")));
    }
    if !fields.is_empty() {
        text.push_str(&fields.join(" · "));
        text.push('\n');
    }

    text.push_str(&format!(
        "Исполнитель: {} · Создана: {} · Изменена: {}\n",
        issue
            .assignee
            .as_ref()
            .map(|user| user.display.as_str())
            .unwrap_or("не назначен"),
        date(issue.created_at),
        date(issue.updated_at)
    ));

    if let Some(updated) = issue.updated_at {
        text.push_str(&format!("Версия: {}\n", updated.to_rfc3339()));
    }
    text.push_str(&format!("Ссылка: {}\n", issue.web_url()));

    if let Some(parent) = &issue.parent {
        text.push_str(&format!("Родитель: {} ({})\n", parent.key, parent.display));
    }

    // Трекер может вернуть два перехода в один статус: для агента это
    // одно и то же, поэтому повторяющиеся цели не печатаем.
    let mut seen = std::collections::HashSet::new();
    let transitions = if view.transitions.is_empty() {
        "нет доступных переходов".to_owned()
    } else {
        view.transitions
            .iter()
            .filter(|transition| seen.insert(transition.to_status_key.as_str()))
            .map(|transition| {
                format!(
                    "{} ({})",
                    transition.to_status_display, transition.to_status_key
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    text.push_str(&format!("Переходы: {transitions}\n"));

    text.push_str("\n## Описание\n");
    let description = issue.description.trim();
    if description.is_empty() {
        text.push_str("(пусто)\n");
    } else {
        text.push_str(&clip_block(description, MAX_DESCRIPTION));
        text.push('\n');
    }

    text.push_str(&format!("\n## Комментарии ({})\n", view.comments.len()));
    if view.comments.is_empty() {
        text.push_str("Комментариев нет.\n");
    }
    for (position, comment) in view.comments.iter().enumerate() {
        let author = comment
            .author
            .as_ref()
            .map(|author| author.display.as_str())
            .unwrap_or("без автора");
        let id = if comment.id.is_empty() {
            String::new()
        } else {
            format!(" id {} ·", comment.id)
        };
        text.push_str(&format!(
            "\n### [{}]{id} {author} · {}\n",
            position + 1,
            date(comment.created_at)
        ));
        let comment_text = comment.text.trim();
        if comment_text.is_empty() {
            text.push_str("(пусто)\n");
        } else {
            text.push_str(&clip_block(comment_text, MAX_COMMENT));
            text.push('\n');
        }
    }
    if !view.comments.is_empty() {
        text.push_str(
            "\nПодсказка: файлы к существующему комментарию добавляет attach \
             (comment_id — число после «id» в заголовке).\n",
        );
    }

    // API отдаёт в общем списке и файлы комментариев. В карточке задачи
    // показываем только её собственные вложения: остальные уже видны в
    // тексте своих комментариев.
    let attachments: Vec<&Attachment> = view
        .attachments
        .iter()
        .filter(|attachment| attachment.is_task_level())
        .collect();
    text.push_str(&format!("\n## Вложения ({})\n", attachments.len()));
    if attachments.is_empty() {
        text.push_str("Вложений нет.\n");
    }
    for attachment in attachments {
        text.push_str(&format!(
            "att-{}  {}  {}  {}{}{}\n",
            attachment.id,
            attachment.name,
            attachment.mime_type,
            human_size(attachment.size),
            dimensions(attachment),
            if attachment.is_image() {
                "  (картинка)"
            } else {
                ""
            }
        ));
    }

    if !view.links.is_empty() {
        text.push_str(&format!("\n## Связи ({})\n", view.links.len()));
        for link in view.links {
            text.push_str(&format!(
                "{}: {} «{}»\n",
                link.label, link.target_key, link.target_summary
            ));
        }
    }

    if !view.images.is_empty() {
        text.push_str(&format!("\n## Картинки в тексте ({})\n", view.images.len()));
        for image in view.images {
            let alt = if image.alt.trim().is_empty() {
                String::new()
            } else {
                format!(", «{}»", image.alt)
            };
            text.push_str(&format!(
                "inline-{} — {}{alt}\n",
                image.index, image.context
            ));
        }
    }

    if !view.files.is_empty() {
        text.push_str(&format!("\n## Файлы в тексте ({})\n", view.files.len()));
        for file in view.files {
            text.push_str(&format!(
                "file-{} — {}, «{}»\n",
                file.index, file.context, file.name
            ));
        }
    }

    if !view.images.is_empty() || !view.files.is_empty() {
        text.push_str(&format!(
            "\nПодсказка: картинку отдаёт image (reference=\"{key}/inline-1\"), \
             файл — file (reference=\"{key}/file-1\") или file (reference=\"{key}/att-<id>\").\n",
            key = issue.key
        ));
    }

    text
}
