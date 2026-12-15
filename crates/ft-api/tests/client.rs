//! Интеграционные тесты клиента API.
//!
//! Сеть не используется: вместо неё заглушка [`FakeTransport`], которая
//! возвращает фикстуры из `tests/fixtures` и запоминает отправленные запросы.

use std::sync::{Arc, Mutex};

use ft_api::{
    ApiError, Credentials, HttpRequest, HttpResponse, HttpTransport, IssueQuery, Organization,
    Token, TrackerClient, TransportError,
};
use ft_core::{Cover, IssueKey};

#[derive(Debug, Clone)]
struct FakeTransport {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    sent: Arc<Mutex<Vec<HttpRequest>>>,
}

impl FakeTransport {
    fn ok(name: &str) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: fixture(name),
            sent: Arc::default(),
        }
    }

    fn error(status: u16, name: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: fixture(name),
            sent: Arc::default(),
        }
    }

    fn raw(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            sent: Arc::default(),
        }
    }

    /// Добавляет заголовки ответа: так проверяется `X-Total-Count`.
    fn with_headers(mut self, headers: &[(&str, &str)]) -> Self {
        self.headers = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        self
    }

    fn last_request(&self) -> HttpRequest {
        self.sent
            .lock()
            .expect("журнал запросов не отравлен")
            .last()
            .cloned()
            .expect("запрос должен был уйти")
    }
}

impl HttpTransport for FakeTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.sent
            .lock()
            .expect("журнал запросов не отравлен")
            .push(request);
        Ok(HttpResponse {
            status: self.status,
            headers: self.headers.clone(),
            body: self.body.clone().into_bytes(),
        })
    }
}

fn fixture(name: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_owned() + name;
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("фикстура {path}: {error}"))
}

fn cloud_client(transport: FakeTransport) -> TrackerClient<FakeTransport> {
    let credentials = Credentials::new(
        Token::new("secret-token"),
        Organization::cloud("bpf0000000000000000"),
    );
    TrackerClient::with_base_url(transport, credentials, "https://api.tracker.yandex.net/v3")
}

fn issue_key() -> IssueKey {
    IssueKey::parse("TEAM-42").expect("ключ корректен")
}

// --- авторизация и заголовки ------------------------------------------------

#[test]
fn sends_oauth_token_and_cloud_org_header() {
    let transport = FakeTransport::ok("myself.json");
    let probe = transport.clone();
    cloud_client(transport).myself().expect("ответ разбирается");

    let request = probe.last_request();
    let headers: Vec<(String, String)> = request.headers;

    assert!(headers.contains(&("Authorization".into(), "OAuth secret-token".into())));
    assert!(headers.contains(&("X-Cloud-Org-ID".into(), "bpf0000000000000000".into())));
}

#[test]
fn uses_plain_org_header_for_yandex_360() {
    let transport = FakeTransport::ok("myself.json");
    let probe = transport.clone();
    let credentials = Credentials::new(Token::new("t"), Organization::yandex360("1234567"));
    let client =
        TrackerClient::with_base_url(transport, credentials, "https://api.tracker.yandex.net/v3");

    client.myself().expect("ответ разбирается");

    let headers = probe.last_request().headers;
    assert!(headers.contains(&("X-Org-ID".into(), "1234567".into())));
}

#[test]
fn token_is_never_printed_in_debug() {
    let transport = FakeTransport::ok("myself.json");
    let client = cloud_client(transport);
    assert!(!format!("{client:?}").contains("secret-token"));
}

#[test]
fn reads_own_avatar_from_passport() {
    let transport = FakeTransport::raw(
        200,
        r#"{"id":"536055922","default_avatar_id":"37154/kOXH-1","is_avatar_empty":false}"#,
    );
    let probe = transport.clone();

    let avatar = cloud_client(transport)
        .my_avatar_url()
        .expect("ответ Passport разбирается")
        .expect("аватарка есть");

    assert_eq!(
        avatar,
        "https://avatars.yandex.net/get-yapic/37154/kOXH-1/islands-200"
    );
    let request = probe.last_request();
    assert!(request.url.starts_with("https://login.yandex.ru/info"));
    assert!(request
        .headers
        .contains(&("Authorization".into(), "OAuth secret-token".into())));
}

#[test]
fn empty_avatar_is_none() {
    let transport = FakeTransport::raw(
        200,
        r#"{"default_avatar_id":"0/0-0","is_avatar_empty":true}"#,
    );
    assert_eq!(
        cloud_client(transport)
            .my_avatar_url()
            .expect("ответ разбирается"),
        None
    );
}

