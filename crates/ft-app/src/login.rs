//! Вход через Яндекса: браузер, локальный адрес возврата, обмен кода на токен.
//!
//! Поток входа отдельный: пока пользователь подтверждает доступ в браузере,
//! интерфейс остаётся живым. Результат приходит одним сообщением — токеном
//! или текстом ошибки.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use ft_api::auth::{self, OauthClient, OauthConfig};
use ft_api::{Token, UreqTransport};

/// Сколько ждём возврата браузера.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);

/// Один вход: пока не закончится, показывает «ждём браузер».
#[derive(Debug)]
pub struct LoginFlow {
    receiver: Receiver<Result<Token, String>>,
    cancelled: Arc<AtomicBool>,
}

impl LoginFlow {
    /// Начинает вход и сразу возвращает управление. Браузер откроется сам.
    pub fn start(client_id: String) -> Self {
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);

        std::thread::spawn(move || {
            let client = OauthClient::new(UreqTransport::new(), OauthConfig::yandex(client_id));
            let outcome = auth::login_via_browser(
                &client,
                &auth::DEFAULT_PORTS,
                LOGIN_TIMEOUT,
                &flag,
                open_browser,
            )
            .map(|access| access.token)
            .map_err(|error| error.to_string());

            let _ = sender.send(outcome);
        });

        Self {
            receiver,
            cancelled,
        }
    }

    /// Результат, если вход уже закончился.
    pub fn poll(&self) -> Option<Result<Token, String>> {
        self.receiver.try_recv().ok()
    }

    /// Останавливает ожидание: порт освобождается сразу.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Открывает адрес в браузере по умолчанию.
fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let spawned = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();

    #[cfg(target_os = "macos")]
    let spawned = std::process::Command::new("open").arg(url).spawn();

    #[cfg(all(unix, not(target_os = "macos")))]
    let spawned = std::process::Command::new("xdg-open").arg(url).spawn();

    // Если браузер не открылся, вход всё равно ждёт: адрес показывается в окне.
    let _ = spawned;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_stops_the_flow() {
        let flow = LoginFlow::start("test-client".to_owned());
        flow.cancel();

        // Отмена не должна ждать таймаут: поток замечает флаг за доли секунды.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(outcome) = flow.poll() {
                assert!(outcome.is_err(), "отмена — это не успешный вход");
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "вход не остановился после отмены"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
