//! Транспорт HTTP: тонкая граница между клиентом API и сетью.
//!
//! Клиент работает через трейт [`HttpTransport`], поэтому его можно
//! тестировать без сети: в тестах подставляется записывающая заглушка.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Patch,
    Delete,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// Класс запроса с точки зрения лимитов Трекера.
///
/// У поиска, подсчёта и массовых операций лимит строже: 5 запросов в секунду
/// против 10 у остальных методов. Картинки и вложения лежат на S3, а не на
/// API Трекера, поэтому их скачивание в лимит API не входит: иначе обложки
/// доски занимали бы очередь пользовательских запросов.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RequestClass {
    General,
    Search,
    Media,
}

#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub class: RequestClass,
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    /// Заголовки ответа: из них берётся `X-Total-Count` для постраничных списков.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Значение заголовка без учёта регистра.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("сетевая ошибка: {0}")]
    Network(String),

    #[error("некорректный адрес запроса: {0}")]
    BadUrl(String),
}

/// Выполняет HTTP-запрос. Реализации: настоящая сеть и тестовая заглушка.
pub trait HttpTransport: fmt::Debug + Send + Sync {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// Ограничитель частоты запросов.
///
/// Хранит для каждого класса момент, раньше которого следующий запрос
/// отправлять нельзя. Логика отделена от часов: время передаётся аргументом,
/// поэтому её можно проверить тестом без ожидания.
#[derive(Debug)]
pub struct RateLimiter {
    general: Duration,
    search: Duration,
    media: Duration,
    next_allowed: Mutex<HashMap<RequestClass, Instant>>,
}

impl RateLimiter {
    /// Лимиты Трекера: 10 запросов в секунду на общие методы, 5 — на поиск.
    /// Скачивание файлов с S3 не ограничиваем: это другой хост.
    pub fn tracker_defaults() -> Self {
        Self::new(Duration::from_millis(100), Duration::from_millis(200))
    }

    /// Лимитер без ограничений: полезен для локальных тестовых серверов.
    pub fn unlimited() -> Self {
        Self::new(Duration::ZERO, Duration::ZERO)
    }

    pub fn new(general: Duration, search: Duration) -> Self {
        Self {
            general,
            search,
            media: Duration::ZERO,
            next_allowed: Mutex::new(HashMap::new()),
        }
    }

    /// Сколько нужно подождать перед запросом этого класса.
    ///
    /// `None` — можно отправлять сразу.
    pub fn reserve(&self, class: RequestClass, now: Instant) -> Option<Duration> {
        let interval = match class {
            RequestClass::General => self.general,
            RequestClass::Search => self.search,
            RequestClass::Media => self.media,
        };

        let mut guard = self
            .next_allowed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let allowed_at = guard.get(&class).copied().unwrap_or(now);
        if allowed_at > now {
            let wait = allowed_at - now;
            guard.insert(class, allowed_at + interval);
            Some(wait)
        } else {
            guard.insert(class, now + interval);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limiter() -> RateLimiter {
        RateLimiter::new(Duration::from_millis(100), Duration::from_millis(200))
    }

    #[test]
    fn first_request_is_allowed_immediately() {
        let now = Instant::now();
        assert_eq!(limiter().reserve(RequestClass::General, now), None);
    }

    #[test]
    fn second_request_waits_for_the_interval() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::General, now);
        assert_eq!(
            limiter.reserve(RequestClass::General, now),
            Some(Duration::from_millis(100))
        );
    }

    #[test]
    fn waits_accumulate_for_burst() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::General, now);
        limiter.reserve(RequestClass::General, now);
        assert_eq!(
            limiter.reserve(RequestClass::General, now),
            Some(Duration::from_millis(200))
        );
    }

    #[test]
    fn classes_are_limited_independently() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::Search, now);
        assert_eq!(limiter.reserve(RequestClass::General, now), None);
    }

    #[test]
    fn search_has_stricter_interval() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::Search, now);
        assert_eq!(
            limiter.reserve(RequestClass::Search, now),
            Some(Duration::from_millis(200))
        );
    }

    #[test]
    fn long_pause_resets_the_queue() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::General, now);
        let later = now + Duration::from_secs(1);
        assert_eq!(limiter.reserve(RequestClass::General, later), None);
    }

    #[test]
    fn unlimited_limiter_never_waits() {
        let now = Instant::now();
        let limiter = RateLimiter::unlimited();
        assert_eq!(limiter.reserve(RequestClass::Search, now), None);
        assert_eq!(limiter.reserve(RequestClass::Search, now), None);
    }

    #[test]
    fn media_downloads_are_not_limited() {
        let now = Instant::now();
        let limiter = limiter();
        limiter.reserve(RequestClass::Media, now);
        assert_eq!(limiter.reserve(RequestClass::Media, now), None);
        // И не занимают слот общего класса.
        assert_eq!(limiter.reserve(RequestClass::General, now), None);
    }

    #[test]
    fn method_names_match_http() {
        assert_eq!(Method::Get.as_str(), "GET");
        assert_eq!(Method::Patch.as_str(), "PATCH");
    }
}
