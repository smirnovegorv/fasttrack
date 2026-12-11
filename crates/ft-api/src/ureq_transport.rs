//! Транспорт поверх библиотеки ureq: настоящая сеть.
//!
//! Каждый запрос оставляет запись в журнале: без неё в release-сборке не видно
//! ни отказов API, ни времени ответа. Значения секретов в запись не попадают —
//! их маскирует сам журнал.

use std::time::{Duration, Instant};

use crate::transport::{
    HttpRequest, HttpResponse, HttpTransport, Method, RateLimiter, TransportError,
};

/// Таймаут на один запрос целиком.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct UreqTransport {
    agent: ureq::Agent,
    limiter: RateLimiter,
}

impl UreqTransport {
    pub fn new() -> Self {
        // Ошибки HTTP не превращаем в исключения: клиенту нужны статус и тело,
        // чтобы показать внятное сообщение вместо «request failed».
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build();

        Self {
            agent: ureq::Agent::new_with_config(config),
            limiter: RateLimiter::tracker_defaults(),
        }
    }

    /// Транспорт с собственным ограничителем — для тестов и отладки.
    pub fn with_limiter(limiter: RateLimiter) -> Self {
        let mut transport = Self::new();
        transport.limiter = limiter;
        transport
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

/// Записывает исход запроса: отказы — предупреждением, успехи — отладкой.
///
/// Успешные запросы идут на уровне `Debug`: на уровне `Info` журнал должен
/// оставаться читаемым, а «открылась доска» и так видно в окне.
fn trace(method: Method, url: &str, started: Instant, outcome: Result<u16, &TransportError>) {
    let elapsed = started.elapsed().as_millis();
    let request = format!("{} {url}", method.as_str());

    match outcome {
        Ok(status) if status >= 400 => {
            ft_log::warn("http", format!("{request} → {status} за {elapsed} мс"));
        }
        Ok(status) => {
            ft_log::debug("http", format!("{request} → {status} за {elapsed} мс"));
        }
        Err(error) => {
            ft_log::warn("http", format!("{request} → {error} за {elapsed} мс"));
        }
    }
}

impl HttpTransport for UreqTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let method = request.method;

        if let Some(wait) = self
            .limiter
            .reserve(request.class, std::time::Instant::now())
        {
            ft_log::debug(
                "http",
                format!(
                    "{} {}: лимит Трекера, ждём {} мс",
                    method.as_str(),
                    request.url,
                    wait.as_millis()
                ),
            );
            std::thread::sleep(wait);
        }

        // Время считаем после ожидания лимита: оно относится к сети, а не к
        // нашей же очереди.
        let started = Instant::now();
        let url = request.url.as_str();
        let headers = &request.headers;

        let result = match method {
            Method::Get => {
                let mut builder = self.agent.get(url);
                for (name, value) in headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                builder.call()
            }
            Method::Post => {
                let mut builder = self.agent.post(url);
                for (name, value) in headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                match request.body {
                    Some(body) => builder.send(body),
                    None => builder.send_empty(),
                }
            }
            Method::Patch => {
                let mut builder = self.agent.patch(url);
                for (name, value) in headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                match request.body {
                    Some(body) => builder.send(body),
                    None => builder.send_empty(),
                }
            }
            Method::Delete => {
                let mut builder = self.agent.delete(url);
                for (name, value) in headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                builder.call()
            }
        };

        let response = match result {
            Ok(response) => response,
            Err(error) => {
                let error = TransportError::Network(format!("{url}: {error}"));
                trace(method, url, started, Err(&error));
                return Err(error);
            }
        };
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let mut body = response.into_body();
        let bytes = match body.read_to_vec() {
            Ok(bytes) => bytes,
            Err(error) => {
                let error = TransportError::Network(format!("{url}: {error}"));
                trace(method, url, started, Err(&error));
                return Err(error);
            }
        };

        trace(method, url, started, Ok(status));

        Ok(HttpResponse {
            status,
            headers,
            body: bytes,
        })
    }
}
