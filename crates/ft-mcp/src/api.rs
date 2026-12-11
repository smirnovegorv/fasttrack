//! Доступ к API Трекера для инструментов MCP.
//!
//! Инструменты не знают, откуда берутся данные: настоящий клиент и заглушка
//! для тестов реализуют один трейт [`Api`]. Так правила инструментов
//! проверяются без сети.

use std::sync::{Arc, Mutex, PoisonError};

use ft_api::{
    ApiError, AttachmentUpload, Credentials, IssuePatch, IssueQuery, NewIssue, TrackerClient,
    TrackerWriter, UreqTransport, WriteAccess,
};
use ft_core::{Attachment, Comment, EntityRef, Issue, IssueKey, Link, Transition, User};

use crate::link::AppLink;

/// Поля списка задач: описание в список не попадает, иначе ответ вырастает
/// в разы. Остальное нужно для колонки, исполнителя и сортировки.
pub const LIST_FIELDS: [&str; 13] = [
    "key",
    "summary",
    "status",
    "statusType",
    "assignee",
    "parent",
    "priority",
    "type",
    "queue",
    "boards",
    "createdAt",
    "updatedAt",
    "statusStartTime",
];

/// Какую страницу задач доски прочитать.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuesQuery {
    pub board_id: u64,
    /// Текст для поиска по заголовку, описанию и комментариям.
    pub text: Option<String>,
    /// Номер страницы, начиная с 1.
    pub page: u32,
    pub limit: u32,
}

/// Операции Трекера, нужные инструментам.
pub trait Api: Send + Sync {
    fn issues(&self, query: &IssuesQuery) -> Result<Vec<Issue>, String>;
    fn issue(&self, key: &IssueKey) -> Result<Issue, String>;
    fn comments(&self, key: &IssueKey) -> Result<Vec<Comment>, String>;
    fn attachments(&self, key: &IssueKey) -> Result<Vec<Attachment>, String>;
    fn transitions(&self, key: &IssueKey) -> Result<Vec<Transition>, String>;
    fn links(&self, key: &IssueKey) -> Result<Vec<Link>, String>;
    fn download(&self, url: &str) -> Result<Vec<u8>, String>;
    /// Справочник сотрудников организации.
    fn users(&self) -> Result<Vec<User>, String>;
    /// Текущий пользователь: под ним работает приложение.
    fn me(&self) -> Result<User, String>;
    /// Справочник приоритетов организации.
    fn priorities(&self) -> Result<Vec<EntityRef>, String>;
    /// Справочник типов задач организации.
    fn issue_types(&self) -> Result<Vec<EntityRef>, String>;
    /// Очереди организации: где создаются задачи.
    fn queues(&self) -> Result<Vec<EntityRef>, String>;
    fn update(&self, key: &IssueKey, patch: &IssuePatch) -> Result<Issue, String>;
    fn create_issue(&self, draft: &NewIssue) -> Result<Issue, String>;
    fn upload(&self, key: &IssueKey, upload: &AttachmentUpload) -> Result<Attachment, String>;
    fn remove_attachment(&self, key: &IssueKey, attachment_id: &str) -> Result<(), String>;
    fn add_comment(&self, key: &IssueKey, text: &str) -> Result<Comment, String>;
    fn update_comment(
        &self,
        key: &IssueKey,
        comment_id: &str,
        text: &str,
    ) -> Result<Comment, String>;
    fn add_link(&self, key: &IssueKey, relationship: &str, target: &str) -> Result<Link, String>;
    fn remove_link(&self, key: &IssueKey, link_id: &str) -> Result<(), String>;
    fn execute_transition(&self, key: &IssueKey, transition_id: &str) -> Result<(), String>;
}

/// Настоящий клиент Трекера.
///
/// Клиент пересоздаётся только при смене организации или токена: держать его
/// в [`AppLink`] нельзя, сервер живёт отдельно от потока окна.
pub struct TrackerApi {
    link: Arc<dyn AppLink>,
    cached: Mutex<Option<(Credentials, Arc<TrackerClient<UreqTransport>>)>>,
}

impl std::fmt::Debug for TrackerApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TrackerApi")
    }
}

impl TrackerApi {
    pub fn new(link: Arc<dyn AppLink>) -> Self {
        Self {
            link,
            cached: Mutex::new(None),
        }
    }

    fn client(&self) -> Result<Arc<TrackerClient<UreqTransport>>, String> {
        let credentials = self.link.credentials().ok_or_else(|| {
            "нет учётных данных: войдите в Трекер в FastTracker и выберите организацию".to_owned()
        })?;

        let mut cached = self.cached.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, client)) = cached.as_ref() {
            if *known == credentials {
                return Ok(Arc::clone(client));
            }
        }

        let client = Arc::new(TrackerClient::new(
            UreqTransport::new(),
            credentials.clone(),
        ));
        *cached = Some((credentials, Arc::clone(&client)));
        Ok(client)
    }
}

impl Api for TrackerApi {
    fn issues(&self, query: &IssuesQuery) -> Result<Vec<Issue>, String> {
        let text = match query.text.as_deref().map(str::trim) {
            Some(text) if !text.is_empty() => search_query(query.board_id, &escape_query(text)),
            _ => format!("Boards: {}", query.board_id),
        };

        let request = IssueQuery::new(text)
            .fields(LIST_FIELDS)
            .per_page(query.limit)
            .page(query.page);

        self.client()
            .and_then(|client| client.search(&request).map_err(describe))
    }

