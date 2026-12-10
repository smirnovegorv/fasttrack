//! MCP-сервер в приложении: включение, токен и связь с окном.
//!
//! Сервер живёт в отдельном потоке, поэтому окно передаёт ему только то, что
//! ему действительно нужно: открытую доску, учётные данные и сообщения об
//! изменениях. Всё остальное сервер читает из API сам.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, RwLock};

use eframe::egui;
use ft_api::Credentials;
use ft_core::{Board, IssueKey};
use ft_mcp::{AppLink, BoardView, CallRecord, Change, McpHandle, McpOptions};
use rand::Rng;

use crate::config::Config;
use crate::secret;

/// Переменная окружения с токеном MCP: удобна для проверки без окна.
pub const TOKEN_ENV: &str = "FASTTRACKER_MCP_TOKEN";
/// Порт по умолчанию: соседний с портом единственного экземпляра.
pub const DEFAULT_PORT: u16 = 43918;

/// Что сервер сообщает окну.
#[derive(Clone, Debug)]
pub struct McpEvent {
    pub key: IssueKey,
    pub action: String,
}

/// Состояние сервера для значка в строке состояния.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpStatus {
    Off,
    Running,
    Failed,
}

impl McpStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "выключен",
            Self::Running => "работает",
            Self::Failed => "ошибка запуска",
        }
    }
}

/// Связь сервера с окном.
struct UiLink {
    board: RwLock<Option<BoardView>>,
    credentials: RwLock<Option<Credentials>>,
    events: mpsc::Sender<McpEvent>,
    ctx: egui::Context,
}

