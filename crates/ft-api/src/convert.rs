//! Перевод ответов API в доменные типы.
//!
//! Держим перевод отдельно от [`crate::dto`]: DTO повторяют JSON, домен —
//! то, с чем работает интерфейс. Если Трекер переименует поле, правится
//! только этот модуль.

use ft_core::{
    Attachment, Board, BoardColumn, Comment, Cover, EntityRef, HistoryChange, HistoryEntry,
    HistoryKind, Issue, IssueKey, Link, LinkDirection, LinkType, Queue, Transition,
    TransitionField, TransitionFieldKind, User,
};
use serde_json::Value;

use crate::dto::{
    self, AttachmentDto, BoardColumnDto, BoardDto, ChangelogEntryDto, CommentDto, DecorationDto,
    EntityDto, FieldDto, HistoryFieldDto, HistoryItemDto, HistoryLinkDto, IssueDto, LinkDto,
    LinkTypeDto, QueueDto, TransitionDto, UserDto,
};
use crate::error::ApiError;

/// Статус-заглушка для задачи, в ответе которой статуса не было.
fn unknown_status() -> EntityRef {
    EntityRef::new("", "", "Без статуса")
}

pub fn entity(dto: &EntityDto) -> EntityRef {
    EntityRef::new(
        dto.id
            .as_ref()
            .map(|id| id.clone().into_string())
            .unwrap_or_default(),
        dto.key_or_id(),
        dto.display_name(),
    )
}

/// Очередь с допустимыми в ней типами задач.
pub fn queue(dto: &QueueDto) -> Queue {
    Queue::new(
        dto.id
            .as_ref()
            .map(|id| id.clone().into_string())
            .unwrap_or_default(),
        dto.key_or_id(),
        dto.display_name(),
        dto.issue_types.iter().map(entity).collect(),
    )
}

pub fn user(dto: &UserDto) -> User {
    User {
        id: dto.user_id(),
        login: dto.login.clone(),
        display: dto.display.clone().unwrap_or_default(),
        email: dto.email.clone(),
        avatar_url: dto.avatar_url.clone(),
    }
}

pub fn issue(dto: IssueDto) -> Result<Issue, ApiError> {
    let key = IssueKey::parse(&dto.key)?;

    // Сначала считаем всё, что требует заимствования, и только потом
    // переносим строки из DTO в домен.
    let status = dto
        .status
        .as_ref()
        .map(entity)
        .unwrap_or_else(unknown_status);
    let priority = dto.priority.as_ref().map(entity);
    let issue_type = dto.issue_type.as_ref().map(entity);
    let queue = dto.queue.as_ref().map(entity);
    let assignee = dto.assignee.as_ref().map(user);
    let parent = dto.parent.as_ref().map(entity);
    let created_at = dto.created_at.as_deref().and_then(dto::parse_datetime);
    let updated_at = dto.updated_at.as_deref().and_then(dto::parse_datetime);
    let board_ids = dto.boards.iter().map(|board| board.id).collect();
    let comments_count = dto.comments_count();
    let cover = cover(dto.sf_decoration.as_ref());

    Ok(Issue {
        key,
        summary: dto.summary,
        description: dto.description.unwrap_or_default(),
        status,
        priority,
        issue_type,
        queue,
        assignee,
        parent,
        created_at,
        updated_at,
        board_ids,
        comments_count,
        favorite: dto.favorite,
        deadline: dto.deadline.as_deref().and_then(parse_date),
        status_category: dto
            .status_type
            .as_ref()
            .map(|status_type| status_type.key_or_id()),
        status_start: dto
            .status_start_time
            .as_deref()
            .and_then(dto::parse_datetime),
        cover,
    })
}

