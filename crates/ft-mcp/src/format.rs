//! Текст ответов для агента.
//!
//! Модель читает не JSON, а компактный текст: так в контекст попадает больше
//! полезного и меньше служебных скобок. Формат стабилен — на него опираются
//! описания инструментов.

use chrono::{DateTime, FixedOffset};
use ft_core::{Attachment, Board, Comment, Issue, Link, Transition};

use crate::link::BoardView;
use crate::scan::{InlineFile, InlineImage};

/// Сколько символов описания отдаём целиком.
const MAX_DESCRIPTION: usize = 20_000;
/// Сколько символов одного комментария отдаём.
const MAX_COMMENT: usize = 8_000;
/// Длина заголовка в списке задач.
const MAX_SUMMARY: usize = 120;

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

/// Описание доски: колонки и их статусы — по ним выбирают цель для `move`.
pub fn board(view: &BoardView, read_only: bool) -> String {
    let board = &view.board;
    let mut text = format!("Доска «{}» (id {})\n", board.name, board.id);

    if view.loaded == 0 && !view.has_more {
        text.push_str("Задачи ещё не загружены в интерфейсе.\n");
    } else if view.has_more {
        text.push_str(&format!(
            "В интерфейсе загружено {} задач, в Трекере есть ещё.\n",
            view.loaded
        ));
    } else {
        text.push_str(&format!("В интерфейсе загружено {} задач.\n", view.loaded));
    }

    if board.columns.is_empty() {
        text.push_str("\nУ доски нет колонок.\n");
    } else {
        text.push_str("\nКолонки (move принимает имя или id):\n");
        for (position, column) in board.columns.iter().enumerate() {
            let statuses = column
                .statuses
                .iter()
                .map(|status| format!("{} ({})", status.display, status.key))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!(
                "{}. {} [id {}] — {statuses}\n",
                position + 1,
                column.name,
                column.id
            ));
        }
    }

    if read_only {
        text.push_str(
            "\nMCP работает только на чтение: правка задач выключена в настройках FastTracker.\n",
        );
    }
    text
}

/// Список задач доски.
pub fn tasks(
    view: &BoardView,
    issues: &[Issue],
    page: u32,
    limit: u32,
    column: Option<&str>,
) -> String {
    let filter = column
        .map(|column| format!(", колонка «{column}»"))
        .unwrap_or_default();
    let mut text = format!(
        "Доска «{}»{filter}: страница {page}, показано {}\n",
        view.board.name,
        issues.len()
    );

    if issues.is_empty() {
        text.push_str(
            "\nНичего не найдено. Если фильтр по колонке задан, попробуйте другую страницу \
             или уберите фильтр.\n",
        );
        return text;
    }

    for issue in issues {
        text.push_str(&format!(
            "{}  [{}]  {}{}{}\n",
            issue.key,
            issue.status.display,
            clip_plain(&issue.summary, MAX_SUMMARY),
            assignee_suffix(issue),
            updated_suffix(issue)
        ));
    }

    if issues.len() as u32 >= limit {
        text.push_str(&format!("\nДальше: page={}\n", page + 1));
    }
    text
}

