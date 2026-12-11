//! Инструменты MCP и правила, которые они соблюдают.
//!
//! Здесь нет ни HTTP, ни окна: всё сводится к [`Api`] и [`AppLink`], поэтому
//! поведение проверяется тестами без сети и без интерфейса.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Local};

use crate::api::Api;
use crate::link::AppLink;

/// Больше этой стороны картинку не отдаём: скриншот 4K иначе съедает
/// контекст целиком.
const MAX_IMAGE_SIDE: u32 = 1600;
/// Картинки крупнее этого размера пережимаем, даже если сторона меньше.
const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024;
/// Сколько символов текстового файла отдаём.
const MAX_FILE_CHARS: usize = 128_000;
/// Сколько записей журнала храним для окна.
const LOG_CAPACITY: usize = 50;
/// Сколько файлов можно приложить одним вызовом.
const MAX_FILES: usize = 10;
/// Предел на один файл. Трекер примет и больше, но 50 МБ — разумная граница
/// для одного вызова: файл целиком читается в память и уходит одним запросом.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Предел на все файлы одного вызова.
const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

pub use args::*;

mod args;
mod helpers;
#[cfg(test)]
mod tests;
mod tools;

/// Что вернул инструмент.
#[derive(Debug, Default)]
pub struct ToolOutcome {
    pub text: String,
    pub images: Vec<ToolImage>,
}

impl ToolOutcome {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
        }
    }
}

/// Картинка в ответе инструмента.
#[derive(Debug)]
pub struct ToolImage {
    pub data: Vec<u8>,
    pub mime: String,
}

/// Ошибка инструмента: её увидит модель, поэтому текст должен быть понятным.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self { message }
    }
}

/// Запись журнала вызовов: окно показывает её в настройках MCP.
#[derive(Clone, Debug)]
pub struct CallRecord {
    pub at: DateTime<Local>,
    pub tool: String,
    pub target: String,
    pub ok: bool,
    pub note: String,
}

/// Состояние, общее для всех запросов сервера.
///
/// Каждый HTTP-запрос получает свой [`Toolbox`], но журнал и очередь записи
/// должны быть одни: иначе два агента не увидят друг друга.
#[derive(Debug, Default)]
pub struct Shared {
    log: Mutex<VecDeque<CallRecord>>,
    writes: Mutex<()>,
}

impl Shared {
    pub fn new() -> Self {
        Self::default()
    }

    /// Последние вызовы, новые сверху.
    pub fn records(&self) -> Vec<CallRecord> {
        let log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.iter().rev().cloned().collect()
    }

    /// Сколько вызовов было с запуска сервера.
    pub fn len(&self) -> usize {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn record(&self, tool: &str, target: String, ok: bool, note: String) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.push_back(CallRecord {
            at: Local::now(),
            tool: tool.to_owned(),
            target,
            ok,
            note,
        });
        while log.len() > LOG_CAPACITY {
            log.pop_front();
        }
    }
}

/// Настройки инструментов.
#[derive(Clone, Debug)]
pub struct ToolOptions {
    /// Запретить правку задач, оставив только чтение.
    pub read_only: bool,
    /// Куда сохранять двоичные вложения, которые нельзя отдать текстом.
    pub download_dir: PathBuf,
}

/// Инструменты одного запроса.
pub struct Toolbox {
    link: Arc<dyn AppLink>,
    api: Arc<dyn Api>,
    options: ToolOptions,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Toolbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toolbox")
            .field("read_only", &self.options.read_only)
            .finish_non_exhaustive()
    }
}
