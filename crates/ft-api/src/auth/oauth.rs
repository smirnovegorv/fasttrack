//! Адрес страницы согласия и обмен кода на токен.

use std::time::Duration;

use serde::Deserialize;
use url::form_urlencoded::Serializer;

use crate::auth::AuthError;
use crate::credentials::Token;
use crate::transport::{HttpRequest, HttpTransport, Method, RequestClass};

pub const YANDEX_AUTHORIZE: &str = "https://oauth.yandex.ru/authorize";
pub const YANDEX_TOKEN: &str = "https://oauth.yandex.ru/token";
pub const YANDEX_CLOUD_AUTHORIZE: &str = "https://auth.yandex.cloud/oauth/authorize";
pub const YANDEX_CLOUD_TOKEN: &str = "https://auth.yandex.cloud/oauth/token";
/// Публичный клиент Yandex Cloud CLI: так `yc init` получает IAM-токен.
pub const YANDEX_CLOUD_CLIENT_ID: &str = "yc.oauth.public-sdk";
/// Адрес возврата, который Yandex Cloud CLI указывает при входе.
pub const YANDEX_CLOUD_REDIRECT: &str = "http://127.0.0.1:42121/auth/callback";

/// Адрес, на который Яндекс возвращает пользователя, показывая токен
/// для ручного входа.
pub const VERIFICATION_REDIRECT: &str = "https://oauth.yandex.ru/verification_code";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OauthConfig {
    pub client_id: String,
    pub authorize_url: String,
    pub token_url: String,
    /// Права, которые запрашиваются у OAuth-сервера. `None` — права,
    /// указанные при регистрации приложения.
    pub scope: Option<String>,
}

impl OauthConfig {
    /// Настройки приложения Яндекса с адресами по умолчанию.
    pub fn yandex(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            authorize_url: YANDEX_AUTHORIZE.to_owned(),
            token_url: YANDEX_TOKEN.to_owned(),
            scope: None,
        }
    }

    /// Настройки входа в Yandex Cloud через тот же OAuth-сервер, который
    /// использует `yc init`. Access token такого входа — IAM-токен.
    pub fn yandex_cloud() -> Self {
        Self {
            client_id: YANDEX_CLOUD_CLIENT_ID.to_owned(),
            authorize_url: YANDEX_CLOUD_AUTHORIZE.to_owned(),
            token_url: YANDEX_CLOUD_TOKEN.to_owned(),
            scope: Some("openid".to_owned()),
        }
    }
}

/// Полученный токен и срок его жизни, если сервер его сообщил.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessToken {
    pub token: Token,
    pub expires_in: Option<Duration>,
}

#[derive(Debug)]
pub struct OauthClient<T: HttpTransport> {
    transport: T,
    config: OauthConfig,
}

impl<T: HttpTransport> OauthClient<T> {
    pub fn new(transport: T, config: OauthConfig) -> Self {
        Self { transport, config }
    }

    pub fn config(&self) -> &OauthConfig {
        &self.config
    }

    /// Адрес страницы согласия для входа через браузер.
    ///
    /// `state` и `challenge` подставляет вызывающая сторона: первый защищает
    /// от подмены ответа, второй — от перехвата кода (PKCE).
    pub fn authorize_url(&self, redirect_uri: &str, state: &str, challenge: &str) -> String {
        let mut serializer = Serializer::new(String::new());
        serializer
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("state", state)
            .append_pair("code_challenge", challenge)
            .append_pair("code_challenge_method", "S256");
        if let Some(scope) = &self.config.scope {
            serializer.append_pair("scope", scope);
        }
        let query = serializer.finish();

        format!("{}?{query}", self.config.authorize_url)
    }

    /// Адрес страницы, где Яндекс показывает готовый токен.
    ///
    /// Резервный способ входа: пользователь копирует токен и вставляет его
    /// в приложение. Полезно, когда браузер открыть нельзя.
    pub fn token_page_url(&self) -> String {
        let mut serializer = Serializer::new(String::new());
        serializer
            .append_pair("response_type", "token")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("redirect_uri", VERIFICATION_REDIRECT);
        if let Some(scope) = &self.config.scope {
            serializer.append_pair("scope", scope);
        }
        let query = serializer.finish();

        format!("{}?{query}", self.config.authorize_url)
    }