#[test]
fn public_download_does_not_send_the_token() {
    let transport = FakeTransport::raw(200, "image-bytes");
    let probe = transport.clone();

    let bytes = cloud_client(transport)
        .download_public("https://avatars.yandex.net/get-yapic/1/islands-200")
        .expect("картинка скачалась");

    assert_eq!(bytes, b"image-bytes");
    let request = probe.last_request();
    assert!(
        request
            .headers
            .iter()
            .all(|(name, _)| name != "Authorization"),
        "токен Трекера на публичный хост не отправляется"
    );
}

// --- чтение -----------------------------------------------------------------

#[test]
fn myself_returns_user() {
    let user = cloud_client(FakeTransport::ok("myself.json"))
        .myself()
        .expect("ответ разбирается");

    assert_eq!(user.display, "Иван Петров");
    assert_eq!(user.login.as_deref(), Some("ivan.petrov"));
    assert_eq!(user.initials(), "ИП");
}

#[test]
fn myself_requests_correct_path() {
    let transport = FakeTransport::ok("myself.json");
    let probe = transport.clone();
    cloud_client(transport).myself().expect("ответ разбирается");

    let request = probe.last_request();
    assert_eq!(request.method.as_str(), "GET");
    assert_eq!(request.url, "https://api.tracker.yandex.net/v3/myself");
}

#[test]
fn boards_are_parsed_and_page_size_is_requested() {
    let transport = FakeTransport::ok("boards.json");
    let probe = transport.clone();
    let boards = cloud_client(transport).boards().expect("ответ разбирается");

    assert_eq!(boards.len(), 2);
    assert_eq!(boards[0].name, "Desktop");
    assert_eq!(boards[1].id, 63);
    assert!(boards[1].use_ranking);
    // Колонки приходят отдельным запросом.
    assert!(boards[0].columns.is_empty());

    assert!(probe.last_request().url.contains("perPage=100"));
}

#[test]
fn board_columns_contain_statuses() {
    let boards = cloud_client(FakeTransport::ok("board_columns.json"))
        .board_columns(2)
        .expect("ответ разбирается");

    assert_eq!(boards.len(), 3);
    assert_eq!(boards[1].name, "В работе");
    assert_eq!(boards[1].statuses.len(), 2);
    assert_eq!(boards[1].statuses[0].key, "inProgress");
    assert_eq!(boards[1].statuses[1].key, "blocked");
}

#[test]
fn queues_are_parsed_from_the_queue_list() {
    let transport = FakeTransport::ok("queues.json");
    let probe = transport.clone();
    let queues = cloud_client(transport).queues().expect("ответ разбирается");

    assert_eq!(queues.len(), 2);
    assert_eq!(queues[0].key, "ARCHGAN");
    assert_eq!(queues[0].display, "Генератор озеленения");
    assert_eq!(queues[1].key, "BACKEND");

    let request = probe.last_request();
    assert_eq!(request.method.as_str(), "GET");
    assert!(
        request
            .url
            .starts_with("https://api.tracker.yandex.net/v3/queues?"),
        "{}",
        request.url
    );
    assert!(request.url.contains("perPage=100"));
    assert!(request.url.contains("page=1"));
}

#[test]
fn queues_with_types_request_expansion_and_carry_allowed_types() {
    let transport = FakeTransport::ok("queues.json");
    let probe = transport.clone();
    let queues = cloud_client(transport)
        .queues_with_types()
        .expect("ответ разбирается");

    assert_eq!(queues.len(), 2);
    assert_eq!(queues[0].key, "ARCHGAN");
    assert_eq!(queues[0].issue_types.len(), 2);
    assert_eq!(queues[0].issue_types[0].key, "task");
    assert_eq!(queues[1].key, "BACKEND");
    assert_eq!(queues[1].issue_types.len(), 1);

    let request = probe.last_request();
    assert!(
        request.url.contains("expand=types"),
        "без expand API не вернёт типы очереди: {}",
        request.url
    );
}

#[test]
fn link_types_carry_names_from_both_sides() {
    let transport = FakeTransport::ok("linktypes.json");
    let probe = transport.clone();
    let types = cloud_client(transport)
        .link_types()
        .expect("ответ разбирается");

    assert_eq!(types.len(), 3);
    assert_eq!(types[1].key, "dependsOn");
    assert_eq!(types[1].inward, "Зависит от");
    assert_eq!(types[1].outward, "От неё зависит");
    assert_eq!(types[1].title(), "Зависит от");

    assert_eq!(
        probe.last_request().url,
        "https://api.tracker.yandex.net/v3/linktypes"
    );
}