/// Разбирает дату срока: Трекер отдаёт её как `ГГГГ-ММ-ДД`.
fn parse_date(text: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

pub fn board(dto: BoardDto) -> Board {
    Board {
        id: dto.id,
        name: dto.name,
        // Колонки приходят отдельным запросом: в списке досок их состав неполный.
        columns: Vec::new(),
        use_ranking: dto.use_ranking,
    }
}

pub fn board_column(dto: BoardColumnDto) -> BoardColumn {
    BoardColumn {
        id: dto.id.into_string(),
        name: dto.name,
        statuses: dto.statuses.iter().map(entity).collect(),
    }
}

pub fn comment(dto: CommentDto) -> Comment {
    Comment {
        id: dto.id.into_string(),
        long_id: dto.long_id,
        text: dto.text,
        author: dto.created_by.as_ref().map(user),
        created_at: dto.created_at.as_deref().and_then(dto::parse_datetime),
    }
}

pub fn transition(dto: TransitionDto) -> Transition {
    let to = dto.to.as_ref();
    Transition {
        id: dto.id,
        display: dto.display,
        to_status_key: to.map(EntityDto::key_or_id).unwrap_or_default(),
        to_status_display: to.map(EntityDto::display_name).unwrap_or_default(),
        screen_id: dto
            .screen
            .as_ref()
            .and_then(|screen| screen.id.as_ref())
            .map(|id| id.clone().into_string())
            .filter(|id| !id.trim().is_empty()),
    }
}

/// Обязательное поле перехода: ключ и название берём с экрана, а вид
/// значения — из описания поля задачи.
pub fn transition_field(key: &str, label: &str, dto: &FieldDto) -> TransitionField {
    let label = if label.trim().is_empty() {
        dto.name.clone()
    } else {
        label.to_owned()
    };
    TransitionField {
        key: key.to_owned(),
        label,
        kind: transition_field_kind(dto),
    }
}

/// Что за значение ждёт поле и какой виджет показывать.
fn transition_field_kind(dto: &FieldDto) -> TransitionFieldKind {
    let schema = dto.schema.as_ref();
    let kind = schema
        .map(|schema| schema.kind.as_str())
        .unwrap_or_default();
    let items = schema
        .and_then(|schema| schema.items.as_ref())
        .and_then(Value::as_str)
        .unwrap_or_default();

    if kind.eq_ignore_ascii_case("user") {
        return TransitionFieldKind::User;
    }
    if kind.eq_ignore_ascii_case("array") && items.eq_ignore_ascii_case("user") {
        return TransitionFieldKind::Users;
    }

    // Стенд, тег и другие поля с фиксированным списком приходят не отдельным
    // справочником, а готовыми вариантами в описании поля.
    if let Some(provider) = &dto.options_provider {
        let fixed = provider.kind.is_empty()
            || provider
                .kind
                .eq_ignore_ascii_case("FixedListOptionsProvider");
        if fixed {
            let values: Vec<String> = provider
                .values
                .iter()
                .filter_map(|value| match value {
                    Value::String(text) => Some(text.clone()),
                    Value::Number(number) => Some(number.to_string()),
                    Value::Bool(flag) => Some(flag.to_string()),
                    _ => None,
                })
                .collect();
            if !values.is_empty() {
                return TransitionFieldKind::Choice(values);
            }
        }
    }

    TransitionFieldKind::Text
}

/// Обложка карточки.
///
/// Если запросить `expand=sfDecoration`, API подставляет подписанные ссылки на
/// S3 — они живут сутки. Без expand приходит только номер вложения.
/// Неизвестный тип оформления пропускается.
pub fn cover(dto: Option<&DecorationDto>) -> Option<Cover> {
    let background = dto?.background.as_ref()?;

    if let Some(attachment) = background.attachment.as_ref() {
        let attachment_id = attachment
            .id
            .clone()
            .or_else(|| background.attachment_id.clone())
            .and_then(|id| id.into_string().parse().ok())?;

        return Some(Cover::File {
            attachment_id,
            thumbnail_url: attachment.download_thumbnail_url.clone(),
            image_url: attachment.download_url.clone(),
        });
    }

    match background.kind.as_str() {
        "FILE" => background
            .attachment_id
            .clone()
            .and_then(|id| id.into_string().parse().ok())
            .map(|attachment_id| Cover::File {
                attachment_id,
                thumbnail_url: None,
                image_url: None,
            }),
        "GALLERY" => background.id.clone().map(|id| Cover::Gallery {
            id: id.into_string(),
        }),
        _ => None,
    }
}

/// Вложение задачи.
///
/// Возвращает `None`, если Трекер не дал адрес файла: без него вложение
/// бесполезно, а показывать пустую строку в интерфейсе нельзя.
pub fn attachment(dto: AttachmentDto) -> Option<Attachment> {
    let content_url = dto.content?;

    let (width, height) = dto
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.size.as_deref())
        .and_then(dto::parse_dimensions)
        .map_or((None, None), |(width, height)| (Some(width), Some(height)));

    Some(Attachment {
        id: dto.id.into_string(),
        name: dto.name,
        mime_type: dto.mimetype,
        size: dto.size,
        content_url,
        thumbnail_url: dto.thumbnail,
        width,
        height,
        comment_id: dto.comment_id,
    })
}

