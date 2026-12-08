//! Операции, меняющие данные в Трекере.
//!
//! Отдельный тип с явным разрешением: путь записи нельзя получить случайно,
//! просто вызвав метод у читающего клиента. Это защита рабочей доски от
//! изменения во время разработки — работать с записью разрешено только на
//! тестовой очереди или стенде.

use std::fmt;

use ft_core::{Comment, Issue, IssueKey};
use serde_json::{json, Value};

use crate::convert;
use crate::dto;
use crate::error::ApiError;
use crate::transport::{HttpTransport, Method, RequestClass};
use crate::TrackerClient;

/// Разрешение менять данные.
///
/// Создаётся только явным вызовом [`WriteAccess::allow`]. Вызывать его стоит
/// осознанно: в рабочем Трекере разработка идёт в режиме чтения.
#[derive(Debug, Clone, Copy)]
pub struct WriteAccess(());

impl WriteAccess {
    /// Выдать разрешение на изменение данных.
    pub fn allow() -> Self {
        Self(())
    }
}

/// Клиент операций записи.
///
/// Создаётся из читающего клиента и разрешения:
/// `TrackerWriter::new(client, WriteAccess::allow())`.
pub struct TrackerWriter<T: HttpTransport> {
    client: TrackerClient<T>,
    _access: WriteAccess,
}

impl<T: HttpTransport> fmt::Debug for TrackerWriter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrackerWriter")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl<T: HttpTransport> TrackerWriter<T> {
    pub fn new(client: TrackerClient<T>, access: WriteAccess) -> Self {
        Self {
            client,
            _access: access,
        }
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

    /// Добавить комментарий и вернуть его в том виде, в каком его отдал Трекер.
    pub fn add_comment(&self, key: &IssueKey, text: &str) -> Result<Comment, ApiError> {
        let body = self.client.send(
            Method::Post,
            &format!("/issues/{key}/comments"),
            &[],
            Some(json!({ "text": text })),
            RequestClass::General,
        )?;
        let dto: dto::CommentDto = self.client.decode(&body)?;
        Ok(convert::comment(dto))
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

/// Набор изменений задачи.
///
/// `None` значит «не менять»: так в запрос не попадают поля, которые
/// пользователь не трогал, и Трекер не считает их изменёнными.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssuePatch {
    pub summary: Option<String>,
    pub description: Option<String>,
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

    pub fn is_empty(&self) -> bool {
        self.summary.is_none() && self.description.is_none()
    }

    pub fn to_value(&self) -> Value {
        let mut object = serde_json::Map::new();
        if let Some(summary) = &self.summary {
            object.insert("summary".into(), Value::String(summary.clone()));
        }
        if let Some(description) = &self.description {
            object.insert("description".into(), Value::String(description.clone()));
        }
        Value::Object(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
