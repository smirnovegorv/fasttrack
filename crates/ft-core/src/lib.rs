//! Доменная модель FastTracker.
//!
//! Здесь нет ни HTTP, ни UI, ни файлов: только типы предметной области и
//! правила, которые можно проверить тестами без сети. Слой API переводит
//! ответы Трекера в эти типы, слой интерфейса — показывает их.

mod attachment;
mod board;
mod cover;
mod entity;
mod error;
mod issue;
mod user;

pub use attachment::Attachment;
pub use board::{Board, BoardColumn, BoardGrouping, ColumnGroup};
pub use cover::Cover;
pub use entity::EntityRef;
pub use error::DomainError;
pub use issue::{Comment, Issue, IssueKey, Link, LinkDirection, Transition};
pub use user::User;

/// Адрес веб-версии Трекера. Задачи открываются по `{WEB_BASE}/issue/{ключ}`.
pub const WEB_BASE: &str = "https://tracker.yandex.ru";