/// Сколько символов старого и нового значения показываем в истории.
///
/// Описание или комментарий могут занимать килобайты: целиком в строке
/// истории они утопили бы остальные события. Показываем узнаваемый фрагмент
/// вокруг места правки.
const HISTORY_TEXT_LIMIT: usize = 140;

/// Событие истории изменений в понятном интерфейсу виде.
pub fn history_entry(dto: ChangelogEntryDto, key: &IssueKey) -> HistoryEntry {
    let mut changes = Vec::new();

    for field in &dto.fields {
        if let Some(change) = history_field(field) {
            changes.push(change);
        }
    }

    for change in &dto.links {
        let before = change
            .from
            .as_ref()
            .and_then(|link| history_link(link, key));
        let after = change.to.as_ref().and_then(|link| history_link(link, key));
        if before.is_none() && after.is_none() {
            continue;
        }
        let removed = after.is_none() && before.is_some();
        changes.push(HistoryChange {
            title: "Связи".to_owned(),
            before,
            after,
            removed,
        });
    }

    if let Some(after) = history_items_summary(&dto.attachments.added) {
        changes.push(HistoryChange {
            title: "Вложения".to_owned(),
            before: None,
            after: Some(after),
            removed: false,
        });
    }
    if let Some(before) = history_items_summary(&dto.attachments.removed) {
        changes.push(HistoryChange {
            title: "Вложения".to_owned(),
            before: Some(before),
            after: None,
            removed: true,
        });
    }

    if let Some(after) = history_items_summary(&dto.comments.added) {
        changes.push(HistoryChange {
            title: "Комментарий".to_owned(),
            before: None,
            after: Some(after),
            removed: false,
        });
    }
    if let Some(before) = history_items_summary(&dto.comments.removed) {
        changes.push(HistoryChange {
            title: "Комментарий".to_owned(),
            before: Some(before),
            after: None,
            removed: true,
        });
    }
    for update in &dto.comments.updated {
        let (before, after) = match (update.from.as_deref(), update.to.as_deref()) {
            (Some(before), Some(after)) => text_excerpts(before, after, HISTORY_TEXT_LIMIT),
            (Some(before), None) => (clip_text(before, HISTORY_TEXT_LIMIT), None),
            (None, Some(after)) => (None, clip_text(after, HISTORY_TEXT_LIMIT)),
            (None, None) => (
                update
                    .comment
                    .as_ref()
                    .and_then(|comment| clip_text(&comment.display, HISTORY_TEXT_LIMIT)),
                None,
            ),
        };
        if before.is_none() && after.is_none() {
            continue;
        }
        changes.push(HistoryChange {
            title: "Комментарий".to_owned(),
            before,
            after,
            removed: false,
        });
    }

    HistoryEntry {
        id: dto.id,
        author: dto.updated_by.as_ref().map(user),
        at: dto.updated_at.as_deref().and_then(dto::parse_datetime),
        kind: HistoryKind::from_api(&dto.kind),
        changes,
    }
}

