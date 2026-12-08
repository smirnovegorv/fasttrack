//! Локальный сервер, который принимает возврат браузера после входа.
//!
//! Браузер приходит на `http://127.0.0.1:<порт>/callback?code=...&state=...`.
//! Порт фиксированный, чтобы его можно было прописать в настройках
//! OAuth-приложения; если занят — пробуем следующий.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::auth::AuthError;

/// Порты как у официального CLI Трекера: предсказуемые и не пересекаются
/// с типовыми портами разработки.
pub const DEFAULT_PORTS: [u16; 3] = [21332, 24816, 28934];

pub const CALLBACK_PATH: &str = "/callback";

const DONE_PAGE: &str = "<!doctype html><meta charset=\"utf-8\">\
<title>Вход выполнен</title><p>Готово. Эту вкладку можно закрыть.</p>";

const WRONG_STATE_PAGE: &str = "<!doctype html><meta charset=\"utf-8\">\
<title>Вход не принят</title><p>Ответ не относится к этому входу. Закройте вкладку и попробуйте снова.</p>";

const DENIED_PAGE: &str = "<!doctype html><meta charset=\"utf-8\">\
<title>Доступ не выдан</title><p>Доступ не выдан. Эту вкладку можно закрыть.</p>";

const MALFORMED_PAGE: &str = "<!doctype html><meta charset=\"utf-8\">\
<title>Некорректный ответ</title><p>Браузер вернул неожиданный ответ. Закройте вкладку.</p>";

/// Что пришло от браузера.
#[derive(Debug, PartialEq, Eq)]
pub enum Callback {
    Code { code: String, state: Option<String> },
    Error { error: String },
}

/// Решение по полученному ответу.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Accepted(String),
    WrongState,
    Denied(String),
    Malformed(String),
}

/// Разбирает первую строку HTTP-запроса.
///
/// Путь принимается любой: адрес возврата задаётся при регистрации
/// OAuth-приложения и может быть не `/callback`.
pub fn parse_callback(request_line: &str) -> Result<Callback, AuthError> {
    let target = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| AuthError::BadCallback(request_line.to_owned()))?;

    let (_path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut code = None;
    let mut state = None;
    let mut error = None;

    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            _ => {}
        }
    }

    if let Some(error) = error {
        return Ok(Callback::Error { error });
    }

    match code {
        Some(code) if !code.is_empty() => Ok(Callback::Code { code, state }),
        _ => Err(AuthError::BadCallback(
            "код авторизации не пришёл".to_owned(),
        )),
    }
}

/// Проверяет состояние и решает, принимать ли код.
///
/// Сверка `state` защищает от подмены ответа: код принимается только если
/// браузер вернул то же значение, которое мы отправили.
pub fn judge(callback: Callback, expected_state: &str) -> Verdict {
    match callback {
        Callback::Code { code, state } => {
            if state.as_deref() == Some(expected_state) {
                Verdict::Accepted(code)
            } else {
                Verdict::WrongState
            }
        }
        Callback::Error { error } => Verdict::Denied(error),
    }
}

/// Сервер входа: живёт, пока не придёт код или не истечёт время.
#[derive(Debug)]
pub struct LoopbackServer {
    listener: TcpListener,
    redirect_uri: String,
}

impl LoopbackServer {
    /// Занимает первый свободный порт из списка.
    ///
    /// Порт `0` означает «любой свободный» — так удобно в тестах.
    pub fn bind(ports: &[u16]) -> Result<Self, AuthError> {
        let mut last_error = String::new();

        for port in ports {
            match TcpListener::bind(("127.0.0.1", *port)) {
                Ok(listener) => {
                    let actual = listener
                        .local_addr()
                        .map_err(|error| AuthError::Bind(error.to_string()))?
                        .port();
                    listener
                        .set_nonblocking(true)
                        .map_err(|error| AuthError::Bind(error.to_string()))?;
                    return Ok(Self {
                        listener,
                        redirect_uri: format!("http://127.0.0.1:{actual}{CALLBACK_PATH}"),
                    });
                }
                Err(error) => last_error = format!("порт {port}: {error}"),
            }
        }

        Err(AuthError::Bind(if last_error.is_empty() {
            "не задано ни одного порта".to_owned()
        } else {
            last_error
        }))
    }

