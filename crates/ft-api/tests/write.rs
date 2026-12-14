//! Тесты операций записи.
//!
//! Сеть не используется: запросы уходят в заглушку, поэтому ни одна живая
//! доска при прогоне тестов не меняется.

use std::sync::{Arc, Mutex};

use ft_api::write::{AttachmentUpload, IssuePatch, NewIssue, TrackerWriter, WriteAccess};
use ft_api::{
    Credentials, HttpRequest, HttpResponse, HttpTransport, Organization, Token, TrackerClient,
    TransportError,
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
            headers: Vec::new(),
            body: self.response.clone().into_bytes(),
        })
    }
}

fn fixture(name: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/").to_owned() + name;
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("фикстура {path}: {error}"))
}

fn client<T: HttpTransport>(transport: T) -> TrackerClient<T> {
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
    assert_eq!(
        body,
        serde_json::json!({ "text": "Готово", "markupType": "md" })
    );
}

#[test]
fn comment_with_summonees_sends_ids_and_markdown() {
    let transport = FakeTransport {
        response: r#"{"id":9533,"text":"@ivan смотри",
                      "createdBy":{"id":"1","display":"Иван Петров"},
                      "createdAt":"2026-11-04T10:00:00.000+0000"}"#
            .to_owned(),
        sent: Arc::default(),
    };
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .add_comment_with(&key(), "@ivan смотри", &["ivan".to_owned()])
        .expect("комментарий добавлен");

    let request = probe.requests().pop().expect("запрос был");
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(
        body,
        serde_json::json!({
            "text": "@ivan смотри",
            "markupType": "md",
            "summonees": ["ivan"]
        })
    );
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
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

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
fn create_issue_sends_parent_key() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .create_issue(&NewIssue::new("ARCHGAN", "Подзадача").parent("ARCHGAN-5"))
        .expect("задача создана");

    let request = probe.requests().pop().expect("запрос был");
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body["parent"], "ARCHGAN-5");
}

#[test]
fn patch_can_set_and_clear_parent() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    writer
        .update_issue(&key(), &IssuePatch::new().parent("TEAM-41"))
        .expect("родитель назначен");

    let request = probe.requests().pop().expect("запрос был");
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "parent": "TEAM-41" }));

    writer
        .update_issue(&key(), &IssuePatch::new().clear_parent())
        .expect("родитель снят");

    let request = probe.requests().pop().expect("запрос был");
    let body: serde_json::Value =
        serde_json::from_slice(request.body.as_ref().expect("тело есть")).expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "parent": null }));
}

#[test]
fn writes_go_to_any_queue() {
    // Ограничений по очередям нет: пишем в ту задачу, которую открыл пользователь.
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    let foreign = IssueKey::parse("BACKEND-1").expect("ключ корректен");
    writer
        .execute_transition(&foreign, "closedMeta")
        .expect("запись разрешена в любой очереди");

    let request = probe.requests().pop().expect("запрос был");
    assert!(request.url.contains("/issues/BACKEND-1/transitions/"));
}

#[test]
fn transition_with_screen_sends_fields() {
    let transport = FakeTransport::new("issue.json");
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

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

/// Заглушка с очередью ответов: первый отказ, затем успех.
#[derive(Debug, Clone)]
struct ScriptedTransport {
    responses: Arc<Mutex<Vec<(u16, String)>>>,
    sent: Arc<Mutex<Vec<HttpRequest>>>,
}

impl ScriptedTransport {
    fn requests(&self) -> Vec<HttpRequest> {
        self.sent.lock().expect("журнал не отравлен").clone()
    }
}

impl HttpTransport for ScriptedTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        self.sent.lock().expect("журнал не отравлен").push(request);
        let (status, body) = self
            .responses
            .lock()
            .expect("очередь не отравлена")
            .remove(0);
        Ok(HttpResponse {
            status,
            headers: Vec::new(),
            body: body.into_bytes(),
        })
    }
}

#[test]
fn transition_retries_with_resolution_when_tracker_demands_it() {
    // Рабочий процесс очереди может требовать резолюцию при закрытии:
    // первый запрос получает 422 с упоминанием резолюции, второй — успех.
    let transport = ScriptedTransport {
        responses: Arc::new(Mutex::new(vec![
            (
                422,
                r#"{"errors":{"resolution":"Укажите резолюцию"}}"#.to_owned(),
            ),
            (200, fixture("issue.json")),
        ])),
        sent: Arc::default(),
    };
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    ft_api::write::execute_transition(&writer, &key(), "closedMeta").expect("переход выполнен");

    let requests = probe.requests();
    assert_eq!(requests.len(), 2, "после отказа был повтор");
    let body: serde_json::Value = serde_json::from_slice(
        requests[1]
            .body
            .as_ref()
            .expect("во втором запросе есть тело"),
    )
    .expect("тело — JSON");
    assert_eq!(body, serde_json::json!({ "resolution": "fixed" }));
}

#[test]
fn transition_does_not_retry_without_resolution_hint() {
    let transport = ScriptedTransport {
        responses: Arc::new(Mutex::new(vec![
            (422, r#"{"errors":{"status":"Нельзя"}}"#.to_owned()),
            (200, fixture("issue.json")),
        ])),
        sent: Arc::default(),
    };
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    assert!(
        ft_api::write::execute_transition(&writer, &key(), "closedMeta").is_err(),
        "без упоминания резолюции повтор не нужен"
    );
    assert_eq!(probe.requests().len(), 1);
}

#[test]
fn attachment_upload_is_multipart_and_parsed() {
    let transport = FakeTransport {
        response: r#"{"id":"42","name":"log.txt","mimetype":"text/plain","size":5,
                      "content":"https://api.tracker.yandex.net/v3/issues/TEAM-42/attachments/42/log.txt"}"#
            .to_owned(),
        sent: Arc::default(),
    };
    let probe = transport.clone();
    let client = client(transport);
    let writer = TrackerWriter::new(&client, WriteAccess::allow());

    let attachment = writer
        .upload_attachment(
            &key(),
            &AttachmentUpload::new("лог.txt", "text/plain", b"hello".to_vec()),
        )
        .expect("файл загружен");

    assert_eq!(attachment.id, "42");
    assert_eq!(attachment.name, "log.txt");

    let request = probe.requests().pop().expect("запрос был");
    assert_eq!(request.method.as_str(), "POST");
    assert_eq!(
        request.url,
        "https://api.tracker.yandex.net/v3/issues/TEAM-42/attachments"
    );

    let content_type = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Content-Type"))
        .map(|(_, value)| value.clone())
        .expect("тип есть");
    assert!(content_type.starts_with("multipart/form-data; boundary="));

    let body = String::from_utf8_lossy(request.body.as_ref().expect("тело есть"));
    assert!(body.contains("name=\"file\""));
    assert!(body.contains("filename=\"лог.txt\""));
    assert!(body.contains("Content-Type: text/plain"));
    assert!(body.contains("hello"));
}
