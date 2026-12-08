//! Транспорт поверх библиотеки ureq: настоящая сеть.

use std::time::Duration;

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

impl HttpTransport for UreqTransport {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        if let Some(wait) = self
            .limiter
            .reserve(request.class, std::time::Instant::now())
        {
            std::thread::sleep(wait);
        }

        let url = request.url.as_str();
        let headers = &request.headers;

        let result = match request.method {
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

        let response =
            result.map_err(|error| TransportError::Network(format!("{url}: {error}")))?;
        let status = response.status().as_u16();
        let mut body = response.into_body();
        let bytes = body
            .read_to_vec()
            .map_err(|error| TransportError::Network(format!("{url}: {error}")))?;

        Ok(HttpResponse {
            status,
            body: bytes,
        })
    }
}