    /// Занять порт из готового адреса возврата.
    ///
    /// Адрес задаётся при регистрации OAuth-приложения, поэтому приложение
    /// подстраивается под него: из адреса берутся порт и путь.
    pub fn bind_to(redirect_uri: &str) -> Result<Self, AuthError> {
        let parsed = url::Url::parse(redirect_uri)
            .map_err(|error| AuthError::Bind(format!("адрес возврата не разобран: {error}")))?;

        let port = parsed
            .port_or_known_default()
            .ok_or_else(|| AuthError::Bind("в адресе возврата нет порта".to_owned()))?;

        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|error| AuthError::Bind(format!("порт {port}: {error}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| AuthError::Bind(error.to_string()))?;

        // Порт 0 означает «любой свободный»: тогда в адресе возврата нужно
        // указать настоящий, иначе браузер не вернётся.
        let actual = listener
            .local_addr()
            .map_err(|error| AuthError::Bind(error.to_string()))?
            .port();
        let redirect_uri = if actual == port {
            redirect_uri.to_owned()
        } else {
            redirect_uri.replacen(&format!(":{port}"), &format!(":{actual}"), 1)
        };

        Ok(Self {
            listener,
            redirect_uri,
        })
    }

    /// Адрес, который нужно передать в OAuth-приложение.
    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Ждёт возврата браузера и отдаёт код авторизации.
    pub fn wait_for_code(
        &self,
        expected_state: &str,
        timeout: Duration,
    ) -> Result<String, AuthError> {
        self.wait_for_code_with(expected_state, timeout, &AtomicBool::new(false))
    }

    /// То же, но ожидание можно прервать: пользователь нажал «Отмена».
    ///
    /// Прерывание нужно, чтобы занятый порт освободился сразу: иначе
    /// повторный вход не найдёт свободного порта.
    pub fn wait_for_code_with(
        &self,
        expected_state: &str,
        timeout: Duration,
        cancelled: &AtomicBool,
    ) -> Result<String, AuthError> {
        let deadline = Instant::now() + timeout;

        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(AuthError::Cancelled);
            }

            match self.listener.accept() {
                Ok((mut stream, _)) => match self.handle(&mut stream, expected_state) {
                    Verdict::Accepted(code) => return Ok(code),
                    Verdict::Denied(reason) => return Err(AuthError::Denied(reason)),
                    Verdict::WrongState | Verdict::Malformed(_) => continue,
                },
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(AuthError::Timeout(timeout));
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(error) => return Err(AuthError::Bind(error.to_string())),
            }
        }
    }

    fn handle(&self, stream: &mut TcpStream, expected_state: &str) -> Verdict {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

        let mut buffer = [0u8; 4096];
        let verdict = match stream.read(&mut buffer) {
            Ok(0) => Verdict::Malformed("пустой запрос".to_owned()),
            Ok(read) => {
                let request = String::from_utf8_lossy(&buffer[..read]);
                let first_line = request.lines().next().unwrap_or_default();
                match parse_callback(first_line) {
                    Ok(callback) => judge(callback, expected_state),
                    Err(error) => Verdict::Malformed(error.to_string()),
                }
            }
            Err(error) => Verdict::Malformed(error.to_string()),
        };

        let (status, body) = match &verdict {
            Verdict::Accepted(_) => ("200 OK", DONE_PAGE),
            Verdict::WrongState => ("400 Bad Request", WRONG_STATE_PAGE),
            Verdict::Denied(_) => ("200 OK", DENIED_PAGE),
            Verdict::Malformed(_) => ("400 Bad Request", MALFORMED_PAGE),
        };
        respond(stream, status, body);

        verdict
    }
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_code_and_state() {
        let callback =
            parse_callback("GET /callback?code=abc123&state=xyz HTTP/1.1").expect("разбирается");
        assert_eq!(
            callback,
            Callback::Code {
                code: "abc123".into(),
                state: Some("xyz".into())
            }
        );
    }

