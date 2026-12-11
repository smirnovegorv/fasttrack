//! Вход через браузер: локальный сервер принимает ответ, код меняется на токен.
//!
//! Сеть не нужна: браузером служит поток, который сам открывает локальный
//! адрес, а вместо Яндекса отвечает заглушка транспорта.

use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ft_api::auth::{self, OauthClient, OauthConfig};
use ft_api::{HttpRequest, HttpResponse, HttpTransport, TransportError};

/// Отвечает на обмен кода так же, как это делает Яндекс.
#[derive(Debug)]
struct TokenTransport;

impl HttpTransport for TokenTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        assert_eq!(request.method.as_str(), "POST", "токен запрашивается POST");
        assert!(
            request.url.ends_with("/token"),
            "адрес обмена: {}",
            request.url
        );

        let body =
            String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).into_owned();
        assert!(body.contains("grant_type=authorization_code"));
        assert!(body.contains("code=the-code"), "тело обмена: {body}");
        assert!(body.contains("code_verifier="), "тело обмена: {body}");
        assert!(body.contains("redirect_uri=http"), "тело обмена: {body}");

        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: br#"{"access_token":"secret-token","expires_in":31536000}"#.to_vec(),
        })
    }
}

/// Значение параметра из адреса страницы согласия.
fn query_param(url: &str, name: &str) -> String {
    let query = url.split_once('?').expect("у адреса есть параметры").1;
    let raw = query
        .split('&')
        .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
        .unwrap_or_else(|| panic!("в адресе нет параметра {name}"));
    decode(raw)
}

/// Раскодирует проценты: `redirect_uri` уходит в адресе закодированным.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).expect("hex");
                out.push(u8::from_str_radix(hex, 16).expect("процент-код"));
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8(out).expect("utf-8")
}

/// Отвечает браузером: стучится на локальный адрес с кодом и состоянием.
fn answer_as_browser(url: &str) {
    let state = query_param(url, "state");
    let redirect = query_param(url, "redirect_uri");
    let address = redirect
        .trim_start_matches("http://")
        .split('/')
        .next()
        .expect("в адресе есть хост")
        .to_owned();

    std::thread::spawn(move || {
        // Даём серверу начать ждать ответ.
        std::thread::sleep(Duration::from_millis(80));
        let Ok(mut stream) = TcpStream::connect(&address) else {
            return;
        };
        let request = format!(
            "GET /callback?code=the-code&state={state} HTTP/1.1\r\nHost: {address}\r\n\r\n"
        );
        let _ = stream.write_all(request.as_bytes());
    });
}

#[test]
fn browser_login_exchanges_code_for_token() {
    let client = OauthClient::new(TokenTransport, OauthConfig::yandex("test-client"));
    let cancelled = AtomicBool::new(false);

    // Порт 0 — любой свободный.
    let access = auth::login_via_browser(
        &client,
        Some("http://127.0.0.1:0/callback"),
        Duration::from_secs(5),
        &cancelled,
        answer_as_browser,
    )
    .expect("вход проходит");

    assert_eq!(access.token.expose(), "secret-token");
    assert_eq!(access.expires_in, Some(Duration::from_secs(31_536_000)));
}

#[test]
fn login_url_carries_pkce_and_state() {
    let client = OauthClient::new(TokenTransport, OauthConfig::yandex("test-client"));
    let cancelled = AtomicBool::new(false);
    let seen = Arc::new(std::sync::Mutex::new(String::new()));

    let captured = Arc::clone(&seen);
    let _ = auth::login_via_browser(
        &client,
        Some("http://127.0.0.1:0/callback"),
        Duration::from_millis(300),
        &cancelled,
        move |url| {
            *captured.lock().expect("замок") = url.to_owned();
            answer_as_browser(url);
        },
    );

    let url = seen.lock().expect("замок").clone();
    assert!(
        url.starts_with("https://oauth.yandex.ru/authorize?"),
        "{url}"
    );
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    assert!(
        url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A"),
        "{url}"
    );
    assert!(!query_param(&url, "state").is_empty());
}

#[test]
fn cancelled_login_stops_waiting() {
    let client = OauthClient::new(TokenTransport, OauthConfig::yandex("test-client"));
    let cancelled = Arc::new(AtomicBool::new(false));

    let flag = Arc::clone(&cancelled);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        flag.store(true, Ordering::Relaxed);
    });

    let started = std::time::Instant::now();
    let error = auth::login_via_browser(
        &client,
        Some("http://127.0.0.1:0/callback"),
        Duration::from_secs(30),
        &cancelled,
        |_| {},
    )
    .expect_err("вход отменён");

    assert!(
        matches!(error, auth::AuthError::Cancelled),
        "ожидали отмену, получили: {error}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "отмена не должна ждать таймаут"
    );
}

#[test]
fn denied_login_reports_reason() {
    let client = OauthClient::new(TokenTransport, OauthConfig::yandex("test-client"));
    let cancelled = AtomicBool::new(false);

    let error = auth::login_via_browser(
        &client,
        Some("http://127.0.0.1:0/callback"),
        Duration::from_secs(5),
        &cancelled,
        |url| {
            let state = query_param(url, "state");
            let redirect = query_param(url, "redirect_uri");
            let address = redirect
                .trim_start_matches("http://")
                .split('/')
                .next()
                .expect("хост")
                .to_owned();

            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                let Ok(mut stream) = TcpStream::connect(&address) else {
                    return;
                };
                let request = format!(
                    "GET /callback?error=access_denied&state={state} HTTP/1.1\r\nHost: {address}\r\n\r\n"
                );
                let _ = stream.write_all(request.as_bytes());
            });
        },
    )
    .expect_err("доступ не выдан");

    assert!(
        matches!(error, auth::AuthError::Denied(_)),
        "ожидали отказ, получили: {error}"
    );
}
