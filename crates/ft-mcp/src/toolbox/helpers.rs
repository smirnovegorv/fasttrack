//! Разбор ссылок, файлов и мелкие правила инструментов.

use ft_core::{Attachment, Board, Comment, EntityRef, IssueKey, Transition, User};

use super::*;
use crate::format;

/// Ссылка на вложение внутри задачи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reference {
    pub(crate) key: IssueKey,
    pub(crate) kind: RefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RefKind {
    /// `att-1638` — вложение из списка задачи.
    Attachment(String),
    /// `inline-2` — картинка из текста.
    Inline(usize),
    /// `file-1` — файл из текста.
    File(usize),
}

impl Reference {
    pub(crate) fn parse(text: &str) -> Result<Self, ToolError> {
        let text = text.trim();
        let (key, rest) = text.split_once('/').ok_or_else(|| {
            ToolError::new(
                "ссылка должна быть вида ARCHGAN-142/att-1638, ARCHGAN-142/inline-1 \
                 или ARCHGAN-142/file-1",
            )
        })?;
        let key = parse_key(key)?;
        let rest = rest.trim();

        if let Some(id) = rest.strip_prefix("att-") {
            if id.is_empty() {
                return Err(ToolError::new("в ссылке не указан номер вложения"));
            }
            return Ok(Self {
                key,
                kind: RefKind::Attachment(id.to_owned()),
            });
        }
        for (prefix, file) in [("inline-", false), ("file-", true)] {
            if let Some(number) = rest.strip_prefix(prefix) {
                let number: usize = number.parse().map_err(|_| {
                    ToolError::new(format!("после {prefix} должен быть номер, а не «{number}»"))
                })?;
                if number == 0 {
                    return Err(ToolError::new("нумерация ссылок начинается с 1"));
                }
                return Ok(Self {
                    key,
                    kind: if file {
                        RefKind::File(number)
                    } else {
                        RefKind::Inline(number)
                    },
                });
            }
        }

        Err(ToolError::new(format!(
            "не понимаю ссылку «{rest}»: нужен att-<id>, inline-<номер> или file-<номер>"
        )))
    }
}

pub(crate) fn parse_key(text: &str) -> Result<IssueKey, ToolError> {
    IssueKey::parse(text).map_err(|_| {
        ToolError::new(format!(
            "некорректный ключ задачи «{text}»: нужен вид ARCHGAN-142"
        ))
    })
}

/// Родительская задача: в отличие от key, номер без очереди не принимается.
pub(crate) fn parse_parent_key(text: &str) -> Result<IssueKey, ToolError> {
    IssueKey::parse(text).map_err(|_| {
        ToolError::new(format!(
            "родитель «{text}» — не ключ задачи: нужен полный ключ, например ARCHGAN-5"
        ))
    })
}

pub(crate) fn parse_parent(child: &IssueKey, text: &str) -> Result<IssueKey, ToolError> {
    let parent = parse_parent_key(text)?;
    if *child == parent {
        return Err(ToolError::new("задача не может быть родителем самой себе"));
    }
    Ok(parent)
}

/// Что понимать под `@me` и «я» в поле исполнителя.
pub(crate) fn is_me(value: &str) -> bool {
    let value = value.trim().to_lowercase();
    value == "@me" || value == "я"
}

/// Какие справочники запросил инструмент.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DictionaryKind {
    pub(crate) users: bool,
    pub(crate) priorities: bool,
    pub(crate) issue_types: bool,
    pub(crate) queues: bool,
    pub(crate) link_types: bool,
}

impl DictionaryKind {
    fn all() -> Self {
        Self {
            users: true,
            priorities: true,
            issue_types: true,
            queues: true,
            link_types: true,
        }
    }

