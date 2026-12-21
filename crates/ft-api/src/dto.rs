//! Структуры ответов API Трекера.
//!
//! Это «сырой» слой: поля называются так же, как в JSON, ничего не
//! переименовывается вручную. Перевод в доменные типы — в модуле [`crate::convert`].

use chrono::{DateTime, FixedOffset};
use serde::Deserialize;

/// Идентификатор Трекера: в разных ответах приходит то числом, то строкой.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum IdValue {
    Number(u64),
    Text(String),
}

impl IdValue {
    pub fn into_string(self) -> String {
        match self {
            Self::Number(value) => value.to_string(),
            Self::Text(value) => value,
        }
    }
}

/// Разбор даты Трекера: `2026-10-14T12:39:46.882+0000`.
///
/// Смещение идёт без двоеточия, поэтому RFC 3339 напрямую не подходит.
/// Дробная часть бывает не всегда, поэтому пробуем несколько форматов.
pub fn parse_datetime(value: &str) -> Option<DateTime<FixedOffset>> {
    const WITH_MILLIS: &str = "%Y-%m-%dT%H:%M:%S%.3f%z";
    const WITHOUT_MILLIS: &str = "%Y-%m-%dT%H:%M:%S%z";

    DateTime::parse_from_str(value, WITH_MILLIS)
        .or_else(|_| DateTime::parse_from_str(value, WITHOUT_MILLIS))
        .or_else(|_| DateTime::parse_from_rfc3339(value))
        .ok()
}

/// Справочная сущность: статус, приоритет, очередь, тип задачи.
///
/// В разных ответах имя лежит в `display` или в `name`, а `key` может
/// отсутствовать — поэтому поля необязательные.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct EntityDto {
    #[serde(default)]
    pub id: Option<IdValue>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl EntityDto {
    /// Человекочитаемое имя: `display`, если есть, иначе `name`.
    pub fn display_name(&self) -> String {
        self.display
            .clone()
            .or_else(|| self.name.clone())
            .unwrap_or_default()
    }

    /// Машинное имя: `key`, если есть, иначе идентификатор.
    pub fn key_or_id(&self) -> String {
        self.key
            .clone()
            .or_else(|| self.id.clone().map(IdValue::into_string))
            .unwrap_or_default()
    }
}

/// Очередь задач.
///
/// `issueTypes` приходит только при `expand=types`; без него поле остаётся
/// пустым, и приложение не пытается ограничивать выбор типа.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueDto {
    #[serde(default)]
    pub id: Option<IdValue>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub issue_types: Vec<EntityDto>,
}

impl QueueDto {
    /// Машинное имя очереди: `key`, если есть, иначе идентификатор.
    pub fn key_or_id(&self) -> String {
        self.key
            .clone()
            .or_else(|| self.id.clone().map(IdValue::into_string))
            .unwrap_or_default()
    }

    /// Человекочитаемое имя: `display`, если есть, иначе `name`.
    pub fn display_name(&self) -> String {
        self.display
            .clone()
            .or_else(|| self.name.clone())
            .unwrap_or_default()
    }
}

/// Пользователь.
///
/// Два разных формата: вложенный пользователь (исполнитель, автор) приходит
/// с полем `id`, а ответ `/myself` — с полем `uid`. Поэтому оба необязательные.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDto {
    #[serde(default)]
    pub id: Option<IdValue>,
    /// Идентификатор пользователя в Трекере. Именно он подходит для записи
    /// полей-пользователей; `uid` в ответе `/users` обычно совпадает с ним,
    /// но полагаться на это не стоит.
    #[serde(default)]
    pub tracker_uid: Option<IdValue>,
    #[serde(default)]
    pub uid: Option<IdValue>,
    #[serde(default)]
    pub login: Option<String>,
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// Адрес аватарки, если ответ его содержит.
    #[serde(default, rename = "avatarUrl")]
    pub avatar_url: Option<String>,
    /// Уволен: аккаунт остался, но человек в организации больше не работает.
    #[serde(default)]
    pub dismissed: bool,
}