/// Одно изменённое поле задачи.
fn history_field(dto: &HistoryFieldDto) -> Option<HistoryChange> {
    let field = dto.field.as_ref()?;
    let id = field.key_or_id();
    // Служебные спутники статуса и задачи не несут нового смысла для
    // человека: статус и так виден в отдельном поле.
    if matches!(
        id.as_str(),
        "statusStartTime" | "statusType" | "updatedAt" | "updatedBy" | "lastCommentUpdatedAt"
    ) {
        return None;
    }

    let display = field.display_name();
    let title = if display.trim().is_empty() {
        id.clone()
    } else {
        display
    };

    if id == "sfDecoration" {
        let before = dto
            .from
            .as_ref()
            .filter(|value| !value.is_null())
            .map(|_| "обложка выбрана".to_owned());
        let after = dto
            .to
            .as_ref()
            .filter(|value| !value.is_null())
            .map(|_| "обложка выбрана".to_owned());
        if before.is_none() && after.is_none() {
            return None;
        }
        return Some(HistoryChange {
            title,
            removed: after.is_none(),
            before,
            after,
        });
    }

    let (before, after) = match id.as_str() {
        "description" => match (
            dto.from.as_ref().and_then(Value::as_str),
            dto.to.as_ref().and_then(Value::as_str),
        ) {
            (Some(before), Some(after)) => text_excerpts(before, after, HISTORY_TEXT_LIMIT),
            (Some(before), None) => (clip_text(before, HISTORY_TEXT_LIMIT), None),
            (None, Some(after)) => (None, clip_text(after, HISTORY_TEXT_LIMIT)),
            _ => (
                history_value(dto.from.as_ref()),
                history_value(dto.to.as_ref()),
            ),
        },
        _ => (
            history_value(dto.from.as_ref()),
            history_value(dto.to.as_ref()),
        ),
    };
    if before.is_none() && after.is_none() {
        return None;
    }

    Some(HistoryChange {
        title,
        before,
        after,
        removed: false,
    })
}

/// Приводит значение поля из JSON к строке, понятной человеку.
fn history_value(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Null => None,
        Value::String(text) => clip_text(text, HISTORY_TEXT_LIMIT),
        Value::Bool(flag) => Some(if *flag { "да" } else { "нет" }.to_owned()),
        Value::Number(number) => Some(number.to_string()),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .filter_map(|item| history_value(Some(item)))
                .collect();
            if parts.is_empty() {
                None
            } else {
                clip_text(&parts.join(", "), HISTORY_TEXT_LIMIT)
            }
        }
        Value::Object(map) => {
            for name in ["display", "name", "key"] {
                if let Some(text) = map.get(name).and_then(Value::as_str) {
                    if let Some(text) = clip_text(text, HISTORY_TEXT_LIMIT) {
                        return Some(text);
                    }
                }
            }
            if let Some(id) = map.get("id") {
                if let Some(text) = history_value(Some(id)) {
                    return Some(text);
                }
            }
            clip_text(&Value::Object(map.clone()).to_string(), HISTORY_TEXT_LIMIT)
        }
    }
}

/// Связь в формате веб-клиента: задача, название связи со стороны задачи
/// и вторая задача.
fn history_link(link: &HistoryLinkDto, key: &IssueKey) -> Option<String> {
    let target = link.object.as_ref()?.key_or_id();
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let relationship = link
        .link_type
        .as_ref()
        .map(|kind| {
            let inward = kind.inward.trim();
            let outward = kind.outward.trim();
            if link.direction.eq_ignore_ascii_case("outward") {
                if outward.is_empty() {
                    inward
                } else {
                    outward
                }
            } else if inward.is_empty() {
                outward
            } else {
                inward
            }
        })
        .unwrap_or_default();

    if relationship.is_empty() {
        Some(format!("{key} {target}"))
    } else {
        Some(format!("{key} {relationship} {target}"))
    }
}

/// Имена добавленных или удалённых вложений либо текст комментариев.
fn history_items_summary(items: &[HistoryItemDto]) -> Option<String> {
    let labels: Vec<String> = items
        .iter()
        .filter_map(|item| {
            let display = normalize_spaces(&item.display);
            if !display.is_empty() {
                return Some(display);
            }
            item.id.as_ref().map(|id| match id {
                dto::IdValue::Number(value) => value.to_string(),
                dto::IdValue::Text(value) => value.clone(),
            })
        })
        .collect();
    if labels.is_empty() {
        None
    } else {
        clip_text(&labels.join(", "), HISTORY_TEXT_LIMIT)
    }
}

fn normalize_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip_text(text: &str, limit: usize) -> Option<String> {
    let text = normalize_spaces(text);
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= limit {
        return Some(text);
    }
    let mut clipped: String = text.chars().take(limit.saturating_sub(1)).collect();
    clipped.push('…');
    Some(clipped)
}