    fn issue(&self, key: &IssueKey) -> Result<Issue, String> {
        self.client()
            .and_then(|client| client.issue(key).map_err(describe))
    }

    fn comments(&self, key: &IssueKey) -> Result<Vec<Comment>, String> {
        self.client()
            .and_then(|client| client.comments(key).map_err(describe))
    }

    fn attachments(&self, key: &IssueKey) -> Result<Vec<Attachment>, String> {
        self.client()
            .and_then(|client| client.attachments(key).map_err(describe))
    }

    fn transitions(&self, key: &IssueKey) -> Result<Vec<Transition>, String> {
        self.client()
            .and_then(|client| client.transitions(key).map_err(describe))
    }

    fn links(&self, key: &IssueKey) -> Result<Vec<Link>, String> {
        self.client()
            .and_then(|client| client.links(key).map_err(describe))
    }

    fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        self.client()
            .and_then(|client| client.download(url).map_err(describe))
    }

    fn users(&self) -> Result<Vec<User>, String> {
        self.client()
            .and_then(|client| client.users().map_err(describe))
    }

    fn me(&self) -> Result<User, String> {
        self.client()
            .and_then(|client| client.myself().map_err(describe))
    }

    fn priorities(&self) -> Result<Vec<EntityRef>, String> {
        self.client()
            .and_then(|client| client.priorities().map_err(describe))
    }

    fn issue_types(&self) -> Result<Vec<EntityRef>, String> {
        self.client()
            .and_then(|client| client.issue_types().map_err(describe))
    }

    fn queues(&self) -> Result<Vec<EntityRef>, String> {
        self.client()
            .and_then(|client| client.queues().map_err(describe))
    }

    fn update(&self, key: &IssueKey, patch: &IssuePatch) -> Result<Issue, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .update_issue(key, patch)
            .map_err(describe)
    }

    fn create_issue(&self, draft: &NewIssue) -> Result<Issue, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .create_issue(draft)
            .map_err(describe)
    }

    fn upload(&self, key: &IssueKey, upload: &AttachmentUpload) -> Result<Attachment, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .upload_attachment(key, upload)
            .map_err(describe)
    }

    fn remove_attachment(&self, key: &IssueKey, attachment_id: &str) -> Result<(), String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .remove_attachment(key, attachment_id)
            .map_err(describe)
    }

    fn add_comment(&self, key: &IssueKey, text: &str) -> Result<Comment, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .add_comment(key, text)
            .map_err(describe)
    }

    fn update_comment(
        &self,
        key: &IssueKey,
        comment_id: &str,
        text: &str,
    ) -> Result<Comment, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .update_comment(key, comment_id, text)
            .map_err(describe)
    }

    fn add_link(&self, key: &IssueKey, relationship: &str, target: &str) -> Result<Link, String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .add_link(key, relationship, target)
            .map_err(describe)
    }

    fn remove_link(&self, key: &IssueKey, link_id: &str) -> Result<(), String> {
        let client = self.client()?;
        TrackerWriter::new(&client, WriteAccess::allow())
            .remove_link(key, link_id)
            .map_err(describe)
    }

    fn execute_transition(&self, key: &IssueKey, transition_id: &str) -> Result<(), String> {
        let client = self.client()?;
        let writer = TrackerWriter::new(&client, WriteAccess::allow());
        ft_api::write::execute_transition(&writer, key, transition_id).map_err(describe)
    }
}

fn describe(error: ApiError) -> String {
    format!("{error}. {}", error.user_hint())
}

/// Запрос поиска задач доски: заголовок, описание, комментарии и ключ.
///
/// `Key:` Трекер сравнивает только с точным ключом, поэтому номер задачи сам
/// по себе («1362») так не находится — инструменту передают полный ключ.
fn search_query(board_id: u64, text: &str) -> String {
    format!(
        "Boards: {board_id} AND (Summary: \"{text}\" OR Description: \"{text}\" \
         OR Comment: \"{text}\" OR Key: \"{text}\")"
    )
}

/// Экранирует текст для языка запросов Трекера.
///
/// Кавычки и обратная косая черта ломают строку запроса, переводы строк в
/// запросе не допускаются.
fn escape_query(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' | '\r' | '\t' => escaped.push(' '),
            other => escaped.push(other),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_text_is_escaped() {
        assert_eq!(escape_query(r#"кавычка "тут""#), r#"кавычка \"тут\""#);
        assert_eq!(escape_query("строка\nвторая"), "строка вторая");
    }

    #[test]
    fn search_query_finds_the_key_too() {
        let query = search_query(63, "BACKEND-1362");

        assert_eq!(
            query,
            "Boards: 63 AND (Summary: \"BACKEND-1362\" OR Description: \"BACKEND-1362\" \
             OR Comment: \"BACKEND-1362\" OR Key: \"BACKEND-1362\")"
        );
    }

    #[test]
    fn list_requests_dates_needed_for_display() {
        // Без дат «изменена» в списке пустая, а сортировка бессмысленна.
        assert!(LIST_FIELDS.contains(&"updatedAt"));
        assert!(LIST_FIELDS.contains(&"createdAt"));
    }
}