impl UserDto {
    /// Идентификатор из любого из двух полей.
    pub fn user_id(&self) -> String {
        self.id
            .clone()
            .or_else(|| self.tracker_uid.clone())
            .or_else(|| self.uid.clone())
            .map(IdValue::into_string)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoardIdDto {
    pub id: u64,
}

/// Читает поле, которое может быть `null`: тогда берётся значение по умолчанию.
///
/// `#[serde(default)]` справляется только с отсутствующим полем, а на `null`
/// разбор падает. Трекер так поступает с `boards` в ответе на создание задачи.
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueDto {
    pub key: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<EntityDto>,
    /// Категория статуса: `new`, `inProgress`, `done`, `cancelled`.
    #[serde(default)]
    pub status_type: Option<EntityDto>,
    /// Когда задача попала в текущий статус.
    #[serde(default)]
    pub status_start_time: Option<String>,
    #[serde(default)]
    pub priority: Option<EntityDto>,
    #[serde(default, rename = "type")]
    pub issue_type: Option<EntityDto>,
    #[serde(default)]
    pub queue: Option<EntityDto>,
    #[serde(default)]
    pub assignee: Option<UserDto>,
    /// Родительская задача: `self`, `id`, `key`, `display`.
    #[serde(default)]
    pub parent: Option<EntityDto>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Доски задачи. При создании Трекер отдаёт `null`, поэтому поле терпит
    /// и отсутствие, и `null`.
    #[serde(default, deserialize_with = "null_as_default")]
    pub boards: Vec<BoardIdDto>,
    #[serde(default)]
    pub comment_with_external_message_count: u32,
    #[serde(default)]
    pub comment_without_external_message_count: u32,
    #[serde(default)]
    pub favorite: bool,
    /// Срок: дата в формате `ГГГГ-ММ-ДД`.
    #[serde(default)]
    pub deadline: Option<String>,
    /// Оформление карточки: обложка на доске.
    #[serde(default)]
    pub sf_decoration: Option<DecorationDto>,
}

/// Оформление карточки задачи.
///
/// Поле называется `sfDecoration`; внутри лежит ссылка на обложку.
#[derive(Clone, Debug, Deserialize)]
pub struct DecorationDto {
    #[serde(default)]
    pub background: Option<BackgroundDto>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundDto {
    /// `FILE` — своя картинка, `GALLERY` — встроенная.
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub id: Option<IdValue>,
    #[serde(default)]
    pub attachment_id: Option<IdValue>,
    /// Заполняется, если запросить `expand=sfDecoration`.
    #[serde(default)]
    pub attachment: Option<CoverAttachmentDto>,
}

/// Вложение обложки с подписанными ссылками.
///
/// Ссылки временные: `X-Amz-Expires=86400`, то есть сутки.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverAttachmentDto {
    #[serde(default)]
    pub id: Option<IdValue>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default)]
    pub download_thumbnail_url: Option<String>,
}