    pub(crate) fn parse(value: Option<&str>) -> Result<Self, ToolError> {
        let Some(value) = non_empty(value) else {
            return Ok(Self::all());
        };
        let kind = match value.to_lowercase().as_str() {
            "all" | "все" | "всё" | "справочники" => Self::all(),
            "users" | "user" | "сотрудники" | "пользователи" | "люди" => {
                Self {
                    users: true,
                    ..Self::default()
                }
            }
            "priorities" | "priority" | "приоритеты" => Self {
                priorities: true,
                ..Self::default()
            },
            "issue_types" | "types" | "типы" | "типы задач" => Self {
                issue_types: true,
                ..Self::default()
            },
            "queues" | "queue" | "очереди" | "очередь" => Self {
                queues: true,
                ..Self::default()
            },
            "link_types" | "links" | "связи" | "типы связей" => Self {
                link_types: true,
                ..Self::default()
            },
            _ => {
                return Err(ToolError::new(format!(
                    "не понимаю kind «{value}»: нужен users, priorities, issue_types, \
                     queues, link_types или all"
                )));
            }
        };
        Ok(kind)
    }
}

pub(crate) fn link_id(input: &str) -> String {
    let text = input.trim();
    let text = text.strip_prefix("link-").unwrap_or(text);
    text.strip_prefix('#').unwrap_or(text).to_owned()
}

