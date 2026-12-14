//! Операции, меняющие данные в Трекере.
//!
//! Отдельный тип с явным разрешением: путь записи нельзя получить случайно,
//! просто вызвав метод у читающего клиента. Ограничений по очередям нет:
//! приложение работает с теми досками, которые открыл пользователь.

use std::fmt;

use ft_core::{Attachment, Comment, Issue, IssueKey, Link};
use serde_json::{json, Value};

use crate::convert;
use crate::dto;
use crate::error::ApiError;
use crate::transport::{HttpTransport, Method, RequestClass};
use crate::TrackerClient;

/// Разрешение менять данные.
///
/// Создаётся только явным вызовом [`WriteAccess::allow`]: путь записи нельзя
/// получить случайно, просто вызвав метод у читающего клиента.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteAccess;

impl WriteAccess {
    /// Разрешает запись.
    pub fn allow() -> Self {
        Self
    }
}

/// Клиент операций записи.
///
/// Заимствует читающий клиент, поэтому его можно создавать на каждый вызов
/// и не копировать настройки соединения.
///
/// Создаётся из читающего клиента и разрешения:
/// `TrackerWriter::new(&client, WriteAccess::allow())`.
pub struct TrackerWriter<'a, T: HttpTransport> {
    client: &'a TrackerClient<T>,
    access: WriteAccess,
}

impl<T: HttpTransport> fmt::Debug for TrackerWriter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrackerWriter")
            .field("client", &self.client)
            .field("access", &self.access)
            .finish_non_exhaustive()
    }
}

impl<'a, T: HttpTransport> TrackerWriter<'a, T> {
    pub fn new(client: &'a TrackerClient<T>, access: WriteAccess) -> Self {
        Self { client, access }
    }

    pub fn access(&self) -> &WriteAccess {
        &self.access
    }

    /// Читающий клиент с теми же учётными данными: нужен, чтобы после записи
    /// получить актуальное состояние задачи.
    pub fn client(&self) -> &TrackerClient<T> {
        self.client
    }

    /// Создать задачу и вернуть её такой, какой её отдал Трекер.
    pub fn create_issue(&self, draft: &NewIssue) -> Result<Issue, ApiError> {
        let body = self.client.send(
            Method::Post,
            "/issues",
            &[],
            Some(draft.to_value()),
            RequestClass::General,
        )?;
        let dto: dto::IssueDto = self.client.decode(&body)?;
        convert::issue(dto)
    }

    /// Выполнить переход между статусами.
    ///
    /// Идентификатор перехода берётся из [`TrackerClient::transitions`]:
    /// у каждой задачи он свой.
    pub fn execute_transition(&self, key: &IssueKey, transition_id: &str) -> Result<(), ApiError> {
        self.client.send(
            Method::Post,
            &format!("/issues/{key}/transitions/{transition_id}/_execute"),
            &[],
            None,
            RequestClass::General,
        )?;
        Ok(())
    }

    /// Выполнить переход, который требует заполнить поля.
    ///
    /// У некоторых переходов есть экран: например, закрытие задачи требует
    /// резолюцию. Поля передаются в теле запроса как есть.
    pub fn execute_transition_with(
        &self,
        key: &IssueKey,
        transition_id: &str,
        fields: &Value,
    ) -> Result<(), ApiError> {
        self.client.send(
            Method::Post,
            &format!("/issues/{key}/transitions/{transition_id}/_execute"),
            &[],
            Some(fields.clone()),
            RequestClass::General,
        )?;
        Ok(())
    }

    /// Удалить связь задачи с другой задачей.
    pub fn remove_link(&self, key: &IssueKey, link_id: &str) -> Result<(), ApiError> {
        self.client.send(
            Method::Delete,
            &format!("/issues/{key}/links/{link_id}"),
            &[],
            None,
            RequestClass::General,
        )?;
        Ok(())
    }

    /// Добавить комментарий и вернуть его в том виде, в каком его отдал Трекер.
    pub fn add_comment(&self, key: &IssueKey, text: &str) -> Result<Comment, ApiError> {
        self.add_comment_with(key, text, &[])
    }

    /// Добавить комментарий, призвав в него пользователей.
    ///
    /// `summonees` — идентификаторы (`trackerUid` или `cloudUid`): по ним
    /// Трекер рассылает уведомления. Сами упоминания в тексте пишутся как
    /// `@login`, поэтому вместе с ними отправляется `markupType: "md"`.
    pub fn add_comment_with(
        &self,
        key: &IssueKey,
        text: &str,
        summonees: &[String],
    ) -> Result<Comment, ApiError> {
        let body = self.client.send(
            Method::Post,
            &format!("/issues/{key}/comments"),
            &[],
            Some(comment_body(text, summonees)),
            RequestClass::General,
        )?;
        let dto: dto::CommentDto = self.client.decode(&body)?;
        Ok(convert::comment(dto))
    }