#[test]
fn search_passes_projection_in_query_string_and_text_in_body() {
    let transport = FakeTransport::ok("issues_search.json");
    let probe = transport.clone();
    let query = IssueQuery::new("Assignee: me()")
        .per_page(50)
        .fields(["key", "summary", "status"]);

    cloud_client(transport)
        .search(&query)
        .expect("ответ разбирается");

    let request = probe.last_request();
    assert_eq!(request.method.as_str(), "POST");

    let url = url::Url::parse(&request.url).expect("адрес корректен");
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();

    assert!(pairs.contains(&("perPage".into(), "50".into())));
    assert!(pairs.contains(&("fields".into(), "key,summary,status".into())));

    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "query": "Assignee: me()" }));
    assert!(body.get("fields").is_none(), "проекция в теле игнорируется");
}

#[test]
fn search_page_reads_total_count_header() {
    let transport =
        FakeTransport::ok("issues_search.json").with_headers(&[("X-Total-Count", "199")]);
    let page = cloud_client(transport)
        .search_page(&IssueQuery::new("Boards: 63"))
        .expect("ответ разбирается");

    assert_eq!(page.issues.len(), 2);
    assert_eq!(page.total, Some(199));
}

#[test]
fn search_page_without_total_keeps_none() {
    let page = cloud_client(FakeTransport::ok("issues_search.json"))
        .search_page(&IssueQuery::new("Boards: 63"))
        .expect("ответ разбирается");

    assert_eq!(page.total, None);
}

#[test]
fn search_parses_issues() {
    let issues = cloud_client(FakeTransport::ok("issues_search.json"))
        .search(&IssueQuery::new("Assignee: me()"))
        .expect("ответ разбирается");

    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].key.as_str(), "TEAM-42");
    assert_eq!(issues[0].status.key, "inProgress");
    assert_eq!(
        issues[0]
            .assignee
            .as_ref()
            .map(|user| user.display.as_str()),
        Some("Анна Сидорова")
    );
    assert!(issues[1].assignee.is_none());
}

#[test]
fn issue_parses_dates_boards_and_comment_counters() {
    let issue = cloud_client(FakeTransport::ok("issue.json"))
        .issue(&issue_key())
        .expect("ответ разбирается");

    assert_eq!(issue.summary, "Проверить расчёт выемки на больших участках");
    assert_eq!(issue.status.key, "inProgress");
    assert_eq!(
        issue.priority.as_ref().map(|p| p.key.clone()),
        Some("normal".to_string())
    );
    assert_eq!(
        issue.issue_type.as_ref().map(|t| t.key.clone()),
        Some("task".to_string())
    );
    assert_eq!(
        issue.queue.as_ref().map(|q| q.key.clone()),
        Some("TEAM".to_string())
    );
    assert_eq!(issue.board_ids, vec![2]);
    assert_eq!(issue.comments_count, 3);
    assert!(issue.favorite);
    assert!(issue.created_at.is_some());
    assert!(issue.updated_at.is_some());
    assert_eq!(
        issue.cover,
        Some(Cover::File {
            attachment_id: 2933,
            thumbnail_url: None,
            image_url: None,
        })
    );
    assert_eq!(issue.web_url(), "https://tracker.yandex.ru/TEAM-42");
}

#[test]
fn comments_come_with_authors() {
    let comments = cloud_client(FakeTransport::ok("comments.json"))
        .comments(&issue_key())
        .expect("ответ разбирается");

    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0].id, "9530");
    assert_eq!(
        comments[0]
            .author
            .as_ref()
            .map(|user| user.display.as_str()),
        Some("Иван Петров")
    );
    assert!(comments[0].created_at.is_some());
}

#[test]
fn transitions_expose_target_status() {
    let transitions = cloud_client(FakeTransport::ok("transitions.json"))
        .transitions(&issue_key())
        .expect("ответ разбирается");

    assert_eq!(transitions.len(), 2);
    assert_eq!(transitions[1].id, "closedMeta");
    assert_eq!(transitions[1].to_status_key, "closed");
    assert_eq!(transitions[1].to_status_display, "Закрыто");
}

#[test]
fn links_carry_human_readable_label() {
    let links = cloud_client(FakeTransport::ok("links.json"))
        .links(&issue_key())
        .expect("ответ разбирается");

    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target_key.as_str(), "TEAM-41");
    assert_eq!(links[0].label, "Подзадача");
}

