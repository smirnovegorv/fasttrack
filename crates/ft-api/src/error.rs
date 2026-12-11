//! Ошибки слоя API.

use std::time::Duration;

use ft_core::DomainError;
use thiserror::Error;

use crate::transport::TransportError;

/// Ошибка обращения к Трекеру.
///
/// Отдельные варианты для статусов, на которые интерфейс реагирует по-разному:
/// на 401 нужно показать вход, на 429 — подождать и повторить.
#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    Transport(#[from] TransportError),

    #[error("Трекер отклонил токен, нужно войти заново")]
    Unauthorized,

    #[error("нет доступа: {0}")]
    Forbidden(String),

    #[error("не найдено: {0}")]
    NotFound(String),

    #[error("превышен лимит запросов")]
    RateLimited { retry_after: Option<Duration> },

    #[error("Трекер отклонил запрос ({status}): {message}")]
    Rejected { status: u16, message: String },

    #[error("не удалось разобрать ответ Трекера: {source}")]
    Decode {
        #[source]
        source: serde_json::Error,
        /// Начало ответа — чтобы было видно, что именно пришло.
        body: String,
    },

    /// Загрузка прошла, но в ответе нет адреса файла: без него вложение
    /// нельзя ни показать, ни вставить в текст задачи.
    #[error("Трекер не вернул адрес загруженного файла")]
    AttachmentWithoutUrl,

    #[error(transparent)]
    Domain(#[from] DomainError),
}

impl ApiError {
    /// Стоит ли повторить запрос позже без участия пользователя.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) | Self::RateLimited { .. } => true,
            Self::Rejected { status, .. } => *status >= 500,
            _ => false,
        }
    }

    /// Короткое пояснение для интерфейса.
    pub fn user_hint(&self) -> &'static str {
        match self {
            Self::Transport(_) => "Проверьте подключение к сети",
            Self::Unauthorized => "Войдите в Трекер заново",
            Self::Forbidden(_) => "Проверьте доступ приложения к Трекеру и права в организации",
            Self::NotFound(_) => "Возможно, задача удалена",
            Self::RateLimited { .. } => "Подождите пару секунд и повторите",
            Self::Rejected { .. } => "Запрос отклонён Трекером",
            Self::Decode { .. } => "Ответ Трекера не удалось разобрать",
            Self::AttachmentWithoutUrl => "Повторите загрузку файла",
            Self::Domain(_) => "Проверьте введённые данные",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_are_retryable() {
        let error = ApiError::Rejected {
            status: 503,
            message: "перегружен".into(),
        };
        assert!(error.is_retryable());
    }

    #[test]
    fn client_errors_are_not_retryable() {
        let error = ApiError::Rejected {
            status: 422,
            message: "неверный запрос".into(),
        };
        assert!(!error.is_retryable());
        assert!(!ApiError::Unauthorized.is_retryable());
        assert!(!ApiError::NotFound("задача".into()).is_retryable());
    }

    #[test]
    fn rate_limit_and_network_are_retryable() {
        assert!(ApiError::RateLimited { retry_after: None }.is_retryable());
        assert!(ApiError::Transport(TransportError::Network("обрыв".into())).is_retryable());
    }

    #[test]
    fn every_error_has_a_hint() {
        assert!(!ApiError::Unauthorized.user_hint().is_empty());
    }
}
