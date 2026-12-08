//! Тесты операций записи.
//!
//! Сеть не используется: запросы уходят в заглушку, поэтому ни одна живая
//! доска при прогоне тестов не меняется.

use std::sync::{Arc, Mutex};

use ft_api::write::{IssuePatch, NewIssue, TrackerWriter, WriteAccess};
use ft_api::{
    ApiError, Credentials, HttpRequest, HttpResponse, HttpTransport, Organization, Token,
    TrackerClient, TransportError,
};
use ft_core::IssueKey;

#[derive(Debug, Clone)]
struct FakeTransport {
    response: String,
    sent: Arc<Mutex<Vec<HttpRequest>>>,
}

impl FakeTransport {
    fn new(response: &str) -> Self {
        Self {
            response: fixture(response),
            sent: Arc::default(),
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.sent.lock().expect("журнал не отравлен").clone()
    }
}

impl HttpTransport for FakeTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.sent.lock().expect("журнал не отравлен").push(request);
        Ok(HttpResponse {
            status: 200,
            body: self.response.clone().into_bytes(),
        })
    }
}

fn fixture(name: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_owned() + name;
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("фикстура {path}: {error}"))
}

fn client(transport: FakeTransport) -> TrackerClient<FakeTransport> {
    let credentials = Credentials::new(
        Token::new("secret-token"),
        Organization::cloud("bpf0000000000000000"),
    );
    TrackerClient::with_base_url(transport, credentials, "https://api.tracker.yandex.net/v3")
}

fn key() -> IssueKey {
    IssueKey::parse("TEAM-42").expect("ключ корректен")
}

#[test]
fn transition_is_executed_by_post_to_its_own_path() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .execute_transition(&key(), "closedMeta")
        .expect("переход выполнен");

    let request = probe.requests().pop().expect("запрос был");
    assert_eq!(request.method.as_str(), "POST");
    assert_eq!(
        request.url,
        "https://api.tracker.yandex.net/v3/issues/TEAM-42/transitions/closedMeta/_execute"
    );
}

#[test]
fn comment_is_posted_and_parsed_back() {
    // Ответ на добавление комментария — один объект, а не список как в GET.
    let transport = FakeTransport {
        response: r#"{"id":9532,"text":"Готово",
                      "createdBy":{"id":"1","display":"Иван Петров"},
                      "createdAt":"2026-11-04T10:00:00.000+0000"}"#
            .to_owned(),
        sent: Arc::default(),
    };
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    let comment = writer
        .add_comment(&key(), "Готово")
        .expect("комментарий добавлен");

    assert_eq!(comment.text, "Готово");
    assert_eq!(
        comment
            .author
            .as_ref()
            .map(|author| author.display.as_str()),
        Some("Иван Петров")
    );

    let request = probe.requests().pop().expect("запрос был");
    assert_eq!(request.method.as_str(), "POST");
    assert!(request.url.ends_with("/issues/TEAM-42/comments"));

    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "text": "Готово" }));
}

#[test]
fn update_sends_only_changed_fields() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .update_issue(&key(), &IssuePatch::new().summary("Новый заголовок"))
        .expect("задача обновлена");

    let request = probe.requests().pop().expect("запрос был");
    assert_eq!(request.method.as_str(), "PATCH");
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "summary": "Новый заголовок" }));
}

#[test]
fn empty_patch_reads_issue_instead_of_writing() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .update_issue(&key(), &IssuePatch::new())
        .expect("задача прочитана");

    let requests = probe.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method.as_str(), "GET", "пустой патч не пишет");
}

#[test]
fn create_issue_posts_queue_and_summary() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    writer
        .create_issue(&NewIssue::new("ARCHGAN", "Проверка клиента").description("Описание"))
        .expect("задача создана");

    let request = probe.requests().pop().expect("запрос был");
    assert_eq!(request.method.as_str(), "POST");
    assert!(request.url.ends_with("/issues"));
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body["queue"], "ARCHGAN");
    assert_eq!(body["summary"], "Проверка клиента");
    assert_eq!(body["description"], "Описание");
}

#[test]
fn create_issue_is_denied_for_other_queue_without_request() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    let error = writer
        .create_issue(&NewIssue::new("BACKEND", "Нельзя"))
        .expect_err("должен быть отказ");

    assert!(matches!(error, ApiError::WriteDenied { ref queue } if queue == "BACKEND"));
    assert!(
        probe.requests().is_empty(),
        "при отказе запрос уходить не должен"
    );
}

#[test]
fn transition_is_denied_for_other_queue() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    let foreign = IssueKey::parse("BACKEND-1").expect("ключ корректен");
    let error = writer
        .execute_transition(&foreign, "closedMeta")
        .expect_err("должен быть отказ");

    assert!(matches!(error, ApiError::WriteDenied { .. }));
    assert!(probe.requests().is_empty());
}

#[test]
fn comment_is_denied_for_other_queue() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    let foreign = IssueKey::parse("RP-1").expect("ключ корректен");
    let error = writer
        .add_comment(&foreign, "текст")
        .expect_err("должен быть отказ");

    assert!(matches!(error, ApiError::WriteDenied { .. }));
    assert!(probe.requests().is_empty());
}

#[test]
fn own_queue_is_allowed() {
    let transport = FakeTransport::new("issue.json");
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    let own = IssueKey::parse("ARCHGAN-7").expect("ключ корректен");
    writer
        .execute_transition(&own, "closedMeta")
        .expect("своя очередь разрешена");
}

#[test]
fn transition_with_screen_sends_fields() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::for_queues(["ARCHGAN"]));

    let own = IssueKey::parse("ARCHGAN-7").expect("ключ корректен");
    writer
        .execute_transition_with(
            &own,
            "closedMeta",
            &serde_json::json!({ "resolution": "fixed" }),
        )
        .expect("переход выполнен");

    let request = probe.requests().pop().expect("запрос был");
    assert!(request.url.ends_with("/transitions/closedMeta/_execute"));
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body["resolution"], "fixed");
}