    /// Загружает файл в задачу и возвращает вложение.
    ///
    /// Трекер принимает `multipart/form-data` с полем `file`; JSON здесь не
    /// подходит, поэтому тело собирается вручную.
    pub fn upload_attachment(
        &self,
        key: &IssueKey,
        upload: &AttachmentUpload,
    ) -> Result<Attachment, ApiError> {
        let boundary = multipart_boundary();
        let body = multipart_body(&boundary, upload);
        let content_type = format!("multipart/form-data; boundary={boundary}");

        let response = self.client.send_raw(
            Method::Post,
            &format!("/issues/{key}/attachments"),
            &[],
            &content_type,
            body,
            RequestClass::General,
        )?;

        let dto: dto::AttachmentDto = self.client.decode(&response)?;
        convert::attachment(dto).ok_or(ApiError::AttachmentWithoutUrl)
    }

    /// Удалить вложение задачи.
    pub fn remove_attachment(&self, key: &IssueKey, attachment_id: &str) -> Result<(), ApiError> {
        self.client.send(
            Method::Delete,
            &format!("/issues/{key}/attachments/{attachment_id}"),
            &[],
            None,
            RequestClass::General,
        )?;
        Ok(())
    }

    /// Изменить текст комментария.
    pub fn update_comment(
        &self,
        key: &IssueKey,
        comment_id: &str,
        text: &str,
    ) -> Result<Comment, ApiError> {
        self.update_comment_with(key, comment_id, text, &[])
    }

    /// Изменить текст комментария, призвав в него пользователей.
    pub fn update_comment_with(
        &self,
        key: &IssueKey,
        comment_id: &str,
        text: &str,
        summonees: &[String],
    ) -> Result<Comment, ApiError> {
        let body = self.client.send(
            Method::Patch,
            &format!("/issues/{key}/comments/{comment_id}"),
            &[],
            Some(comment_body(text, summonees)),
            RequestClass::General,
        )?;
        let dto: dto::CommentDto = self.client.decode(&body)?;
        Ok(convert::comment(dto))
    }

    /// Связать задачу с другой. `relationship` — ключ типа связи Трекера.
    pub fn add_link(
        &self,
        key: &IssueKey,
        relationship: &str,
        target: &str,
    ) -> Result<Link, ApiError> {
        let body = self.client.send(
            Method::Post,
            &format!("/issues/{key}/links"),
            &[],
            Some(json!({ "relationship": relationship, "issue": target })),
            RequestClass::General,
        )?;
        let dto: dto::LinkDto = self.client.decode(&body)?;
        convert::link(dto).ok_or(ApiError::Rejected {
            status: 200,
            message: "Трекер не вернул вторую задачу связи".to_owned(),
        })
    }

    /// Изменить поля задачи. Пустой набор изменений не отправляется:
    /// вместо этого возвращается текущее состояние задачи.
    pub fn update_issue(&self, key: &IssueKey, patch: &IssuePatch) -> Result<Issue, ApiError> {
        if patch.is_empty() {
            return self.client.issue(key);
        }

        let body = self.client.send(
            Method::Patch,
            &format!("/issues/{key}"),
            &[],
            Some(patch.to_value()),
            RequestClass::General,
        )?;
        let dto: dto::IssueDto = self.client.decode(&body)?;
        convert::issue(dto)
    }
}

/// Выполняет переход, подставляя резолюцию, если Трекер её требует.
///
/// Требование зависит от настроек рабочего процесса очереди, поэтому вместо
/// угадывания пробуем обычный переход, а на отказе с упоминанием резолюции
/// повторяем с полем. Лишний запрос бывает только при закрытии.
pub fn execute_transition<T: HttpTransport>(
    writer: &TrackerWriter<'_, T>,
    key: &IssueKey,
    transition_id: &str,
) -> Result<(), ApiError> {
    match writer.execute_transition(key, transition_id) {
        Err(ApiError::Rejected {
            status: 422,
            message,
        }) if mentions_resolution(&message) => {
            writer.execute_transition_with(key, transition_id, &json!({ "resolution": "fixed" }))
        }
        other => other,
    }
}

fn mentions_resolution(message: &str) -> bool {
    let lowered = message.to_lowercase();
    lowered.contains("резолюц") || lowered.contains("resolution")
}

/// Файл для загрузки в задачу.
///
/// Имя и тип передаются отдельно от содержимого: расширение файла не всегда
/// надёжно, а `multipart/form-data` требует их в заголовке части.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentUpload {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

