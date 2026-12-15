//! Перевод ответов API в доменные типы.
//!
//! Держим перевод отдельно от [`crate::dto`]: DTO повторяют JSON, домен —
//! то, с чем работает интерфейс. Если Трекер переименует поле, правится
//! только этот модуль.

use ft_core::{
    Attachment, Board, BoardColumn, Comment, Cover, EntityRef, Issue, IssueKey, Link,
    LinkDirection, LinkType, Queue, Transition, User,
};

use crate::dto::{
    self, AttachmentDto, BoardColumnDto, BoardDto, CommentDto, DecorationDto, EntityDto, IssueDto,
    LinkDto, LinkTypeDto, QueueDto, TransitionDto, UserDto,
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
    }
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
    })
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
