//! Текст ответов для агента.
//!
//! Модель читает не JSON, а компактный текст: так в контекст попадает больше
//! полезного и меньше служебных скобок. Формат стабилен — на него опираются
//! описания инструментов.
//!
//! Разделы разнесены по файлам: список доски и справочники, карточка задачи
//! и общие помощники. Так формат можно менять, не листая тысячу строк.

mod board;
mod dictionaries;
mod helpers;
mod task;
#[cfg(test)]
mod tests;

pub use board::{board, tasks};
pub use dictionaries::{dictionaries, me, DictionaryView};
pub use helpers::human_size;
pub use task::{task, TaskView};

/// Сколько символов описания отдаём целиком.
const MAX_DESCRIPTION: usize = 20_000;
/// Сколько символов одного комментария отдаём.
const MAX_COMMENT: usize = 8_000;
/// Длина заголовка в списке задач.
const MAX_SUMMARY: usize = 120;