impl AttachmentUpload {
    pub fn new(name: impl Into<String>, mime: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            mime: mime.into(),
            bytes,
        }
    }
}

/// Тело запроса на комментарий.
///
/// `markupType: "md"` нужен, чтобы `@login` и YFM-разметка разбирались так же,
/// как в веб-клиенте. Пустой список призванных не отправляем: Трекеру он
/// ничего не добавляет, а тело становится длиннее.
fn comment_body(text: &str, summonees: &[String]) -> Value {
    let mut body = json!({ "text": text, "markupType": "md" });
    if !summonees.is_empty() {
        body["summonees"] = json!(summonees);
    }
    body
}

fn multipart_boundary() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("----FastTrackerBoundary{nanos:032x}")
}

/// Экранирует имя для заголовка `Content-Disposition`.
///
/// Кавычки и переводы строк сломали бы разбор multipart, поэтому заменяются.
fn header_filename(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|character| match character {
            '"' | '\\' | '\r' | '\n' => '_',
            other => other,
        })
        .collect();
    if sanitized.trim().is_empty() {
        "file".to_owned()
    } else {
        sanitized
    }
}

fn multipart_body(boundary: &str, upload: &AttachmentUpload) -> Vec<u8> {
    let mut body = Vec::with_capacity(upload.bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n",
            header_filename(&upload.name)
        )
        .as_bytes(),
    );
    body.extend_from_slice(format!("Content-Type: {}\r\n\r\n", upload.mime).as_bytes());
    body.extend_from_slice(&upload.bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Данные новой задачи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewIssue {
    queue: String,
    summary: String,
    description: Option<String>,
    issue_type: Option<String>,
    priority: Option<String>,
    assignee: Option<String>,
    deadline: Option<String>,
    parent: Option<String>,
}

impl NewIssue {
    pub fn new(queue: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            queue: queue.into(),
            summary: summary.into(),
            description: None,
            issue_type: None,
            priority: None,
            assignee: None,
            deadline: None,
            parent: None,
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Тип задачи: ключ из справочника организации.
    pub fn issue_type(mut self, issue_type: impl Into<String>) -> Self {
        self.issue_type = Some(issue_type.into());
        self
    }

    /// Приоритет: ключ из справочника организации.
    pub fn priority(mut self, priority: impl Into<String>) -> Self {
        self.priority = Some(priority.into());
        self
    }

    /// Исполнитель: логин сотрудника.
    pub fn assignee(mut self, assignee: impl Into<String>) -> Self {
        self.assignee = Some(assignee.into());
        self
    }

    /// Срок в формате `ГГГГ-ММ-ДД`.
    pub fn deadline(mut self, deadline: impl Into<String>) -> Self {
        self.deadline = Some(deadline.into());
        self
    }

    /// Родительская задача: ключ вида `ARCHGAN-5`.
    pub fn parent(mut self, parent: impl Into<String>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    pub fn queue(&self) -> &str {
        &self.queue
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }

    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("queue".into(), Value::String(self.queue.clone()));
        object.insert("summary".into(), Value::String(self.summary.clone()));

        for (name, value) in [
            ("description", &self.description),
            ("type", &self.issue_type),
            ("priority", &self.priority),
            ("assignee", &self.assignee),
            ("deadline", &self.deadline),
            ("parent", &self.parent),
        ] {
            if let Some(value) = value {
                object.insert(name.into(), Value::String(value.clone()));
            }
        }

        Value::Object(object)
    }
}

/// Набор изменений задачи.
///
/// `None` значит «не менять»: так в запрос не попадают поля, которые
/// пользователь не трогал, и Трекер не считает их изменёнными.
/// Значение поля, которое можно не только задать, но и очистить.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValue<T> {
    Set(T),
    /// Снять значение: в запросе это `null`.
    Clear,
}

impl FieldValue<String> {
    fn to_json(&self) -> Value {
        match self {
            Self::Set(value) => Value::String(value.clone()),
            Self::Clear => Value::Null,
        }
    }
}

/// Какие поля задачи нужно изменить.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssuePatch {
    pub summary: Option<String>,
    pub description: Option<String>,
    /// Исполнитель: логин сотрудника.
    pub assignee: Option<FieldValue<String>>,
    /// Приоритет: ключ из справочника организации. Снять нельзя: API
    /// принимает `null` с ответом 200, но значение не меняет.
    pub priority: Option<String>,
    /// Тип задачи: ключ из справочника организации. Снять нельзя по той же
    /// причине, что и приоритет.
    pub issue_type: Option<String>,
    /// Срок в формате `ГГГГ-ММ-ДД`.
    pub deadline: Option<FieldValue<String>>,
    /// Родительская задача: ключ вида `ARCHGAN-5`.
    pub parent: Option<FieldValue<String>>,
}

