//! Вход через OAuth 2.0.
//!
//! Два способа получить токен:
//!
//! 1. **Через браузер** — основной. Приложение открывает страницу согласия,
//!    Яндекс возвращает браузер на локальный адрес `127.0.0.1`, приложение
//!    забирает код и меняет его на токен. Секрет клиента не нужен: вместо него
//!    PKCE (RFC 7636).
//! 2. **Через страницу с токеном** — резервный. Пользователь копирует токен
//!    со страницы Яндекса и вставляет в приложение. Нужен там, где браузер
//!    открыть нельзя или где не разрешён локальный редирект.

mod loopback;
mod oauth;
mod pkce;

pub use loopback::{Callback, LoopbackServer, Verdict, CALLBACK_PATH, DEFAULT_PORTS};
pub use oauth::{AccessToken, OauthClient, OauthConfig, VERIFICATION_REDIRECT};
pub use pkce::PkceCode;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("не удалось занять локальный порт для входа: {0}")]
    Bind(String),

    #[error("браузер не вернулся за {} секунд", .0.as_secs())]
    Timeout(std::time::Duration),

    #[error("ответ браузера не содержит код: {0}")]
    BadCallback(String),

    #[error("доступ не выдан: {0}")]
    Denied(String),

    #[error("не удалось обменять код на токен: {0}")]
    TokenExchange(String),

    #[error("Трекер не принял токен: {0}")]
    BadToken(String),

    #[error(transparent)]
    Transport(#[from] crate::transport::TransportError),
}