    /// Меняет код авторизации на токен.
    pub fn exchange_code(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<AccessToken, AuthError> {
        let body = Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("client_id", &self.config.client_id)
            .append_pair("code", code)
            .append_pair("code_verifier", verifier)
            .append_pair("redirect_uri", redirect_uri)
            .finish();

        let response = self.transport.execute(HttpRequest {
            method: Method::Post,
            url: self.config.token_url.clone(),
            headers: vec![
                (
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned(),
                ),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body: Some(body.into_bytes()),
            class: RequestClass::General,
        })?;

        if !(200..300).contains(&response.status) {
            return Err(AuthError::TokenExchange(format!(
                "статус {}, тело: {}",
                response.status,
                String::from_utf8_lossy(&response.body)
            )));
        }

        let dto: TokenResponseDto = serde_json::from_slice(&response.body)
            .map_err(|error| AuthError::TokenExchange(format!("ответ не разобран: {error}")))?;

        if let Some(error) = dto.error {
            let description = dto.error_description.unwrap_or_default();
            return Err(AuthError::TokenExchange(format!("{error}: {description}")));
        }

        match dto.access_token {
            Some(token) if !token.is_empty() => Ok(AccessToken {
                token: Token::new(token),
                expires_in: dto.expires_in.map(Duration::from_secs),
            }),
            _ => Err(AuthError::TokenExchange(
                "ответ не содержит access_token".to_owned(),
            )),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct TokenResponseDto {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::transport::{HttpResponse, TransportError};

    #[derive(Debug, Clone)]
    struct FakeTransport {
        status: u16,
        body: String,
        sent: Arc<Mutex<Vec<HttpRequest>>>,
    }

    impl FakeTransport {
        fn new(status: u16, body: &str) -> Self {
            Self {
                status,
                body: body.to_owned(),
                sent: Arc::default(),
            }
        }

        fn last(&self) -> HttpRequest {
            self.sent
                .lock()
                .expect("журнал не отравлен")
                .last()
                .cloned()
                .expect("запрос был")
        }
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.sent.lock().expect("журнал не отравлен").push(request);
            Ok(HttpResponse {
                status: self.status,
                headers: Vec::new(),
                body: self.body.clone().into_bytes(),
            })
        }
    }

    fn client(transport: FakeTransport) -> OauthClient<FakeTransport> {
        OauthClient::new(transport, OauthConfig::yandex("client-123"))
    }

    fn params(url: &str) -> Vec<(String, String)> {
        url::Url::parse(url)
            .expect("адрес корректен")
            .query_pairs()
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect()
    }

    #[test]
    fn authorize_url_has_pkce_and_redirect() {
        let url = client(FakeTransport::new(200, "{}")).authorize_url(
            "http://127.0.0.1:21332/callback",
            "state-1",
            "challenge-1",
        );
        let pairs = params(&url);

        assert!(url.starts_with(YANDEX_AUTHORIZE));
        assert!(pairs.contains(&("response_type".into(), "code".into())));
        assert!(pairs.contains(&("client_id".into(), "client-123".into())));
        assert!(pairs.contains(&(
            "redirect_uri".into(),
            "http://127.0.0.1:21332/callback".into()
        )));
        assert!(pairs.contains(&("state".into(), "state-1".into())));
        assert!(pairs.contains(&("code_challenge".into(), "challenge-1".into())));
        assert!(pairs.contains(&("code_challenge_method".into(), "S256".into())));
    }

    #[test]
    fn token_page_uses_implicit_flow() {
        let url = client(FakeTransport::new(200, "{}")).token_page_url();
        let pairs = params(&url);

        assert!(pairs.contains(&("response_type".into(), "token".into())));
        assert!(pairs.contains(&("client_id".into(), "client-123".into())));
        assert!(pairs.contains(&("redirect_uri".into(), VERIFICATION_REDIRECT.into())));
    }

    #[test]
    fn yandex_cloud_authorize_asks_for_openid() {
        let client = OauthClient::new(FakeTransport::new(200, "{}"), OauthConfig::yandex_cloud());
        let url = client.authorize_url(
            "http://127.0.0.1:42121/auth/callback",
            "state-1",
            "challenge-1",
        );
        let pairs = params(&url);

        assert!(url.starts_with(YANDEX_CLOUD_AUTHORIZE));
        assert!(pairs.contains(&("client_id".into(), YANDEX_CLOUD_CLIENT_ID.into())));
        assert!(pairs.contains(&("scope".into(), "openid".into())));
        assert!(pairs.contains(&(
            "redirect_uri".into(),
            "http://127.0.0.1:42121/auth/callback".into()
        )));
    }

    #[test]
    fn yandex_cloud_exchanges_code_at_cloud_endpoint() {
        let transport = FakeTransport::new(200, r#"{"access_token":"iam-1","expires_in":43200}"#);
        let probe = transport.clone();
        let token = OauthClient::new(transport, OauthConfig::yandex_cloud())
            .exchange_code(
                "code-1",
                "verifier-1",
                "http://127.0.0.1:42121/auth/callback",
            )
            .expect("IAM-токен получен");

        assert_eq!(token.token.expose(), "iam-1");
        assert_eq!(token.expires_in, Some(Duration::from_secs(43200)));
        assert_eq!(probe.last().url, YANDEX_CLOUD_TOKEN);
    }

    #[test]
    fn exchange_sends_form_and_returns_token() {
        let transport = FakeTransport::new(200, r#"{"access_token":"tok-1","expires_in":3600}"#);
        let probe = transport.clone();
        let token = client(transport)
            .exchange_code("code-1", "verifier-1", "http://127.0.0.1:21332/callback")
            .expect("токен получен");

        assert_eq!(token.token.expose(), "tok-1");
        assert_eq!(token.expires_in, Some(Duration::from_secs(3600)));

        let request = probe.last();
        assert_eq!(request.method.as_str(), "POST");
        assert_eq!(request.url, YANDEX_TOKEN);
        assert!(request.headers.contains(&(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into()
        )));

        let body = String::from_utf8(request.body.expect("тело есть")).expect("тело — utf-8");
        assert!(body.contains("grant_type=authorization_code"));
        assert!(body.contains("client_id=client-123"));
        assert!(body.contains("code=code-1"));
        assert!(body.contains("code_verifier=verifier-1"));
    }

    #[test]
    fn exchange_reports_oauth_error() {
        let transport = FakeTransport::new(
            200,
            r#"{"error":"invalid_grant","error_description":"code expired"}"#,
        );
        let error = client(transport)
            .exchange_code("code-1", "verifier-1", "http://127.0.0.1:21332/callback")
            .expect_err("должна быть ошибка");

        match error {
            AuthError::TokenExchange(message) => assert!(message.contains("invalid_grant")),
            other => panic!("ожидали TokenExchange, получили {other:?}"),
        }
    }

    #[test]
    fn exchange_reports_http_error() {
        let transport = FakeTransport::new(400, "Bad Request");
        let error = client(transport)
            .exchange_code("code-1", "verifier-1", "http://127.0.0.1:21332/callback")
            .expect_err("должна быть ошибка");

        assert!(matches!(error, AuthError::TokenExchange(_)));
    }

    #[test]
    fn exchange_requires_access_token() {
        let transport = FakeTransport::new(200, r#"{"token_type":"bearer"}"#);
        let error = client(transport)
            .exchange_code("code-1", "verifier-1", "http://127.0.0.1:21332/callback")
            .expect_err("должна быть ошибка");

        assert!(matches!(error, AuthError::TokenExchange(_)));
    }

    #[test]
    fn access_token_is_not_printed() {
        let transport = FakeTransport::new(200, r#"{"access_token":"секрет"}"#);
        let token = client(transport)
            .exchange_code("c", "v", "http://127.0.0.1/callback")
            .expect("токен получен");
        assert!(!format!("{token:?}").contains("секрет"));
    }
}