impl AppLink for UiLink {
    fn board(&self) -> Option<BoardView> {
        self.board
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn credentials(&self) -> Option<Credentials> {
        self.credentials
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn changed(&self, change: Change) {
        let _ = self.events.send(McpEvent {
            key: change.key,
            action: change.action,
        });
        // Окно может быть свёрнуто: без просьбы оно не нарисует кадр.
        self.ctx.request_repaint();
    }
}

/// Сервер вместе с его настройками.
pub struct UiMcp {
    link: Arc<UiLink>,
    events: mpsc::Receiver<McpEvent>,
    handle: Option<McpHandle>,
    error: Option<String>,
    /// Открыто ли окно настроек MCP.
    pub menu_open: bool,
    token: String,
    /// Почему токен не удалось сохранить в хранилище секретов.
    token_error: Option<String>,
    /// Подпись доски, чтобы не копировать её на каждом кадре.
    last_board: Option<(u64, usize, bool)>,
}

impl std::fmt::Debug for UiMcp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiMcp")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl UiMcp {
    pub fn new(ctx: &egui::Context) -> Self {
        let (events, receiver) = mpsc::channel();
        let link = Arc::new(UiLink {
            board: RwLock::new(None),
            credentials: RwLock::new(None),
            events,
            ctx: ctx.clone(),
        });
        let (token, token_error) = load_token();

        Self {
            link,
            events: receiver,
            handle: None,
            error: None,
            menu_open: false,
            token,
            token_error,
            last_board: None,
        }
    }

    /// Поднимает сервер на `127.0.0.1:port`.
    pub fn start(&mut self, port: u16, read_only: bool, download_dir: PathBuf) {
        if self.handle.is_some() {
            return;
        }

        let link: Arc<dyn AppLink> = self.link.clone();
        match ft_mcp::start(
            link,
            McpOptions {
                port,
                token: self.token.clone(),
                read_only,
                download_dir,
            },
        ) {
            Ok(handle) => {
                self.handle = Some(handle);
                self.error = None;
            }
            Err(error) => {
                self.error = Some(error.to_string());
            }
        }
    }

    pub fn stop(&mut self) {
        self.handle.take();
        self.error = None;
    }

    pub fn running(&self) -> bool {
        self.handle.is_some()
    }

    pub fn status(&self) -> McpStatus {
        if self.running() {
            McpStatus::Running
        } else if self.error.is_some() {
            McpStatus::Failed
        } else {
            McpStatus::Off
        }
    }

    pub fn endpoint(&self) -> Option<String> {
        self.handle.as_ref().map(McpHandle::endpoint)
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn token_error(&self) -> Option<&str> {
        self.token_error.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Передаёт серверу текущую доску. Копия делается только при изменении.
    pub fn sync_board(&mut self, board: Option<&Board>, loaded: usize, has_more: bool) {
        let signature = board.map(|board| (board.id, loaded, has_more));
        if signature == self.last_board {
            return;
        }
        self.last_board = signature;

        let view = board.map(|board| BoardView {
            board: board.clone(),
            loaded,
            has_more,
        });
        *self
            .link
            .board
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = view;
    }

    /// Передаёт серверу учётные данные: токен и выбранную организацию.
    pub fn set_credentials(&self, credentials: Option<Credentials>) {
        let mut stored = self
            .link
            .credentials
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *stored == credentials {
            return;
        }
        *stored = credentials;
    }

    /// Разбирает сообщения сервера об изменениях.
    pub fn take_events(&self) -> Vec<McpEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            events.push(event);
        }
        events
    }

    /// Последние вызовы инструментов.
    pub fn records(&self) -> Vec<CallRecord> {
        self.handle
            .as_ref()
            .map(McpHandle::records)
            .unwrap_or_default()
    }

    /// Сколько вызовов было с момента запуска сервера.
    pub fn call_count(&self) -> usize {
        self.handle.as_ref().map(McpHandle::call_count).unwrap_or(0)
    }

    /// Новый токен: старый перестаёт приниматься после перезапуска сервера.
    pub fn regenerate_token(&mut self) -> Result<(), String> {
        let token = generate_token();
        secret::save_mcp_token(&token)?;
        self.token = token;
        self.token_error = None;
        Ok(())
    }

    /// Подсказка значка в строке состояния.
    pub fn tooltip(&self) -> String {
        match self.status() {
            McpStatus::Off => "MCP: выключен. Левый клик — включить, правый — настройки".to_owned(),
            McpStatus::Running => {
                let endpoint = self.endpoint().unwrap_or_default();
                let calls = self.call_count();
                format!("MCP: работает · {endpoint} · вызовов: {calls}\nЛевый клик — выключить, правый — настройки")
            }
            McpStatus::Failed => format!(
                "MCP: не удалось запустить: {}\nПравый клик — настройки",
                self.error().unwrap_or("причина неизвестна")
            ),
        }
    }

    /// Готовый фрагмент конфигурации DSH.
    pub fn config_snippet(&self) -> String {
        format!(
            "- id: mcp-fasttracker\n  name: '@deepseek-ai/dsh-mcp-client'\n  config:\n    serverName: fasttracker\n    transport: streamable-http\n    url: {}\n    headers:\n      Authorization: Bearer {}\n    failOnStartupError: false\n",
            self.endpoint()
                .unwrap_or_else(|| format!("http://127.0.0.1:{DEFAULT_PORT}/mcp")),
            self.token
        )
    }
}

/// Токен из окружения, хранилища секретов или новый.
fn load_token() -> (String, Option<String>) {
    if let Ok(value) = std::env::var(TOKEN_ENV) {
        let value = value.trim().to_owned();
        if !value.is_empty() {
            return (value, None);
        }
    }

    if let Some(token) = secret::load_mcp_token() {
        return (token, None);
    }

    let token = generate_token();
    match secret::save_mcp_token(&token) {
        Ok(()) => (token, None),
        Err(error) => (
            token,
            Some(format!("токен не сохранён в хранилище секретов: {error}")),
        ),
    }
}

fn generate_token() -> String {
    let mut bytes = [0u8; 24];
    rand::rng().fill(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Каталог для двоичных вложений, которые сервер сохраняет на диск.
pub fn files_dir() -> PathBuf {
    Config::cache_dir()
        .and_then(|dir| dir.parent().map(|parent| parent.join("mcp")))
        .unwrap_or_else(|| PathBuf::from("mcp-files"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_long_and_hex() {
        let token = generate_token();
        assert_eq!(token.len(), 48);
        assert!(token.chars().all(|character| character.is_ascii_hexdigit()));
        assert_ne!(token, generate_token());
    }

    #[test]
    fn config_snippet_contains_endpoint_and_token() {
        let ctx = egui::Context::default();
        let mcp = UiMcp::new(&ctx);
        let snippet = mcp.config_snippet();
        assert!(snippet.contains("serverName: fasttracker"));
        assert!(snippet.contains("transport: streamable-http"));
        assert!(snippet.contains(&format!("Bearer {}", mcp.token())));
    }

    #[test]
    fn status_is_off_without_server() {
        let ctx = egui::Context::default();
        let mcp = UiMcp::new(&ctx);
        assert_eq!(mcp.status(), McpStatus::Off);
        assert!(mcp.tooltip().contains("включить"));
    }
}
