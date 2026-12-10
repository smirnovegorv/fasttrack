//! Журнал приложения.
//!
//! В release-сборке окно запускается без консоли (`windows_subsystem`), поэтому
//! `eprintln!` пользователь не увидит никогда. Журнал — единственное место, где
//! видны ошибки сети, отказы API и сбои записи настроек.
//!
//! Устройство простое: кольцевой буфер в памяти для окна, файл на диске для
//! истории и маскирование секретов на входе. Уровень задаётся переменной
//! `FASTTRACKER_LOG` (`error`, `warn`, `info`, `debug`).
//!
//! Глобальный журнал один на процесс, но рядом есть [`Journal`] — отдельный
//! экземпляр для тестов, чтобы они не мешали друг другу.

pub mod file;
pub mod journal;
pub mod redact;

use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

pub use file::FileSink;
pub use journal::{export, Entry, Journal, Level, DEFAULT_CAPACITY};
pub use redact::redact;

/// Переменная окружения с уровнем журнала.
pub const ENV: &str = "FASTTRACKER_LOG";

/// Размер файла, после которого он прокручивается.
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Сколько прошлых файлов журнала держим рядом.
pub const ROTATED_FILES: usize = 3;

static JOURNAL: OnceLock<Mutex<Journal>> = OnceLock::new();
static SINK: Mutex<Option<FileSink>> = Mutex::new(None);

fn journal() -> &'static Mutex<Journal> {
    JOURNAL.get_or_init(|| Mutex::new(Journal::new(DEFAULT_CAPACITY)))
}

/// Задаёт уровень и, если дан путь, файл журнала.
///
/// Ошибку открытия файла возвращает вызывающему: записать её в журнал нельзя,
/// пока журнал не настроен, а терять причину не хочется.
pub fn init(level: Level, path: Option<PathBuf>) -> io::Result<()> {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set_level(level);

    let mut sink = SINK.lock().unwrap_or_else(PoisonError::into_inner);
    *sink = match path {
        Some(path) => Some(FileSink::open(path, MAX_FILE_BYTES, ROTATED_FILES)?),
        None => None,
    };

    Ok(())
}

/// Уровень из переменной окружения.
pub fn level_from_env() -> Option<Level> {
    std::env::var(ENV).ok().as_deref().and_then(Level::parse)
}

pub fn level() -> Level {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .level()
}

pub fn set_level(level: Level) {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .set_level(level);
}

/// Путь файла журнала, если он открыт.
pub fn file_path() -> Option<PathBuf> {
    SINK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|sink| sink.path().to_path_buf())
}

/// Добавляет запись и дописывает её в файл.
///
/// Текст маскируется здесь, а не в вызывающем коде: так одна проверка отвечает
/// за все записи сразу.
pub fn record(level: Level, target: &str, text: &str) {
    let text = redact(text);
    let entry = journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .record(level, target, &text);

    let Some(entry) = entry else {
        return;
    };

    let mut sink = SINK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(sink) = sink.as_mut() {
        // Ошибку записи в файл показать негде: журнал и есть последнее место.
        let _ = sink.write_line(&entry.line());
    }
}

pub fn error(target: &str, text: impl AsRef<str>) {
    record(Level::Error, target, text.as_ref());
}

pub fn warn(target: &str, text: impl AsRef<str>) {
    record(Level::Warn, target, text.as_ref());
}

pub fn info(target: &str, text: impl AsRef<str>) {
    record(Level::Info, target, text.as_ref());
}

pub fn debug(target: &str, text: impl AsRef<str>) {
    record(Level::Debug, target, text.as_ref());
}

/// Все записи буфера.
pub fn all() -> Vec<Entry> {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .all()
}

/// Записи новее указанного номера.
pub fn since(after: u64) -> Vec<Entry> {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .since(after)
}

pub fn clear() {
    journal()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Глобальный журнал общий на процесс, поэтому проверки, которые его
    /// настраивают, собраны в один тест: иначе они гонялись бы за уровень друг
    /// друга при параллельном запуске.
    #[test]
    fn global_journal_filters_and_masks() {
        init(Level::Info, None).expect("журнал настроен");

        record(Level::Info, "test", "токен в тексте: token=secret-value");
        let entries = all();
        assert!(
            entries.iter().any(|entry| entry.text.contains("token=***")),
            "секрет замаскирован при записи"
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.text.contains("secret-value")),
            "значение не попало в буфер"
        );

        let before = all().len();
        record(Level::Debug, "test", "подробность, которую не сохраняем");
        assert_eq!(all().len(), before, "отладка отфильтрована уровнем");

        set_level(Level::Debug);
        record(
            Level::Debug,
            "test",
            "подробность, которую теперь сохраняем",
        );
        assert_eq!(all().len(), before + 1);
    }
}
