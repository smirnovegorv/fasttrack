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
pub use oauth::{
    AccessToken, OauthClient, OauthConfig, VERIFICATION_REDIRECT, YANDEX_CLOUD_CLIENT_ID,
    YANDEX_CLOUD_REDIRECT,
};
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

    #[error("вход отменён")]
    Cancelled,

    #[error(transparent)]
    Transport(#[from] crate::transport::TransportError),
}

/// Случайная строка для параметра `state`: связывает ответ браузера с начатым
/// входом и не даёт подменить код.
pub fn random_state() -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use rand::RngCore;

    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Страница, на которой Яндекс показывает готовый токен.
///
/// Нужна, когда у OAuth-приложения нельзя указать локальный адрес возврата:
/// пользователь копирует токен со страницы и вставляет в приложение.
pub fn token_page_url(client_id: &str) -> String {
    format!(
        "https://oauth.yandex.ru/authorize?response_type=token&client_id={client_id}&redirect_uri={}",
        oauth::VERIFICATION_REDIRECT
    )
}

/// Полный вход через браузер: локальный сервер, страница согласия, обмен кода
/// на токен.
///
/// `open` получает готовый адрес страницы согласия — приложение открывает его
/// системным браузером, а тест подставляет свой обработчик и сам отвечает по
/// локальному адресу. `cancelled` позволяет прервать ожидание и сразу
/// освободить порт.
pub fn login_via_browser<T: crate::transport::HttpTransport>(
    client: &OauthClient<T>,
    redirect: Option<&str>,
    timeout: std::time::Duration,
    cancelled: &std::sync::atomic::AtomicBool,
    open: impl FnOnce(&str),
) -> Result<AccessToken, AuthError> {
    let server = match redirect {
        Some(redirect) => LoopbackServer::bind_to(redirect)?,
        None => LoopbackServer::bind(&DEFAULT_PORTS)?,
    };
    let redirect_uri = server.redirect_uri().to_owned();
    let pkce = PkceCode::generate();
    let state = random_state();

    let url = client.authorize_url(&redirect_uri, &state, pkce.challenge());
    open(&url);

    let code = server.wait_for_code_with(&state, timeout, cancelled)?;
    client.exchange_code(&code, pkce.verifier(), &redirect_uri)
}