/// Старый и новый текст с фрагментом вокруг первого различия.
///
/// У длинного описания начало часто совпадает, поэтому показывать первые
/// `limit` символов с обеих сторон бессмысленно: правка в конце оказалась бы
/// за кадром.
fn text_excerpts(before: &str, after: &str, limit: usize) -> (Option<String>, Option<String>) {
    let before = normalize_spaces(before);
    let after = normalize_spaces(after);
    if before == after {
        return (None, None);
    }
    if before.is_empty() {
        return (None, clip_text(&after, limit));
    }
    if after.is_empty() {
        return (clip_text(&before, limit), None);
    }
    if before.chars().count() <= limit && after.chars().count() <= limit {
        return (Some(before), Some(after));
    }

    let old: Vec<char> = before.chars().collect();
    let new: Vec<char> = after.chars().collect();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len().saturating_sub(prefix)
        && suffix < new.len().saturating_sub(prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    (
        Some(excerpt_around(&old, prefix, suffix, limit)),
        Some(excerpt_around(&new, prefix, suffix, limit)),
    )
}

/// Окно вокруг изменённого места: немного контекста до и после.
fn excerpt_around(chars: &[char], prefix: usize, suffix: usize, limit: usize) -> String {
    let len = chars.len();
    let diff_start = prefix.min(len);
    let diff_end = len.saturating_sub(suffix).max(diff_start);
    let changed = diff_end - diff_start;

    let (start, end) = if len <= limit {
        (0, len)
    } else if changed >= limit {
        let lead = (limit / 5).min(diff_start);
        (diff_start - lead, diff_start - lead + limit)
    } else {
        let spare = limit - changed;
        let lead = (spare / 2).min(diff_start);
        let tail = (spare - lead).min(len - diff_end);
        let extra_lead = (spare - lead - tail).min(diff_start - lead);
        (diff_start - lead - extra_lead, diff_end + tail)
    };

    let mut result = String::new();
    if start > 0 {
        result.push('…');
    }
    result.extend(chars[start..end].iter());
    if end < len {
        result.push('…');
    }
    result
}

/// Связь с другой задачей.
///
/// Возвращает `None`, если ключ связанной задачи не разбирается: одна битая
/// связь не должна ронять показ всей карточки.
pub fn link(dto: LinkDto) -> Option<Link> {
    let object = dto.object.as_ref()?;
    let target_key = IssueKey::parse(&object.key_or_id()).ok()?;

    let direction = match dto.direction.as_str() {
        "outward" => LinkDirection::Outward,
        _ => LinkDirection::Inward,
    };

    // Трекер называет связь по-разному с каждой стороны: `inward` — как
    // выглядит связь со стороны этой задачи, `outward` — со стороны той.
    let (link_type, label) = match dto.link_type.as_ref() {
        Some(kind) => {
            let label = match direction {
                LinkDirection::Inward => kind.inward.clone(),
                LinkDirection::Outward => kind.outward.clone(),
            };
            let key = kind.key_or_id();
            let label = if label.is_empty() { key.clone() } else { label };
            (key, label)
        }
        None => (String::new(), String::new()),
    };

    Some(Link {
        id: dto.id.into_string(),
        direction,
        link_type,
        label,
        target_key,
        target_summary: object.display_name(),
        target_status: None,
        target_status_category: None,
        target_assignee: None,
    })
}

/// Тип связи из справочника организации.
///
/// Возвращает `None` для записи без ключа: показать её в списке нельзя.
pub fn link_type(dto: LinkTypeDto) -> Option<LinkType> {
    let key = dto.key_or_id();
    if key.is_empty() {
        return None;
    }
    Some(LinkType {
        key,
        inward: dto.inward,
        outward: dto.outward,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_without_status_gets_placeholder() {
        let dto: IssueDto =
            serde_json::from_str(r#"{"key":"A-1","summary":"Без статуса"}"#).unwrap();
        let issue = issue(dto).unwrap();
        assert_eq!(issue.status.display, "Без статуса");
        assert!(issue.board_ids.is_empty());
    }

    #[test]
    fn issue_carries_parent() {
        let dto: IssueDto = serde_json::from_str(
            r#"{"key":"A-1","summary":"Подзадача",
                "parent":{"self":"https://example/A-2","id":"10","key":"A-2",
                    "display":"Генерация озеленения"}}"#,
        )
        .unwrap();
        let issue = issue(dto).unwrap();
        let parent = issue.parent.expect("родитель разобран");
        assert_eq!(parent.key, "A-2");
        assert_eq!(parent.display, "Генерация озеленения");
    }

    #[test]
    fn issue_without_parent_has_none() {
        let dto: IssueDto = serde_json::from_str(r#"{"key":"A-1"}"#).unwrap();
        assert!(issue(dto).unwrap().parent.is_none());
    }

    #[test]
    fn rejects_issue_with_broken_key() {
        let dto: IssueDto = serde_json::from_str(r#"{"key":"сломано"}"#).unwrap();
        assert!(issue(dto).is_err());
    }

    #[test]
    fn link_is_skipped_when_target_key_is_broken() {
        let dto: LinkDto =
            serde_json::from_str(r#"{"id":1,"direction":"inward","object":{"key":"nope"}}"#)
                .unwrap();
        assert!(link(dto).is_none());
    }

    #[test]
    fn attachment_maps_dimensions_and_thumbnail() {
        let dto: AttachmentDto = serde_json::from_str(
            r#"{"id":"1638","name":"image.png","mimetype":"image/png","size":509423,
                "content":"https://example/attachments/1638/image.png",
                "thumbnail":"https://example/thumbnails/1638",
                "metadata":{"size":"747x492"}}"#,
        )
        .unwrap();
        let attachment = attachment(dto).expect("вложение разбирается");

        assert_eq!(attachment.id, "1638");
        assert_eq!(attachment.mime_type, "image/png");
        assert!(attachment.is_image());
        assert_eq!(attachment.dimensions(), Some((747, 492)));
        assert!(attachment.preview_url().contains("/thumbnails/"));
    }

    #[test]
    fn attachment_without_content_is_skipped() {
        let dto: AttachmentDto =
            serde_json::from_str(r#"{"id":"1","name":"file.zip","mimetype":"application/zip"}"#)
                .unwrap();
        assert!(attachment(dto).is_none());
    }

    #[test]
    fn attachment_without_metadata_has_no_dimensions() {
        let dto: AttachmentDto = serde_json::from_str(
            r#"{"id":"1","name":"file.bin","mimetype":"application/octet-stream",
                "content":"https://example/file"}"#,
        )
        .unwrap();
        let attachment = attachment(dto).expect("вложение разбирается");
        assert_eq!(attachment.dimensions(), None);
        assert_eq!(attachment.preview_url(), "https://example/file");
    }

    #[test]
    fn cover_from_uploaded_image() {
        let dto: DecorationDto =
            serde_json::from_str(r#"{"background":{"attachmentId":2933,"type":"FILE"}}"#).unwrap();
        assert_eq!(
            cover(Some(&dto)),
            Some(Cover::File {
                attachment_id: 2933,
                thumbnail_url: None,
                image_url: None,
            })
        );
    }

    #[test]
    fn cover_expanded_with_signed_urls() {
        let dto: DecorationDto = serde_json::from_str(
            r#"{"background":{"type":"FILE","attachment":{
                "id":2933,
                "downloadUrl":"https://s3.example/full?signature=abc",
                "downloadThumbnailUrl":"https://s3.example/thumb?signature=abc"}}}"#,
        )
        .unwrap();

        let cover = cover(Some(&dto)).expect("обложка разбирается");
        assert_eq!(
            cover.display_url(),
            Some("https://s3.example/full?signature=abc")
        );
        assert!(cover.is_loadable());
    }

    #[test]
    fn cover_from_gallery() {
        let dto: DecorationDto =
            serde_json::from_str(r#"{"background":{"id":"9","type":"GALLERY"}}"#).unwrap();
        assert_eq!(cover(Some(&dto)), Some(Cover::Gallery { id: "9".into() }));
    }

    #[test]
    fn cover_ignores_unknown_type() {
        let dto: DecorationDto =
            serde_json::from_str(r#"{"background":{"id":"9","type":"STRIPE"}}"#).unwrap();
        assert_eq!(cover(Some(&dto)), None);
    }

    #[test]
    fn cover_without_background_is_absent() {
        let dto: DecorationDto = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(cover(Some(&dto)), None);
        assert_eq!(cover(None), None);
    }

    #[test]
    fn issue_carries_cover() {
        let dto: IssueDto = serde_json::from_str(
            r#"{"key":"A-1","summary":"С обложкой",
                "sfDecoration":{"background":{"attachmentId":2933,"type":"FILE"}}}"#,
        )
        .unwrap();
        let issue = issue(dto).unwrap();
        assert_eq!(
            issue.cover,
            Some(Cover::File {
                attachment_id: 2933,
                thumbnail_url: None,
                image_url: None,
            })
        );
    }

    #[test]
    fn link_maps_direction_and_type() {
        let dto: LinkDto = serde_json::from_str(
            r#"{"id":7,"direction":"outward",
                "type":{"id":"subtask","inward":"Подзадача","outward":"Родительская задача"},
                "object":{"key":"A-2","display":"Дочерняя"}}"#,
        )
        .unwrap();
        let link = link(dto).unwrap();
        assert_eq!(link.direction, LinkDirection::Outward);
        assert_eq!(link.link_type, "subtask");
        assert_eq!(link.label, "Родительская задача");
        assert_eq!(link.target_key.as_str(), "A-2");
    }

    #[test]
    fn link_label_falls_back_to_type_when_names_missing() {
        let dto: LinkDto = serde_json::from_str(
            r#"{"id":7,"direction":"inward","type":{"id":"relates"},
                "object":{"key":"A-3"}}"#,
        )
        .unwrap();
        assert_eq!(link(dto).unwrap().label, "relates");
    }

    #[test]
    fn link_type_uses_key_when_id_is_missing() {
        let dto: LinkTypeDto = serde_json::from_str(
            r#"{"key":"dependsOn","inward":"Зависит от","outward":"От неё зависит"}"#,
        )
        .unwrap();
        let kind = link_type(dto).expect("тип разобран");
        assert_eq!(kind.key, "dependsOn");
        assert_eq!(kind.title(), "Зависит от");
    }

    #[test]
    fn link_type_without_any_key_is_skipped() {
        let dto: LinkTypeDto = serde_json::from_str(r#"{"inward":"Связь"}"#).unwrap();
        assert!(link_type(dto).is_none());
    }

    #[test]
    fn long_description_shows_the_area_around_the_edit() {
        let prefix = "Одинаковое начало. ".repeat(20);
        let before = format!("{prefix}Старое окончание.");
        let after = format!("{prefix}Новое окончание.");
        let (old, new) = text_excerpts(&before, &after, 90);

        let old = old.expect("старое значение");
        let new = new.expect("новое значение");
        assert!(old.contains("Старое окончание"), "{old}");
        assert!(new.contains("Новое окончание"), "{new}");
        assert!(old.starts_with('…'), "начало совпадает и опущено");
        assert!(new.starts_with('…'));
        assert!(old.chars().count() <= 92);
        assert!(new.chars().count() <= 92);
    }

    #[test]
    fn appended_description_is_not_cut_off_by_the_common_prefix() {
        let before = "а".repeat(240);
        let after = format!("{before} Добавлен новый абзац.");
        let (old, new) = text_excerpts(&before, &after, 80);

        assert!(old.expect("старое значение").ends_with(&"а".repeat(40)));
        let new = new.expect("новое значение");
        assert!(new.contains("Добавлен новый абзац"), "{new}");
        assert!(new.chars().count() <= 82);
    }

    #[test]
    fn unchanged_description_produces_no_history_line() {
        assert_eq!(
            text_excerpts("Одно и то же", "Одно и то же", 80),
            (None, None)
        );
    }
}

#[test]
fn issue_from_create_response_has_no_boards() {
    // Ровно так отвечает Трекер на создание задачи: доски не заполнены.
    let dto: IssueDto = serde_json::from_str(
        r#"{"key":"ARCHGAN-12","summary":"Новая","boards":null,
                "status":{"id":"1","key":"open","display":"Открыт"},
                "queue":{"id":"9","key":"ARCHGAN","display":"Генератор"},
                "description":null}"#,
    )
    .expect("ответ на создание разбирается");

    let issue = issue(dto).expect("задача разбирается");
    assert!(issue.board_ids.is_empty());
    assert_eq!(issue.status.key, "open");
    assert!(!issue.is_on_board(5));
}
