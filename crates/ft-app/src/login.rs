//! Вход через Яндекс: браузер, локальный адрес возврата, обмен кода на токен.
//!
//! Поток входа отдельный: пока пользователь подтверждает доступ в браузере,
//! интерфейс остаётся живым. Результат приходит одним сообщением — токеном
//! или текстом ошибки.
//!
//! Здесь же состояние экрана входа, у которого нет ввода-вывода:
//! [`LoginTab`] (способ входа) и [`ClientId`] (поле ClientID). Поэтому правила
//! экрана проверяются тестами без окна.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::Duration;

use ft_api::auth::{self, OauthClient, OauthConfig};
use ft_api::{Token, UreqTransport};

/// ClientID приложения, с которым FastTracker работает по умолчанию.
///
/// Пользователь видит его на экране входа и может заменить своим: чужому
/// OAuth-приложению доверять не обязательно.
pub const DEFAULT_CLIENT_ID: &str = "fa9d837afbeb4a02a2f511f781b0228c";

/// Сколько ждём возврата браузера.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(180);

/// Способ входа: вкладки экрана входа.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginTab {
    /// Готовым токеном со страницы Яндекса: резервный путь.
    Token,
    /// Через браузер: приложение получает токен само.
    #[default]
    Browser,
}

impl LoginTab {
    /// Вкладки в порядке показа на экране входа.
    pub const ALL: [Self; 2] = [Self::Token, Self::Browser];

    /// Надпись на вкладке.
    pub fn title(self) -> &'static str {
        match self {
            Self::Token => "По токену",
            Self::Browser => "Через браузер",
        }
    }
}

/// Поле ClientID на экране входа.
///
/// Поле есть на обеих вкладках и всегда доступно для правки: сохранённый
/// идентификатор виден целиком и его можно заменить или забыть. Значение из
/// переменной окружения только заполняет поле при запуске; дальше вход идёт
/// по тому, что в поле, иначе сохранённый идентификатор было бы не заменить.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientId {
    /// Что видит и правит пользователь.
    pub draft: String,
    /// Что записано в настройках на момент последнего сохранения.
    saved: Option<String>,
    /// Поле заполнено переменной окружения, а не настройками.
    from_env: bool,
}

impl ClientId {
    /// Начальное состояние: в поле — значение из окружения, иначе из настроек.
    /// Если не задано ни то, ни другое, подставляется ClientID приложения
    /// FastTracker: при первом запуске вход работает без ручного ввода.
    pub fn new(saved: Option<String>, env: Option<String>) -> Self {
        let draft = env
            .clone()
            .or_else(|| saved.clone())
            .unwrap_or_else(|| DEFAULT_CLIENT_ID.to_owned());

        Self {
            draft,
            saved,
            from_env: env.is_some(),
        }
    }

    /// Значение для входа. Пустое поле — идентификатора нет.
    pub fn value(&self) -> Option<String> {
        let value = self.draft.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    /// Поле разошлось с настройками: значение пора записать.
    pub fn is_dirty(&self) -> bool {
        self.value() != self.saved
    }

    /// В настройках что-то записано: есть что забывать.
    pub fn is_saved(&self) -> bool {
        self.saved.is_some()
    }

    /// Поле заполнено переменной окружения.
    pub fn is_from_env(&self) -> bool {
        self.from_env
    }

    /// Очищает поле: сохранённое значение уйдёт из настроек при сохранении.
    ///
    /// Настройки меняет не эта функция, а вызывающий: после неё поле
    /// расходится с настройками, и [`Self::is_dirty`] это показывает.
    pub fn forget(&mut self) {
        self.draft.clear();
        self.from_env = false;
    }

    /// Запоминает записанное значение: после сохранения настроек.
    pub fn remember(&mut self) {
        self.saved = self.value();
    }
}

/// Один вход: пока не закончится, показывает «ждём браузер».
#[derive(Debug)]
pub struct LoginFlow {
    receiver: Receiver<Result<Token, String>>,
    cancelled: Arc<AtomicBool>,
}

impl LoginFlow {
    /// Начинает вход и сразу возвращает управление.
    ///
    /// `open` открывает адрес страницы согласия: приложение передаёт сюда
    /// системный браузер, тест — пустую заглушку.
    pub fn start(
        client_id: String,
        redirect: Option<String>,
        open: impl Fn(&str) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);

        std::thread::spawn(move || {
            let client = OauthClient::new(UreqTransport::new(), OauthConfig::yandex(client_id));
            let outcome =
                auth::login_via_browser(&client, redirect.as_deref(), LOGIN_TIMEOUT, &flag, open)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_stops_the_flow() {
        let flow = LoginFlow::start("test-client".to_owned(), None, |_| {});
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

    #[test]
    fn saved_client_id_is_shown_in_the_field() {
        // Именно это ломалось: сохранённый идентификатор прятал поле, и
        // заменить его было нечем.
        let mut client = ClientId::new(Some("старый".to_owned()), None);
        assert_eq!(client.draft, "старый");
        assert!(!client.is_dirty());

        client.draft = "новый".to_owned();
        assert_eq!(client.value().as_deref(), Some("новый"));
        assert!(client.is_dirty(), "правку пора сохранить в настройки");
    }

    #[test]
    fn forgetting_removes_both_field_and_setting() {
        let mut client = ClientId::new(Some("старый".to_owned()), None);
        client.forget();

        assert!(client.draft.is_empty());
        assert!(client.value().is_none());
        assert!(client.is_dirty(), "настройку тоже нужно стереть");

        client.remember();
        assert!(!client.is_dirty());
        assert!(!client.is_saved());
    }

    #[test]
    fn blank_field_means_no_client_id() {
        let mut client = ClientId::new(None, None);
        client.draft.clear();
        assert!(client.value().is_none());

        let mut client = ClientId::new(Some("старый".to_owned()), None);
        client.draft = "   ".to_owned();
        assert!(client.value().is_none(), "пробелы — это пустое поле");
    }

    #[test]
    fn env_value_fills_the_field() {
        let client = ClientId::new(
            Some("из-настроек".to_owned()),
            Some("из-окружения".to_owned()),
        );
        assert_eq!(client.draft, "из-окружения");
        assert!(client.is_from_env());
    }

    #[test]
    fn default_client_id_is_used_when_nothing_is_set() {
        let client = ClientId::new(None, None);
        assert_eq!(client.draft, DEFAULT_CLIENT_ID);
        assert_eq!(client.value().as_deref(), Some(DEFAULT_CLIENT_ID));
        assert!(!client.is_from_env());
    }

    #[test]
    fn saved_or_env_client_id_wins_over_default() {
        let saved = ClientId::new(Some("из-настроек".to_owned()), None);
        assert_eq!(saved.value().as_deref(), Some("из-настроек"));

        let env = ClientId::new(
            Some("из-настроек".to_owned()),
            Some("из-окружения".to_owned()),
        );
        assert_eq!(env.value().as_deref(), Some("из-окружения"));
    }

    #[test]
    fn tabs_have_distinct_titles() {
        assert_eq!(LoginTab::ALL.len(), 2);
        assert_ne!(LoginTab::Token.title(), LoginTab::Browser.title());
        assert_eq!(LoginTab::default(), LoginTab::Browser);
    }
}