impl IssueDto {
    /// Всего комментариев: API разделяет их на синхронизированные с внешними
    /// системами и остальные.
    pub fn comments_count(&self) -> u32 {
        self.comment_with_external_message_count + self.comment_without_external_message_count
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardDto {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub use_ranking: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct BoardColumnDto {
    pub id: IdValue,
    /// В списке колонок доски поле называется `name`, в отдельных ответах — `display`.
    #[serde(default, alias = "display")]
    pub name: String,
    #[serde(default)]
    pub statuses: Vec<EntityDto>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentDto {
    pub id: IdValue,
    /// Длинный идентификатор: на него ссылается `commentId` вложений.
    #[serde(default)]
    pub long_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub created_by: Option<UserDto>,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TransitionDto {
    pub id: String,
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub to: Option<EntityDto>,
    /// Экран перехода. В ответе о переходах у него только ссылка и id.
    #[serde(default)]
    pub screen: Option<EntityDto>,
}

/// Экран перехода со списком полей.
#[derive(Clone, Debug, Deserialize)]
pub struct ScreenDto {
    #[serde(default)]
    pub elements: Vec<ScreenElementDto>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ScreenElementDto {
    #[serde(default)]
    pub field: Option<EntityDto>,
    #[serde(default)]
    pub required: bool,
}

/// Описание поля задачи: что это за значение и из чего его выбирать.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldDto {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schema: Option<FieldSchemaDto>,
    #[serde(default)]
    pub options_provider: Option<FieldOptionsProviderDto>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FieldSchemaDto {
    #[serde(default, rename = "type")]
    pub kind: String,
    /// У массива здесь имя типа элементов: `user`, `string` и т. п.
    #[serde(default)]
    pub items: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct FieldOptionsProviderDto {
    #[serde(default, rename = "type")]
    pub kind: String,
    /// Готовые варианты фиксированного списка. У остальных провайдеров
    /// значения приходят отдельным запросом или подсказкой, а не здесь.
    #[serde(default)]
    pub values: Vec<serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkTypeDto {
    #[serde(default)]
    pub id: String,
    /// В справочнике `GET /linktypes` ключ может лежать и в `key`.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub inward: String,
    #[serde(default)]
    pub outward: String,
}

impl LinkTypeDto {
    /// Машинное имя типа: `id`, если он есть, иначе `key`.
    pub fn key_or_id(&self) -> String {
        if self.id.trim().is_empty() {
            self.key.trim().to_owned()
        } else {
            self.id.trim().to_owned()
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct LinkDto {
    pub id: IdValue,
    #[serde(default)]
    pub direction: String,
    #[serde(default, rename = "type")]
    pub link_type: Option<LinkTypeDto>,
    #[serde(default)]
    pub object: Option<EntityDto>,
}

/// Метаданные файла: Трекер отдаёт размеры картинки строкой «747x492».
#[derive(Clone, Debug, Deserialize)]
pub struct AttachmentMetadataDto {
    #[serde(default)]
    pub size: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AttachmentDto {
    pub id: IdValue,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mimetype: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub metadata: Option<AttachmentMetadataDto>,
    /// Длинный идентификатор комментария, к которому приложен файл.
    /// У вложения самой задачи поле отсутствует.
    #[serde(default, rename = "commentId")]
    pub comment_id: Option<String>,
}

/// Событие истории изменений задачи.
///
/// Кроме описанных в документации полей и комментариев Трекер присылает
/// `links` и `attachments`: по ним видно, какую именно связь или файл
/// добавили либо удалили.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangelogEntryDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub updated_by: Option<UserDto>,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub fields: Vec<HistoryFieldDto>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub links: Vec<HistoryLinkChangeDto>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub attachments: HistoryAttachmentsDto,
    #[serde(default, deserialize_with = "null_as_default")]
    pub comments: HistoryCommentsDto,
}

/// Изменение одного поля задачи.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryFieldDto {
    #[serde(default)]
    pub field: Option<EntityDto>,
    /// Значение до и после изменения бывает строкой, объектом, массивом или
    /// `null`: форма зависит от поля.
    #[serde(default)]
    pub from: Option<serde_json::Value>,
    #[serde(default)]
    pub to: Option<serde_json::Value>,
}

/// Одно изменение в списке связей: добавление, удаление или замена.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryLinkChangeDto {
    #[serde(default)]
    pub from: Option<HistoryLinkDto>,
    #[serde(default)]
    pub to: Option<HistoryLinkDto>,
}

/// Связь в событии истории.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryLinkDto {
    #[serde(default)]
    pub direction: String,
    #[serde(default, rename = "type")]
    pub link_type: Option<LinkTypeDto>,
    #[serde(default)]
    pub object: Option<EntityDto>,
}

/// Добавленные или удалённые вложения.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryAttachmentsDto {
    #[serde(default, deserialize_with = "null_as_default")]
    pub added: Vec<HistoryItemDto>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub removed: Vec<HistoryItemDto>,
}

/// Добавленные, удалённые или изменённые комментарии.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryCommentsDto {
    #[serde(default, deserialize_with = "null_as_default")]
    pub added: Vec<HistoryItemDto>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub removed: Vec<HistoryItemDto>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub updated: Vec<HistoryCommentUpdateDto>,
}

/// Краткое описание комментария или файла в событии истории.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItemDto {
    #[serde(default)]
    pub id: Option<IdValue>,
    #[serde(default)]
    pub display: String,
}

/// Изменение текста комментария.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HistoryCommentUpdateDto {
    #[serde(default)]
    pub comment: Option<HistoryItemDto>,
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

/// Разбирает «747x492» в пару чисел.
pub fn parse_dimensions(value: &str) -> Option<(u32, u32)> {
    let (width, height) = value.split_once('x')?;
    Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
}

/// Ответ с ошибкой: Трекер кладёт текст в массив `errorMessages`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorDto {
    #[serde(default)]
    pub error_messages: Option<Vec<String>>,
    #[serde(default)]
    pub message: Option<String>,
}

impl ErrorDto {
    /// Одна строка с описанием ошибки для интерфейса.
    pub fn describe(&self) -> Option<String> {
        if let Some(messages) = &self.error_messages {
            if !messages.is_empty() {
                return Some(messages.join("; "));
            }
        }
        self.message.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tracker_date_with_millis() {
        let parsed =
            parse_datetime("2026-10-14T12:39:46.882+0000").expect("дата должна разбираться");
        // 2026-10-14T12:39:46Z
        assert_eq!(parsed.timestamp(), 1_791_981_586);
        assert_eq!(parsed.offset().local_minus_utc(), 0);
    }

    #[test]
    fn keeps_offset_of_tracker_date() {
        let parsed =
            parse_datetime("2026-12-08T16:18:23.605+0300").expect("дата должна разбираться");
        assert_eq!(parsed.offset().local_minus_utc(), 3 * 3600);
    }

    #[test]
    fn parses_tracker_date_without_millis() {
        assert!(parse_datetime("2026-10-14T12:39:46+0000").is_some());
    }

    #[test]
    fn parses_rfc3339_as_fallback() {
        assert!(parse_datetime("2026-10-14T12:39:46.882+03:00").is_some());
    }

    #[test]
    fn rejects_garbage_date() {
        assert!(parse_datetime("вчера").is_none());
    }

    #[test]
    fn id_accepts_number_and_string() {
        let number: IdValue = serde_json::from_str("9530").unwrap();
        let text: IdValue = serde_json::from_str("\"69bd1f5b0d\"").unwrap();
        assert_eq!(number.into_string(), "9530");
        assert_eq!(text.into_string(), "69bd1f5b0d");
    }

    #[test]
    fn entity_prefers_display_over_name() {
        let dto: EntityDto =
            serde_json::from_str(r#"{"id":"3","key":"inProgress","display":"В работе"}"#).unwrap();
        assert_eq!(dto.display_name(), "В работе");
        assert_eq!(dto.key_or_id(), "inProgress");
    }

    #[test]
    fn entity_falls_back_to_name_and_id() {
        let dto: EntityDto = serde_json::from_str(r#"{"id":20,"name":"Открыто"}"#).unwrap();
        assert_eq!(dto.display_name(), "Открыто");
        assert_eq!(dto.key_or_id(), "20");
    }

    #[test]
    fn comments_count_sums_both_counters() {
        let dto: IssueDto = serde_json::from_str(
            r#"{"key":"A-1","commentWithExternalMessageCount":2,
                "commentWithoutExternalMessageCount":3}"#,
        )
        .unwrap();
        assert_eq!(dto.comments_count(), 5);
    }

    #[test]
    fn issue_parses_with_minimal_payload() {
        // Поиск с проекцией полей отдаёт только запрошенные поля.
        let dto: IssueDto = serde_json::from_str(r#"{"key":"A-1","summary":"Тест"}"#).unwrap();
        assert_eq!(dto.key, "A-1");
        assert!(dto.status.is_none());
        assert_eq!(dto.comments_count(), 0);
    }

    #[test]
    fn user_id_comes_from_id_or_uid() {
        let nested: UserDto =
            serde_json::from_str(r#"{"id":"8000000000000002","display":"Анна"}"#).unwrap();
        let myself: UserDto =
            serde_json::from_str(r#"{"uid":8000000000000001,"display":"Иван"}"#).unwrap();
        assert_eq!(nested.user_id(), "8000000000000002");
        assert_eq!(myself.user_id(), "8000000000000001");
    }

    #[test]
    fn parses_attachment_dimensions() {
        assert_eq!(parse_dimensions("747x492"), Some((747, 492)));
        assert_eq!(parse_dimensions("1522x985"), Some((1522, 985)));
        assert_eq!(parse_dimensions(" 10x20 "), Some((10, 20)));
    }

    #[test]
    fn rejects_malformed_dimensions() {
        assert_eq!(parse_dimensions("747"), None);
        assert_eq!(parse_dimensions("a x b"), None);
        assert_eq!(parse_dimensions("747x"), None);
    }

    #[test]
    fn error_dto_joins_messages() {
        let dto: ErrorDto =
            serde_json::from_str(r#"{"errorMessages":["первая","вторая"]}"#).unwrap();
        assert_eq!(dto.describe().as_deref(), Some("первая; вторая"));
    }

    #[test]
    fn error_dto_falls_back_to_message() {
        let dto: ErrorDto = serde_json::from_str(r#"{"message":"нет доступа"}"#).unwrap();
        assert_eq!(dto.describe().as_deref(), Some("нет доступа"));
    }

    #[test]
    fn board_column_accepts_display_alias() {
        let dto: BoardColumnDto =
            serde_json::from_str(r#"{"id":"4","display":"Разработка"}"#).unwrap();
        assert_eq!(dto.name, "Разработка");
    }
}
