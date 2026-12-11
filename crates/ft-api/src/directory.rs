//! Яндекс 360 Directory API: организации пользователя.
//!
//! Трекер не отдаёт список организаций (`/v3/organizations` — 404), он
//! приходит из Directory API. Метод возвращает организации Яндекс 360;
//! организации Yandex Cloud (`bpf…`) в нём не появляются — их добавляют по
//! идентификатору вручную.
//!
//! Нужен доступ `directory:read_organization`; без него ответ — 403, и
//! приложение остаётся при ручном вводе.

use serde::Deserialize;
use url::Url;

use crate::credentials::Token;
use crate::error::ApiError;
use crate::transport::{HttpRequest, HttpTransport, Method, RequestClass};

/// Адрес Directory API Яндекс 360.
const DEFAULT_BASE_URL: &str = "https://api360.yandex.net/directory/v1";

/// Размер страницы: больше 100 сервис не отдаёт.
const PAGE_SIZE: u32 = 100;

/// Сколько страниц читаем: организаций у человека заведомо меньше.
const PAGE_LIMIT: usize = 10;

/// Сколько символов тела ошибки показывать в тексте.
const ERROR_BODY_LIMIT: usize = 300;

/// Организация Яндекс 360 из справочника.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryOrganization {
    /// Числовой идентификатор организации — он же заголовок `X-Org-ID`.
    pub id: String,
    /// Название организации для списка выбора.
    pub title: String,
}

/// Клиент Directory API: только список организаций.
#[derive(Debug)]
pub struct DirectoryClient<T: HttpTransport> {
    transport: T,
    token: Token,
    base_url: String,
}

impl<T: HttpTransport> DirectoryClient<T> {
    pub const DEFAULT_BASE_URL: &'static str = DEFAULT_BASE_URL;

    pub fn new(transport: T, token: Token) -> Self {
        Self {
            transport,
            token,
            base_url: Self::DEFAULT_BASE_URL.to_owned(),
        }
    }

    /// Клиент с другим адресом: нужен тестам и локальным стендам.
    pub fn with_base_url(transport: T, token: Token, base_url: impl Into<String>) -> Self {
        Self {
            transport,
            token,
            base_url: base_url.into(),
        }
    }

    /// Организации пользователя: читаем все страницы подряд.
    pub fn organizations(&self) -> Result<Vec<DirectoryOrganization>, ApiError> {
        let mut found = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..PAGE_LIMIT {
            let mut query = vec![("pageSize".to_owned(), PAGE_SIZE.to_string())];
            if let Some(token) = &page_token {
                query.push(("pageToken".to_owned(), token.clone()));
            }

            let page: OrganizationsPage = self.decode(&self.send(&query)?)?;
            found.extend(page.organizations.into_iter().map(|organization| {
                DirectoryOrganization {
                    id: organization.id.to_string(),
                    title: organization.name,
                }
            }));

            page_token = page.next_page_token.filter(|token| !token.is_empty());
            if page_token.is_none() {
                break;
            }
        }

        Ok(found)
    }

    fn send(&self, query: &[(String, String)]) -> Result<Vec<u8>, ApiError> {
        let joined = format!("{}/org", self.base_url.trim_end_matches('/'));
        let mut url = Url::parse(&joined).map_err(|error| {
            crate::transport::TransportError::BadUrl(format!("{joined}: {error}"))
        })?;

        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(
                query
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.as_str())),
            );
        }

        let response = self.transport.execute(HttpRequest {
            method: Method::Get,
            url: url.into(),
            headers: vec![(
                "Authorization".to_owned(),
                format!("OAuth {}", self.token.expose()),
            )],
            body: None,
            class: RequestClass::General,
        })?;

        match response.status {
            200..=299 => Ok(response.body),
            401 => Err(ApiError::Unauthorized),
            403 => Err(ApiError::Forbidden(describe_error(&response.body))),
            404 => Err(ApiError::NotFound(describe_error(&response.body))),
            429 => Err(ApiError::RateLimited { retry_after: None }),
            status => Err(ApiError::Rejected {
                status,
                message: describe_error(&response.body),
            }),
        }
    }

    fn decode<R: serde::de::DeserializeOwned>(&self, body: &[u8]) -> Result<R, ApiError> {
        serde_json::from_slice(body).map_err(|source| ApiError::Decode {
            source,
            body: truncate(&String::from_utf8_lossy(body)),
        })
    }
}