/// Карточка задачи целиком.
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
        text.push_str(&format!(
            "\n### [{}] {author} · {}\n",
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

    text.push_str(&format!("\n## Вложения ({})\n", view.attachments.len()));
    if view.attachments.is_empty() {
        text.push_str("Вложений нет.\n");
    }
    for attachment in view.attachments {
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

fn assignee_suffix(issue: &Issue) -> String {
    issue
        .assignee
        .as_ref()
        .map(|user| format!("  · {}", user.display))
        .unwrap_or_default()
}

fn updated_suffix(issue: &Issue) -> String {
    issue
        .updated_at
        .map(|updated| format!("  · изм. {}", date(Some(updated))))
        .unwrap_or_default()
}

fn date(value: Option<DateTime<FixedOffset>>) -> String {
    value
        .map(|value| value.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_else(|| "—".to_owned())
}

fn dimensions(attachment: &Attachment) -> String {
    attachment
        .dimensions()
        .map(|(width, height)| format!("  {width}×{height}"))
        .unwrap_or_default()
}

/// Размер файла так, как его читает человек: «509 КБ», «1.2 МБ».
pub fn human_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;

    if bytes < KB {
        format!("{bytes} Б")
    } else if bytes < MB {
        format!("{} КБ", bytes / KB)
    } else {
        format!("{:.1} МБ", bytes as f64 / MB as f64)
    }
}

/// Обрезает строку по границе символа, сохраняя пометку об обрезке.
fn clip_block(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_owned();
    }

    let mut clipped: String = text.chars().take(limit).collect();
    clipped.push_str(&format!(
        "\n… (обрезано: показано {limit} из {total} символов)"
    ));
    clipped
}

/// Короткая строка без перевода строк: для списков.
fn clip_plain(text: &str, limit: usize) -> String {
    let text = text.replace(['\n', '\r'], " ");
    let total = text.chars().count();
    if total <= limit {
        return text;
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan;
    use chrono::TimeZone;
    use ft_core::{BoardColumn, EntityRef, IssueKey, User};

    fn sample_board() -> Board {
        Board {
            id: 42,
            name: "Разработка".into(),
            columns: vec![
                BoardColumn {
                    id: "1".into(),
                    name: "Открыт".into(),
                    statuses: vec![EntityRef::new("1", "open", "Открыт")],
                },
                BoardColumn {
                    id: "2".into(),
                    name: "В работе".into(),
                    statuses: vec![
                        EntityRef::new("2", "inProgress", "В работе"),
                        EntityRef::new("3", "blocked", "Заблокирован"),
                    ],
                },
            ],
            use_ranking: false,
        }
    }

    fn view() -> BoardView {
        BoardView {
            board: sample_board(),
            loaded: 12,
            has_more: true,
        }
    }

    fn issue() -> Issue {
        let mut issue = Issue {
            key: IssueKey::parse("ARCHGAN-142").expect("ключ корректен"),
            summary: "Падает экспорт отчёта в XLSX".into(),
            description: "Шаги воспроизведения".into(),
            status: EntityRef::new("2", "inProgress", "В работе"),
            priority: Some(EntityRef::new("3", "critical", "Критичный")),
            issue_type: Some(EntityRef::new("1", "bug", "Ошибка")),
            queue: Some(EntityRef::new("10", "ARCHGAN", "ARCHGAN")),
            assignee: Some(User {
                id: "1".into(),
                login: None,
                display: "Егор Смирнов".into(),
                email: None,
                avatar_url: None,
            }),
            created_at: Some(
                chrono::FixedOffset::east_opt(3 * 3600)
                    .expect("пояс")
                    .with_ymd_and_hms(2026, 12, 8, 12, 0, 0)
                    .single()
                    .expect("дата"),
            ),
            updated_at: Some(
                chrono::FixedOffset::east_opt(3 * 3600)
                    .expect("пояс")
                    .with_ymd_and_hms(2026, 12, 9, 14, 2, 5)
                    .single()
                    .expect("дата"),
            ),
            board_ids: vec![42],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: Some("inProgress".into()),
            status_start: None,
            parent: None,
            cover: None,
        };
        issue.comments_count = 0;
        issue
    }

    fn attachment() -> Attachment {
        Attachment {
            id: "1638".into(),
            name: "image.png".into(),
            mime_type: "image/png".into(),
            size: 509_423,
            content_url:
                "https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1638/image.png"
                    .into(),
            thumbnail_url: None,
            width: Some(747),
            height: Some(492),
        }
    }

    #[test]
    fn board_lists_columns_and_statuses() {
        let text = board(&view(), false);
        assert!(text.contains("Доска «Разработка» (id 42)"));
        assert!(text.contains("2. В работе [id 2] — В работе (inProgress), Заблокирован (blocked)"));
        assert!(text.contains("загружено 12 задач"));
    }

    #[test]
    fn board_says_when_read_only() {
        assert!(board(&view(), true).contains("только на чтение"));
        assert!(!board(&view(), false).contains("только на чтение"));
    }

    #[test]
    fn tasks_map_status_to_column() {
        let text = tasks(&view(), &[issue()], 1, 50, None);
        assert!(text.contains("ARCHGAN-142  [В работе]  Падает экспорт"));
        assert!(text.contains("Егор Смирнов"));
    }

    #[test]
    fn tasks_offer_next_page_only_when_full() {
        let full = vec![issue(); 2];
        assert!(tasks(&view(), &full, 1, 2, None).contains("page=2"));
        assert!(!tasks(&view(), &full, 1, 50, None).contains("page=2"));
    }

    #[test]
    fn empty_list_explains_why() {
        let text = tasks(&view(), &[], 1, 50, Some("Готово"));
        assert!(text.contains("колонка «Готово»"));
        assert!(text.contains("Ничего не найдено"));
    }

    #[test]
    fn task_shows_fields_transitions_and_attachments() {
        let issue = issue();
        let comments = vec![Comment {
            id: "1".into(),
            text: "Приложила скриншот".into(),
            author: None,
            created_at: None,
        }];
        let attachments = vec![attachment()];
        let transitions = vec![Transition {
            id: "review".into(),
            display: "На проверку".into(),
            to_status_key: "review".into(),
            to_status_display: "На проверке".into(),
        }];
        let links = vec![Link {
            id: "5".into(),
            direction: ft_core::LinkDirection::Outward,
            link_type: "subtask".into(),
            label: "Подзадача".into(),
            target_key: IssueKey::parse("ARCHGAN-150").expect("ключ корректен"),
            target_summary: "Добавить колонку".into(),
        }];
        let images = scan::images(
            "![скрин](https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1638/image.png)",
            &comments,
        );

        let text = task(&TaskView {
            issue: &issue,
            board: Some(&sample_board()),
            comments: &comments,
            attachments: &attachments,
            transitions: &transitions,
            links: &links,
            images: &images,
            files: &[],
        });

        assert!(text.contains("Статус: В работе (inProgress) · Колонка: В работе"));
        assert!(text.contains("Переходы: На проверке (review)"));
        assert!(text.contains("Версия: 2026-12-09T14:02:05+03:00"));
        assert!(text.contains("att-1638  image.png  image/png  497 КБ  747×492  (картинка)"));
        assert!(text.contains("Подзадача: ARCHGAN-150 «Добавить колонку»"));
        assert!(text.contains("inline-1 — описание, «скрин»"));
        assert!(text.contains("image (reference=\"ARCHGAN-142/inline-1\")"));
    }

    #[test]
    fn version_is_printed_for_optimistic_check() {
        // По этой строке update_text проверяет, что задачу не правили.
        let issue = issue();
        let text = task(&TaskView {
            issue: &issue,
            board: None,
            comments: &[],
            attachments: &[],
            transitions: &[],
            links: &[],
            images: &[],
            files: &[],
        });
        assert!(text.contains("Версия: 2026-12-09T14:02:05+03:00"));
    }

    #[test]
    fn duplicate_transition_targets_are_printed_once() {
        // Трекер возвращает два перехода в один статус — агенту это одно и то же.
        let issue = issue();
        let transitions = vec![
            Transition {
                id: "closedMeta".into(),
                display: "Закрыть".into(),
                to_status_key: "closed".into(),
                to_status_display: "Закрыт".into(),
            },
            Transition {
                id: "closed".into(),
                display: "Закрыть".into(),
                to_status_key: "closed".into(),
                to_status_display: "Закрыт".into(),
            },
        ];
        let text = task(&TaskView {
            issue: &issue,
            board: None,
            comments: &[],
            attachments: &[],
            transitions: &transitions,
            links: &[],
            images: &[],
            files: &[],
        });
        assert_eq!(text.matches("Закрыт (closed)").count(), 1);
    }

    #[test]
    fn deadline_is_visible_in_the_card() {
        // Срок меняется через update_task — его нужно видеть и при чтении.
        let mut issue = issue();
        issue.deadline = chrono::NaiveDate::from_ymd_opt(2026, 12, 31);
        let text = task(&TaskView {
            issue: &issue,
            board: None,
            comments: &[],
            attachments: &[],
            transitions: &[],
            links: &[],
            images: &[],
            files: &[],
        });
        assert!(text.contains("Срок: 31.12.2026"));
    }

    #[test]
    fn long_text_is_clipped_with_a_note() {
        let text = clip_block(&"я".repeat(10), 4);
        assert!(text.contains("обрезано"));
        assert!(text.starts_with("яяяя"));
    }

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(509_423), "497 КБ");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 МБ");
    }
}