    #[test]
    fn parses_percent_encoded_values() {
        let callback =
            parse_callback("GET /callback?code=a%2Fb%3Dc&state=s HTTP/1.1").expect("разбирается");
        assert_eq!(
            callback,
            Callback::Code {
                code: "a/b=c".into(),
                state: Some("s".into())
            }
        );
    }

    #[test]
    fn parses_error_response() {
        let callback =
            parse_callback("GET /callback?error=access_denied HTTP/1.1").expect("разбирается");
        assert_eq!(
            callback,
            Callback::Error {
                error: "access_denied".into()
            }
        );
    }

    #[test]
    fn accepts_any_callback_path() {
        // Путь задаётся при регистрации OAuth-приложения и бывает разным.
        let callback =
            parse_callback("GET /oauth/done?code=abc&state=xyz HTTP/1.1").expect("ответ принят");
        assert_eq!(
            callback,
            Callback::Code {
                code: "abc".to_owned(),
                state: Some("xyz".to_owned())
            }
        );
    }

    #[test]
    fn rejects_response_without_code() {
        assert!(parse_callback("GET /callback?state=xyz HTTP/1.1").is_err());
        assert!(parse_callback("GET /callback?code=&state=xyz HTTP/1.1").is_err());
        assert!(parse_callback("GET /callback HTTP/1.1").is_err());
    }

    #[test]
    fn rejects_garbage_request_line() {
        assert!(parse_callback("мусор").is_err());
    }

    #[test]
    fn accepts_code_with_matching_state() {
        let callback = Callback::Code {
            code: "abc".into(),
            state: Some("xyz".into()),
        };
        assert_eq!(judge(callback, "xyz"), Verdict::Accepted("abc".into()));
    }

    #[test]
    fn rejects_code_with_other_state() {
        let callback = Callback::Code {
            code: "abc".into(),
            state: Some("чужой".into()),
        };
        assert_eq!(judge(callback, "xyz"), Verdict::WrongState);
    }

    #[test]
    fn rejects_code_without_state() {
        let callback = Callback::Code {
            code: "abc".into(),
            state: None,
        };
        assert_eq!(judge(callback, "xyz"), Verdict::WrongState);
    }

    #[test]
    fn reports_denied_access() {
        let callback = Callback::Error {
            error: "access_denied".into(),
        };
        assert_eq!(
            judge(callback, "xyz"),
            Verdict::Denied("access_denied".into())
        );
    }

    #[test]
    fn server_receives_code_from_browser() {
        use std::net::TcpStream;

        let server = LoopbackServer::bind(&[0]).expect("порт занимается");
        let redirect_uri = server.redirect_uri().to_owned();
        let port: u16 = redirect_uri
            .rsplit(':')
            .next()
            .and_then(|tail| tail.split('/').next())
            .and_then(|port| port.parse().ok())
            .expect("в адресе есть порт");

        let browser = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("подключение");
            stream
                .write_all(
                    b"GET /callback?code=abc&state=state-1 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
                )
                .expect("запрос отправлен");
            let mut response = String::new();
            stream
                .read_to_string(&mut response)
                .expect("ответ прочитан");
            response
        });

        let code = server
            .wait_for_code("state-1", Duration::from_secs(5))
            .expect("код получен");
        assert_eq!(code, "abc");

        let response = browser.join().expect("поток браузера завершился");
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.contains("Вход выполнен"));
    }

    #[test]
    fn redirect_uri_points_to_loopback() {
        let server = LoopbackServer::bind(&[0]).expect("порт занимается");
        assert!(server.redirect_uri().starts_with("http://127.0.0.1:"));
        assert!(server.redirect_uri().ends_with(CALLBACK_PATH));
    }

    #[test]
    fn waits_for_the_first_free_port() {
        // Первый порт занимаем сами, второй должен достаться серверу.
        let busy = TcpListener::bind(("127.0.0.1", 0)).expect("порт занят");
        let busy_port = busy.local_addr().expect("адрес").port();

        let server = LoopbackServer::bind(&[busy_port, 0]).expect("находит свободный порт");
        assert!(!server.redirect_uri().contains(&format!(":{busy_port}/")));
    }
}
