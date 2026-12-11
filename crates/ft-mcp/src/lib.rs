//! MCP-сервер FastTracker.
//!
//! Сервер даёт агенту доступ к задачам Яндекс Трекера через уже запущенное
//! приложение: токен и организация остаются внутри FastTracker, а сервер
//! лишь спрашивает у окна, какая доска открыта, и сообщает ему об изменениях.
//!
//! Слои:
//! - [`link`] — единственная связь с приложением;
//! - [`api`] — доступ к Трекеру, заменяемый заглушкой в тестах;
//! - [`toolbox`] — правила инструментов;
//! - [`refs`] — ссылки на вложения в разметке YFM;
//! - [`format`] — текст ответов для модели;
//! - [`server`] — протокол и HTTP (`rmcp` + axum).

pub mod api;
pub mod format;
pub mod link;
pub mod refs;
pub mod relationships;
pub mod scan;
pub mod server;
pub mod toolbox;

pub use link::{AppLink, BoardView, Change};
pub use server::{start, McpHandle, McpOptions, StartError};
pub use toolbox::{CallRecord, Shared};

/// Версия сервера: её видит MCP-клиент в `initialize`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