#[test]
fn attachments_come_with_thumbnails_for_images() {
    let attachments = cloud_client(FakeTransport::ok("attachments.json"))
        .attachments(&issue_key())
        .expect("ответ разбирается");

    assert_eq!(attachments.len(), 3);

    let image = attachments
        .iter()
        .find(|item| item.name == "image.png")
        .expect("есть картинка");
    assert!(image.is_image());
    assert_eq!(image.dimensions(), Some((747, 492)));
    assert!(image.preview_url().contains("/thumbnails/1638"));

    let archive = attachments
        .iter()
        .find(|item| item.mime_type == "application/zip")
        .expect("есть архив");
    assert!(!archive.is_image());
    assert!(archive.thumbnail_url.is_none());
    assert!(archive.preview_url().contains("/attachments/"));
}

#[test]
fn download_sends_auth_and_returns_bytes() {
    let transport = FakeTransport::raw(200, "PNGDATA");
    let probe = transport.clone();
    let bytes = cloud_client(transport)
        .download("https://api.tracker.yandex.net/v3/issues/TEAM-42/thumbnails/1638")
        .expect("файл скачан");

    assert_eq!(bytes, b"PNGDATA");

    let request = probe.last_request();
    assert_eq!(request.method.as_str(), "GET");
    assert!(request.url.ends_with("/thumbnails/1638"));
    assert!(request
        .headers
        .contains(&("Authorization".into(), "OAuth secret-token".into())));
    assert!(request
        .headers
        .contains(&("X-Cloud-Org-ID".into(), "bpf0000000000000000".into())));
    assert!(request.headers.contains(&("Accept".into(), "*/*".into())));
}

// --- ошибки -----------------------------------------------------------------

#[test]
fn unauthorized_becomes_unauthorized_error() {
    let error = cloud_client(FakeTransport::raw(
        401,
        r#"{"errorMessages":["bad token"]}"#,
    ))
    .myself()
    .expect_err("должна быть ошибка");

    assert!(matches!(&error, ApiError::Unauthorized));
    assert!(error.user_hint().contains("Войдите"));
}

#[test]
fn forbidden_keeps_server_message() {
    let error = cloud_client(FakeTransport::error(403, "error_forbidden.json"))
        .myself()
        .expect_err("должна быть ошибка");

    match error {
        ApiError::Forbidden(message) => assert!(message.contains("Organization")),
        other => panic!("ожидали Forbidden, получили {other:?}"),
    }
}

#[test]
fn not_found_is_reported_separately() {
    let error = cloud_client(FakeTransport::raw(
        404,
        r#"{"errorMessages":["нет такой"]}"#,
    ))
    .issue(&issue_key())
    .expect_err("должна быть ошибка");

    assert!(matches!(&error, ApiError::NotFound(_)));
}

#[test]
fn rate_limit_is_reported_separately() {
    let error = cloud_client(FakeTransport::raw(429, "слишком часто"))
        .myself()
        .expect_err("должна быть ошибка");

    assert!(matches!(&error, ApiError::RateLimited { .. }));
    assert!(error.is_retryable());
}

#[test]
fn server_error_is_retryable_and_keeps_status() {
    let error = cloud_client(FakeTransport::raw(503, "сервис недоступен"))
        .myself()
        .expect_err("должна быть ошибка");

    match error {
        ApiError::Rejected { status, message } => {
            assert_eq!(status, 503);
            assert!(message.contains("сервис недоступен"));
        }
        other => panic!("ожидали Rejected, получили {other:?}"),
    }
}

#[test]
fn broken_json_becomes_decode_error() {
    let error = cloud_client(FakeTransport::raw(200, "это не json"))
        .myself()
        .expect_err("должна быть ошибка");

    assert!(matches!(error, ApiError::Decode { .. }));
}

#[test]
fn issue_with_broken_key_is_rejected() {
    let transport = FakeTransport::raw(200, r#"{"key":"сломано","summary":"x"}"#);
    let error = cloud_client(transport)
        .issue(&issue_key())
        .expect_err("должна быть ошибка");

    assert!(matches!(error, ApiError::Domain(_)));
}

#[test]
fn dismissed_users_are_not_offered() {
    let client = cloud_client(FakeTransport::ok("users.json"));
    let users = client.users().expect("список получен");

    assert_eq!(users.len(), 2, "уволенный аккаунт не попадает в список");
    let logins: Vec<&str> = users
        .iter()
        .filter_map(|user| user.login.as_deref())
        .collect();
    assert!(logins.contains(&"active.user"));
    assert!(logins.contains(&"another.active"));
    assert!(!logins.contains(&"former.user"));
}
