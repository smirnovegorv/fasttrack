//! Ошибки предметной области.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("ключ задачи пустой")]
    EmptyIssueKey,

    #[error("ключ задачи должен быть вида QUEUE-123, получено: {0}")]
    MalformedIssueKey(String),
}