#[derive(Debug, Deserialize)]
struct OrganizationsPage {
    #[serde(default)]
    organizations: Vec<OrganizationDto>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OrganizationDto {
    id: u64,
    #[serde(default)]
    name: String,
}

/// Достаёт текст ошибки из ответа Directory API: `{"code": 403, "message": …}`.
fn describe_error(body: &[u8]) -> String {
    #[derive(Deserialize)]
    struct ErrorDto {
        message: Option<String>,
    }

    serde_json::from_slice::<ErrorDto>(body)
        .ok()
        .and_then(|dto| dto.message)
        .unwrap_or_else(|| truncate(&String::from_utf8_lossy(body)))
}

fn truncate(text: &str) -> String {
    let mut result: String = text.chars().take(ERROR_BODY_LIMIT).collect();
    if text.chars().count() > ERROR_BODY_LIMIT {
        result.push('…');
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::transport::{HttpResponse, TransportError};

    #[derive(Clone, Debug, Default)]
    struct FakeTransport {
        responses: Arc<Mutex<Vec<HttpResponse>>>,
        requests: Arc<Mutex<Vec<HttpRequest>>>,
    }

    impl FakeTransport {
        fn with_bodies(bodies: &[&str]) -> (Self, Arc<Mutex<Vec<HttpRequest>>>) {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let transport = Self {
                responses: Arc::new(Mutex::new(
                    bodies
                        .iter()
                        .map(|body| HttpResponse {
                            status: 200,
                            headers: Vec::new(),
                            body: body.as_bytes().to_vec(),
                        })
                        .collect(),
                )),
                requests: Arc::clone(&requests),
            };
            (transport, requests)
        }

        fn with_status(status: u16, body: &str) -> Self {
            Self {
                responses: Arc::new(Mutex::new(vec![HttpResponse {
                    status,
                    headers: Vec::new(),
                    body: body.as_bytes().to_vec(),
                }])),
                requests: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl HttpTransport for FakeTransport {
        fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.requests
                .lock()
                .expect("очередь запросов")
                .push(request);
            Ok(self.responses.lock().expect("очередь ответов").remove(0))
        }
    }

    fn client(transport: FakeTransport) -> DirectoryClient<FakeTransport> {
        DirectoryClient::new(transport, Token::new("test-token"))
    }

    #[test]
    fn reads_organizations_and_sends_the_token() {
        let (transport, requests) =
            FakeTransport::with_bodies(&[r#"{"organizations":[{"id":7730273,"name":"Urban-ITMO"},
                {"id":7810826,"name":"Urban.ITMO"}]}"#]);
        let found = client(transport).organizations().expect("список разобран");

        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "7730273");
        assert_eq!(found[0].title, "Urban-ITMO");
        assert_eq!(found[1].title, "Urban.ITMO");

        let requests = requests.lock().expect("запросы");
        assert_eq!(requests.len(), 1);
        assert!(requests[0]
            .url
            .starts_with("https://api360.yandex.net/directory/v1/org"));
        assert!(requests[0].url.contains("pageSize=100"));
        assert_eq!(
            requests[0].headers,
            vec![("Authorization".to_owned(), "OAuth test-token".to_owned())]
        );
    }

    #[test]
    fn follows_next_page_token() {
        let (transport, requests) = FakeTransport::with_bodies(&[
            r#"{"organizations":[{"id":1,"name":"Первая"}],"nextPageToken":"next"}"#,
            r#"{"organizations":[{"id":2,"name":"Вторая"}]}"#,
        ]);
        let found = client(transport).organizations().expect("обе страницы");

        assert_eq!(
            found
                .iter()
                .map(|org| org.title.as_str())
                .collect::<Vec<_>>(),
            ["Первая", "Вторая"]
        );
        let requests = requests.lock().expect("запросы");
        assert_eq!(requests.len(), 2);
        assert!(requests[1].url.contains("pageToken=next"));
    }

    #[test]
    fn missing_scope_is_reported_as_forbidden() {
        let transport =
            FakeTransport::with_status(403, r#"{"code":403,"message":"Permission denied"}"#);
        let error = client(transport)
            .organizations()
            .expect_err("без права список не отдаётся");

        assert!(
            matches!(error, ApiError::Forbidden(ref message) if message == "Permission denied")
        );
    }

    #[test]
    fn expired_token_asks_to_log_in_again() {
        let transport = FakeTransport::with_status(401, r#"{"code":401,"message":"Unauthorized"}"#);
        assert!(matches!(
            client(transport)
                .organizations()
                .expect_err("токен не принят"),
            ApiError::Unauthorized
        ));
    }
}
