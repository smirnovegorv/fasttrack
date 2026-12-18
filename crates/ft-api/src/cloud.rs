//! Yandex Cloud Organization Manager: облачные организации пользователя.
//!
//! Клиент получает уже готовый IAM-токен: его выдаёт браузерный вход через
//! `auth.yandex.cloud`. Здесь только запрос списка организаций с `Bearer`.
//! В отличие от Directory API Яндекс 360, идентификатор получается вида
//! `bpf…` — ровно тот, что нужен в заголовке `X-Cloud-Org-ID`.

use serde::Deserialize;
use url::Url;

use crate::credentials::{OrgKind, Token};
use crate::error::ApiError;
use crate::organizations::FoundOrganization;
use crate::transport::{HttpRequest, HttpTransport, Method, RequestClass};

/// Адрес Cloud Organization API.
const DEFAULT_BASE_URL: &str =
    "https://organization-manager.api.cloud.yandex.net/organization-manager/v1";

/// Размер страницы: больше 100 сервис не отдаёт.
const PAGE_SIZE: u32 = 100;

/// Защита от бесконечной пагинации.
const PAGE_LIMIT: usize = 10;

/// Сколько символов тела ошибки показывать в тексте.
const ERROR_BODY_LIMIT: usize = 300;

/// Клиент Cloud Organization API: только список организаций.
#[derive(Debug)]
pub struct CloudClient<T: HttpTransport> {
    transport: T,
    token: Token,
    base_url: String,
}

impl<T: HttpTransport> CloudClient<T> {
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

    /// Облачные организации пользователя: читаем все страницы подряд.
    pub fn organizations(&self) -> Result<Vec<FoundOrganization>, ApiError> {
        let mut found = Vec::new();
        let mut page_token: Option<String> = None;

        for _ in 0..PAGE_LIMIT {
            let mut query = vec![("pageSize".to_owned(), PAGE_SIZE.to_string())];
            if let Some(token) = &page_token {
                query.push(("pageToken".to_owned(), token.clone()));
            }

            let page: OrganizationsPage = self.decode(&self.send(&query)?)?;
            found.extend(page.organizations.into_iter().map(|organization| {
                let title = title_of(&organization);
                FoundOrganization {
                    id: organization.id,
                    title,
                    kind: OrgKind::Cloud,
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
        let joined = format!("{}/organizations", self.base_url.trim_end_matches('/'));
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
                format!("Bearer {}", self.token.expose()),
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

fn title_of(organization: &OrganizationDto) -> String {
    let title = organization.title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    let name = organization.name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    organization.id.clone()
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
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    name: String,
}

/// Достаёт текст ошибки: `{"code": 16, "message": …}`.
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

    fn client(transport: FakeTransport) -> CloudClient<FakeTransport> {
        CloudClient::new(transport, Token::new("iam-token"))
    }

    #[test]
    fn reads_organizations_and_sends_bearer_token() {
        let (transport, requests) = FakeTransport::with_bodies(&[r#"{"organizations":[
            {"id":"bpf1","title":"Облачная","name":"cloud"},
            {"id":"bpf2","name":"Только имя"}
        ]}"#]);
        let found = client(transport).organizations().expect("список разобран");

        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id, "bpf1");
        assert_eq!(found[0].title, "Облачная");
        assert_eq!(found[0].kind, OrgKind::Cloud);
        assert_eq!(found[1].title, "Только имя");

        let requests = requests.lock().expect("запросы");
        assert_eq!(requests.len(), 1);
        assert!(requests[0]
            .url
            .starts_with("https://organization-manager.api.cloud.yandex.net/organization-manager/v1/organizations"));
        assert!(requests[0].url.contains("pageSize=100"));
        assert_eq!(
            requests[0].headers,
            vec![("Authorization".to_owned(), "Bearer iam-token".to_owned())]
        );
    }

    #[test]
    fn follows_next_page_token() {
        let (transport, requests) = FakeTransport::with_bodies(&[
            r#"{"organizations":[{"id":"bpf1","title":"Первая"}],"nextPageToken":"next"}"#,
            r#"{"organizations":[{"id":"bpf2","title":"Вторая"}]}"#,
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
    fn missing_scope_is_reported_as_unauthorized() {
        let transport =
            FakeTransport::with_status(401, r#"{"code":16,"message":"UNAUTHENTICATED"}"#);
        assert!(matches!(
            client(transport)
                .organizations()
                .expect_err("токен не принят"),
            ApiError::Unauthorized
        ));
    }

    #[test]
    fn forbidden_keeps_server_message() {
        let transport = FakeTransport::with_status(403, r#"{"message":"Permission denied"}"#);
        let error = client(transport).organizations().expect_err("нет доступа");

        assert!(
            matches!(error, ApiError::Forbidden(ref message) if message == "Permission denied")
        );
    }
}
