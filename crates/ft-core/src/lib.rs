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
mod history;
mod issue;
pub mod mention;
mod queue;
mod user;

pub use attachment::{mime_for, Attachment};
pub use board::{Board, BoardColumn, BoardGrouping, ColumnGroup};
pub use cover::Cover;
pub use entity::EntityRef;
pub use error::DomainError;
pub use history::{HistoryChange, HistoryEntry, HistoryKind};
pub use issue::{
    Comment, Issue, IssueKey, Link, LinkDirection, LinkType, Transition, TransitionField,
    TransitionFieldKind,
};
pub use mention::logins;
pub use queue::Queue;
pub use user::User;

/// Адрес веб-версии Трекера. Задачи открываются по `{WEB_BASE}/{ключ}`.
pub const WEB_BASE: &str = "https://tracker.yandex.ru";

/// Адрес задачи в веб-клиенте: `https://tracker.yandex.ru/ARCHGAN-5`.
///
/// Именно такой адрес открывает браузер: форма с `/issue/` в Трекере не
/// работает.
pub fn issue_url(key: &str) -> String {
    format!("{WEB_BASE}/{key}")
}