impl IssuePatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn assignee(mut self, login: impl Into<String>) -> Self {
        self.assignee = Some(FieldValue::Set(login.into()));
        self
    }

    /// Снять исполнителя с задачи.
    pub fn clear_assignee(mut self) -> Self {
        self.assignee = Some(FieldValue::Clear);
        self
    }

    pub fn priority(mut self, key: impl Into<String>) -> Self {
        self.priority = Some(key.into());
        self
    }

    pub fn issue_type(mut self, key: impl Into<String>) -> Self {
        self.issue_type = Some(key.into());
        self
    }

    pub fn deadline(mut self, date: impl Into<String>) -> Self {
        self.deadline = Some(FieldValue::Set(date.into()));
        self
    }

    /// Снять срок с задачи.
    pub fn clear_deadline(mut self) -> Self {
        self.deadline = Some(FieldValue::Clear);
        self
    }

    /// Назначить родительскую задачу.
    pub fn parent(mut self, key: impl Into<String>) -> Self {
        self.parent = Some(FieldValue::Set(key.into()));
        self
    }

    /// Снять родительскую задачу.
    pub fn clear_parent(mut self) -> Self {
        self.parent = Some(FieldValue::Clear);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.summary.is_none()
            && self.description.is_none()
            && self.assignee.is_none()
            && self.priority.is_none()
            && self.issue_type.is_none()
            && self.deadline.is_none()
            && self.parent.is_none()
    }

    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        if let Some(summary) = &self.summary {
            object.insert("summary".into(), Value::String(summary.clone()));
        }
        if let Some(description) = &self.description {
            object.insert("description".into(), Value::String(description.clone()));
        }
        if let Some(assignee) = &self.assignee {
            object.insert("assignee".into(), assignee.to_json());
        }
        if let Some(priority) = &self.priority {
            object.insert("priority".into(), Value::String(priority.clone()));
        }
        if let Some(issue_type) = &self.issue_type {
            object.insert("type".into(), Value::String(issue_type.clone()));
        }
        if let Some(deadline) = &self.deadline {
            object.insert("deadline".into(), deadline.to_json());
        }
        if let Some(parent) = &self.parent {
            object.insert("parent".into(), parent.to_json());
        }
        Value::Object(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_is_an_explicit_marker() {
        // Ни очередей, ни других границ: разрешение только само по себе.
        let access = WriteAccess::allow();
        assert_eq!(access, WriteAccess::allow());
    }

    #[test]
    fn header_filename_is_sanitized() {
        assert_eq!(header_filename("лог \"2026\".txt"), "лог _2026_.txt");
        assert_eq!(header_filename("   "), "file");
    }

    #[test]
    fn multipart_body_has_boundaries_and_bytes() {
        let upload = AttachmentUpload::new("a.txt", "text/plain", b"hello".to_vec());
        let body = multipart_body("BOUND", &upload);
        let text = String::from_utf8_lossy(&body);

        assert!(text.starts_with("--BOUND\r\n"));
        assert!(text.contains("name=\"file\""));
        assert!(text.contains("filename=\"a.txt\""));
        assert!(text.contains("Content-Type: text/plain"));
        assert!(text.contains("hello"));
        assert!(text.ends_with("--BOUND--\r\n"));
    }

    #[test]
    fn empty_patch_sends_nothing() {
        assert!(IssuePatch::new().is_empty());
        assert_eq!(IssuePatch::new().to_value(), json!({}));
    }

    #[test]
    fn patch_contains_only_touched_fields() {
        let value = IssuePatch::new().summary("Новое имя").to_value();
        assert_eq!(value, json!({ "summary": "Новое имя" }));
        assert!(value.get("description").is_none());
    }

    #[test]
    fn patch_with_two_fields() {
        let value = IssuePatch::new()
            .summary("Заголовок")
            .description("Описание")
            .to_value();
        assert_eq!(value["summary"], "Заголовок");
        assert_eq!(value["description"], "Описание");
    }

    #[test]
    fn priority_and_type_are_sent_by_key() {
        let value = IssuePatch::new()
            .priority("critical")
            .issue_type("bug")
            .to_value();
        assert_eq!(value, json!({ "priority": "critical", "type": "bug" }));
    }

    #[test]
    fn new_issue_serializes_required_fields() {
        let draft = NewIssue::new("ARCHGAN", "Проверка клиента");
        assert_eq!(
            draft.to_value(),
            json!({ "queue": "ARCHGAN", "summary": "Проверка клиента" })
        );
    }

    #[test]
    fn new_issue_with_description() {
        let draft = NewIssue::new("ARCHGAN", "Проверка").description("Подробности");
        assert_eq!(draft.to_value()["description"], "Подробности");
    }
}