pub(crate) fn link_options(links: &[ft_core::Link]) -> String {
    if links.is_empty() {
        return "связей нет".to_owned();
    }
    links
        .iter()
        .map(|link| format!("{}: {} «{}»", link.id, link.label, link.target_key))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn normalize_comment_id(value: &str) -> Result<String, ToolError> {
    let text = value.trim();
    let text = text
        .strip_prefix('[')
        .and_then(|text| text.strip_suffix(']'))
        .unwrap_or(text);
    let text = text.strip_prefix("comment-").unwrap_or(text);
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.is_empty() || !text.chars().all(|character| character.is_ascii_digit()) {
        return Err(ToolError::new(format!(
            "comment_id «{value}» — не номер: нужен id из task, например 1791"
        )));
    }
    Ok(text.to_owned())
}

pub(crate) fn comment_options(comments: &[Comment]) -> String {
    if comments.is_empty() {
        return "комментариев нет".to_owned();
    }
    comments
        .iter()
        .take(10)
        .map(|comment| {
            format!(
                "{} («{}»)",
                comment.id,
                first_line(&comment.text)
                    .chars()
                    .take(40)
                    .collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ищет вложение по `att-1638` или `1638`.
pub(crate) fn find_attachment<'a>(
    key: &IssueKey,
    attachments: &'a [Attachment],
    input: &str,
) -> Result<&'a Attachment, ToolError> {
    let text = input.trim();
    let id = text.strip_prefix("att-").unwrap_or(text);
    attachments
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| {
            let known = if attachments.is_empty() {
                "вложений нет".to_owned()
            } else {
                attachments
                    .iter()
                    .take(10)
                    .map(|item| format!("att-{} «{}»", item.id, item.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            ToolError::new(format!(
                "у задачи {key} нет вложения «{input}». Есть: {known}"
            ))
        })
}

pub(crate) fn attachment_references(items: &[Attachment]) -> String {
    items
        .iter()
        .map(attachment_reference)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn append_references(text: &str, references: &str) -> String {
    let text = text.trim_end();
    if text.trim().is_empty() {
        references.to_owned()
    } else {
        format!("{text}\n\n{references}")
    }
}

pub(crate) fn uploaded_lines(items: &[Attachment]) -> String {
    items
        .iter()
        .map(|item| format!("- {} (att-{})", item.name, item.id))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn rollback_note(problems: &[String]) -> String {
    if problems.is_empty() {
        ". Уже загруженные файлы удалены".to_owned()
    } else {
        format!(
            ". Уже загруженные файлы удалить не удалось: {} — они остались во \
             вложениях задачи",
            problems.join("; ")
        )
    }
}

/// Ищет значение справочника по ключу, названию или его части.
pub(crate) fn resolve_entity(
    kind: &str,
    items: &[EntityRef],
    input: &str,
) -> Result<EntityRef, ToolError> {
    let needle = input.trim().to_lowercase();
    if let Some(found) = items
        .iter()
        .find(|item| item.key.to_lowercase() == needle || item.display.to_lowercase() == needle)
    {
        return Ok(found.clone());
    }

    let partial: Vec<EntityRef> = items
        .iter()
        .filter(|item| item.display.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    match partial.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(ToolError::new(format!(
            "{kind} «{input}» не найден. Есть: {}",
            entity_options(items)
        ))),
        _ => Err(ToolError::new(format!(
            "{kind} «{input}» подходит к нескольким: {}. Уточните название",
            entity_options(&partial)
        ))),
    }
}

/// Ищет сотрудника по логину, имени, почте или части имени.
///
/// Возвращает логин для API и отображаемое имя для ответа.
pub(crate) fn resolve_user(items: &[User], input: &str) -> Result<(String, String), ToolError> {
    let needle = input.trim().to_lowercase();

    let exact: Vec<&User> = items
        .iter()
        .filter(|user| {
            user.login
                .as_deref()
                .is_some_and(|login| login.to_lowercase() == needle)
                || user.display.to_lowercase() == needle
                || user
                    .email
                    .as_deref()
                    .is_some_and(|email| email.to_lowercase() == needle)
        })
        .collect();
    match exact.as_slice() {
        [one] => return login_of(one),
        [] => {}
        _ => {
            return Err(ToolError::new(format!(
                "сотрудник «{input}» подходит к нескольким: {}. Уточните имя или логин",
                user_options_refs(&exact)
            )));
        }
    }

    let partial: Vec<&User> = items
        .iter()
        .filter(|user| {
            user.display.to_lowercase().contains(&needle)
                || user
                    .login
                    .as_deref()
                    .is_some_and(|login| login.to_lowercase().contains(&needle))
        })
        .collect();
    match partial.as_slice() {
        [one] => login_of(one),
        [] => Err(ToolError::new(format!(
            "сотрудник «{input}» не найден. Есть: {}",
            user_options(items)
        ))),
        _ => Err(ToolError::new(format!(
            "сотрудник «{input}» подходит к нескольким: {}. Уточните имя или логин",
            user_options_refs(&partial)
        ))),
    }
}

pub(crate) fn login_of(user: &User) -> Result<(String, String), ToolError> {
    let login = user.login.clone().ok_or_else(|| {
        ToolError::new(format!(
            "у сотрудника «{}» нет логина: назначить его нельзя",
            user.display
        ))
    })?;
    Ok((login, user.display.clone()))
}

pub(crate) fn entity_options(items: &[EntityRef]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(10)
        .map(|item| format!("{} ({})", item.display, item.key))
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}

pub(crate) fn user_options(items: &[User]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(10)
        .map(|user| match user.login.as_deref() {
            Some(login) => format!("{} ({login})", user.display),
            None => user.display.clone(),
        })
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}

pub(crate) fn user_options_refs(users: &[&User]) -> String {
    let mut names: Vec<String> = users
        .iter()
        .map(|user| match user.login.as_deref() {
            Some(login) => format!("{} ({login})", user.display),
            None => user.display.clone(),
        })
        .collect();
    if names.len() > 10 {
        names.truncate(10);
        names.push("…".to_owned());
    }
    names.join(", ")
}

pub(crate) fn parse_deadline(value: &str) -> Result<String, ToolError> {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| ToolError::new(format!("срок «{value}» не дата: нужен вид 2026-12-31")))
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Файл, прочитанный с диска и готовый к загрузке.
pub(crate) struct PreparedFile {
    pub(crate) name: String,
    pub(crate) mime: String,
    pub(crate) bytes: Vec<u8>,
}

/// Результат загрузки нескольких файлов.
///
/// Один неудачный файл не отменяет остальные: успешные получают ссылки,
/// а неудачные перечисляются в ответе — иначе загруженные вложения остались
/// бы без пояснения, кому они нужны.
#[derive(Default)]
pub(crate) struct UploadBatch {
    pub(crate) uploaded: Vec<Attachment>,
    pub(crate) failed: Vec<UploadFailure>,
}

pub(crate) struct UploadFailure {
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) error: String,
}

impl UploadBatch {
    pub(crate) fn failure_note(&self) -> String {
        if self.failed.is_empty() {
            return String::new();
        }
        let lines = self
            .failed
            .iter()
            .map(|failure| {
                format!(
                    "- «{}» — {}: {}",
                    failure.name,
                    size_and_bytes(failure.size),
                    failure.error
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("\nНе загрузились ({}):\n{lines}", self.failed.len())
    }
}

pub(crate) fn size_and_bytes(bytes: u64) -> String {
    format!("{} ({} Б)", format::human_size(bytes), bytes)
}

/// Читает файлы и проверяет ограничения до обращения к Трекеру.
pub(crate) fn read_files(paths: &[String]) -> Result<Vec<PreparedFile>, ToolError> {
    if paths.len() > MAX_FILES {
        return Err(ToolError::new(format!(
            "слишком много файлов: {} (не больше {MAX_FILES} за вызов)",
            paths.len()
        )));
    }

    let mut total = 0u64;
    let mut files = Vec::with_capacity(paths.len());

    for path in paths {
        let path = std::path::Path::new(path);
        if !path.is_absolute() {
            return Err(ToolError::new(format!(
                "нужен абсолютный путь к файлу: {}",
                path.display()
            )));
        }

        let metadata = std::fs::metadata(path).map_err(|error| {
            ToolError::new(format!("файл {} не читается: {error}", path.display()))
        })?;
        if !metadata.is_file() {
            return Err(ToolError::new(format!("{} — это не файл", path.display())));
        }
        if metadata.len() > MAX_FILE_BYTES {
            return Err(ToolError::new(format!(
                "файл «{}» — {}, а предел — {} на файл. Разбейте его или загрузите \
                 по частям",
                path.display(),
                size_and_bytes(metadata.len()),
                format::human_size(MAX_FILE_BYTES)
            )));
        }
        total += metadata.len();
        if total > MAX_TOTAL_BYTES {
            return Err(ToolError::new(format!(
                "файлы вместе — {}, а предел — {} за вызов. Загрузите их по частям",
                size_and_bytes(total),
                format::human_size(MAX_TOTAL_BYTES)
            )));
        }

        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| ToolError::new(format!("у файла {} нет имени", path.display())))?
            .to_owned();
        let bytes = std::fs::read(path).map_err(|error| {
            ToolError::new(format!("файл {} не читается: {error}", path.display()))
        })?;

        files.push(PreparedFile {
            mime: mime_for(&name).to_owned(),
            name,
            bytes,
        });
    }

    Ok(files)
}

/// Тип файла по расширению: Трекер показывает его в списке вложений.
pub(crate) fn mime_for(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

/// Ссылка на вложение в разметке, которую понимает Трекер и сам клиент.
///
/// Адрес относительный (`/ajax/v2/attachments/…`), как его пишет веб-клиент;
/// абсолютный адрес API в браузере без токена не откроется.
pub(crate) fn attachment_reference(attachment: &Attachment) -> String {
    let label = yfm_label(&attachment.name);
    if attachment.is_image() {
        format!(
            "![{label}](/ajax/v2/attachments/{}?inline=true)",
            attachment.id
        )
    } else {
        format!(
            ":file[{label}](/ajax/v2/attachments/{}?inline=true){{type=\"{}\"}}",
            attachment.id, attachment.mime_type
        )
    }
}

pub(crate) fn yfm_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|character| match character {
            '[' | ']' | '\r' | '\n' => '_',
            other => other,
        })
        .collect();
    if label.trim().is_empty() {
        "файл".to_owned()
    } else {
        label
    }
}

pub(crate) fn find_column<'a>(board: &'a Board, name: &str) -> Option<&'a ft_core::BoardColumn> {
    let name = name.trim();
    let lowered = name.to_lowercase();
    board.columns.iter().find(|column| {
        column.id == name || column.name.to_lowercase() == lowered || column.name == name
    })
}

pub(crate) fn unknown_column(board: &Board, name: &str) -> String {
    let known = board
        .columns
        .iter()
        .map(|column| format!("{} (id {})", column.name, column.id))
        .collect::<Vec<_>>()
        .join(", ");
    if known.is_empty() {
        format!("у доски нет колонок, перевести в «{name}» нельзя")
    } else {
        format!("колонка «{name}» не найдена. Есть: {known}")
    }
}

pub(crate) fn available(transitions: &[Transition]) -> String {
    if transitions.is_empty() {
        return "нет доступных переходов".to_owned();
    }
    transitions
        .iter()
        .map(|transition| {
            format!(
                "{} ({})",
                transition.to_status_display, transition.to_status_key
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn dimensions(attachment: &Attachment) -> String {
    attachment
        .dimensions()
        .map(|(width, height)| format!("{width}×{height}"))
        .unwrap_or_else(|| "размер неизвестен".to_owned())
}

pub(crate) fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let total = line.chars().count();
    if total <= 100 {
        return line.to_owned();
    }
    let clipped: String = line.chars().take(100).collect();
    format!("{clipped}…")
}

pub(crate) fn clip_file(text: &str) -> String {
    let total = text.chars().count();
    if total <= MAX_FILE_CHARS {
        return text.to_owned();
    }
    let clipped: String = text.chars().take(MAX_FILE_CHARS).collect();
    format!("{clipped}\n… (обрезано: показано {MAX_FILE_CHARS} из {total} символов)")
}

pub(crate) fn is_text(name: &str) -> bool {
    const EXTENSIONS: [&str; 22] = [
        "txt", "log", "md", "json", "csv", "yml", "yaml", "xml", "ini", "toml", "rs", "js", "ts",
        "tsx", "jsx", "py", "java", "kt", "sql", "html", "css", "sh",
    ];
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();
    EXTENSIONS.contains(&extension.as_str())
}

pub(crate) fn mime_hint(url: &str) -> Option<&str> {
    let name = url.rsplit('/').next().unwrap_or_default().to_lowercase();
    if name.ends_with(".png") {
        Some("image/png")
    } else if name.ends_with(".jpg") || name.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if name.ends_with(".webp") {
        Some("image/webp")
    } else if name.ends_with(".gif") {
        Some("image/gif")
    } else {
        None
    }
}

pub(crate) struct PreparedImage {
    pub(crate) image: ToolImage,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

/// Готовит картинку к отправке: поддерживаемые форматы отдаём как есть,
/// крупные — уменьшаем и пережимаем в PNG.
pub(crate) fn prepare_image(bytes: &[u8], mime: Option<&str>) -> Result<PreparedImage, ToolError> {
    const SUPPORTED: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

    let decoded = image::load_from_memory(bytes).map_err(|error| {
        ToolError::new(format!(
            "не удалось разобрать картинку: {error}. Возможно, это не изображение"
        ))
    })?;
    let (width, height) = (decoded.width(), decoded.height());
    let long_side = width.max(height);

    if long_side <= MAX_IMAGE_SIDE
        && bytes.len() <= MAX_IMAGE_BYTES
        && mime.is_some_and(|mime| SUPPORTED.contains(&mime))
    {
        return Ok(PreparedImage {
            image: ToolImage {
                data: bytes.to_vec(),
                mime: mime.unwrap_or("image/png").to_owned(),
            },
            width,
            height,
        });
    }

    let resized = if long_side > MAX_IMAGE_SIDE {
        decoded.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let (width, height) = (resized.width(), resized.height());

    let mut png = Vec::new();
    resized
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| ToolError::new(format!("не удалось пережать картинку: {error}")))?;

    Ok(PreparedImage {
        image: ToolImage {
            data: png,
            mime: "image/png".to_owned(),
        },
        width,
        height,
    })
}

pub(crate) fn safe_name(name: &str) -> String {
    let name = name.trim();
    let mut safe = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_alphanumeric() || matches!(character, '.' | '-' | '_' | '(' | ')') {
            safe.push(character);
        } else {
            safe.push('_');
        }
    }
    if safe.is_empty() {
        "file".to_owned()
    } else {
        safe
    }
}
