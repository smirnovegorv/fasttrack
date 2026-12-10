//! Записи журнала и кольцевой буфер.
//!
//! Буфер живёт в памяти и переживает только один запуск: он нужен, чтобы
//! показать последние сообщения в окне. Долгая история — в файле журнала.

use std::collections::VecDeque;

use chrono::{DateTime, Local};

/// Сколько записей держим в памяти. Больше пользователь всё равно не
/// просматривает, а каждая запись — это текст запроса или ошибки.
pub const DEFAULT_CAPACITY: usize = 2000;

/// Важность записи.
///
/// Порядок — по убыванию важности (`Error < Warn < Info < Debug`), поэтому
/// сравнение «запись не важнее порога» работает как обычное `<=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    /// Метка в файле и в выгруженном журнале: по ней удобно искать глазами
    /// и `findstr`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }

    /// Название для интерфейса.
    pub const fn title(self) -> &'static str {
        match self {
            Self::Error => "Ошибки",
            Self::Warn => "Предупреждения",
            Self::Info => "Сообщения",
            Self::Debug => "Отладка",
        }
    }

    /// Разбирает уровень из строки: так задаётся `FASTTRACKER_LOG=debug`.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "error" | "err" | "ошибка" | "ошибки" => Some(Self::Error),
            "warn" | "warning" | "предупреждение" => Some(Self::Warn),
            "info" | "информация" | "сообщения" => Some(Self::Info),
            "debug" | "отладка" | "всё" | "все" => Some(Self::Debug),
            _ => None,
        }
    }
}

/// Одна запись журнала.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Номер по порядку: по нему окно забирает только новые записи.
    pub id: u64,
    pub at: DateTime<Local>,
    pub level: Level,
    /// Источник записи: `http`, `config`, `tray`, `math`…
    pub target: String,
    pub text: String,
}

impl Entry {
    /// Строка для файла и выгруженного журнала: дата, время, уровень, источник.
    pub fn line(&self) -> String {
        format!(
            "{} {} {}: {}",
            self.at.format("%Y-%m-%d %H:%M:%S%.3f"),
            self.level.tag(),
            self.target,
            self.text
        )
    }

    /// Время без даты — для окна: там все записи одного запуска.
    pub fn clock(&self) -> String {
        self.at.format("%H:%M:%S%.3f").to_string()
    }
}

/// Кольцевой буфер записей вместе с порогом важности.
///
/// Экземпляр создаётся отдельно от глобального журнала: так правила буфера
/// проверяются тестами, не мешая другим тестам того же процесса.
#[derive(Debug)]
pub struct Journal {
    entries: VecDeque<Entry>,
    next_id: u64,
    capacity: usize,
    level: Level,
}

impl Journal {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            next_id: 1,
            capacity: capacity.max(1),
            level: Level::Info,
        }
    }

    /// Порог: записи важнее него не сохраняются.
    pub fn level(&self) -> Level {
        self.level
    }

    pub fn set_level(&mut self, level: Level) {
        self.level = level;
    }

    /// Добавляет запись. `None` — запись отфильтрована порогом.
    pub fn record(&mut self, level: Level, target: &str, text: &str) -> Option<Entry> {
        if level > self.level {
            return None;
        }

        let entry = Entry {
            id: self.next_id,
            at: Local::now(),
            level,
            target: target.to_owned(),
            text: text.to_owned(),
        };
        self.next_id += 1;

        if self.entries.len() == self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());

        Some(entry)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Все записи в порядке добавления.
    pub fn all(&self) -> Vec<Entry> {
        self.entries.iter().cloned().collect()
    }

    /// Записи новее `after` — их окно ещё не показывало.
    pub fn since(&self, after: u64) -> Vec<Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.id > after)
            .cloned()
            .collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Текст для выгрузки: по строке на запись, концы строк Windows.
///
/// Журнал выгружают в «Блокнот», а он понимает только `\r\n`.
pub fn export(entries: &[Entry]) -> String {
    let mut text = String::with_capacity(entries.len() * 120);
    for entry in entries {
        text.push_str(&entry.line());
        text.push_str("\r\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_drops_oldest() {
        let mut journal = Journal::new(3);
        for index in 1..=5 {
            journal.record(Level::Info, "test", &format!("запись {index}"));
        }

        let entries = journal.all();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].text, "запись 3");
        assert_eq!(entries[2].text, "запись 5");
        assert_eq!(entries[2].id, 5, "номера не сбрасываются при вытеснении");
    }

    #[test]
    fn threshold_filters_less_important() {
        let mut journal = Journal::new(10);
        journal.set_level(Level::Warn);

        assert!(journal.record(Level::Debug, "t", "шум").is_none());
        assert!(journal.record(Level::Info, "t", "сведения").is_none());
        assert!(journal.record(Level::Warn, "t", "внимание").is_some());
        assert!(journal.record(Level::Error, "t", "беда").is_some());
        assert_eq!(journal.len(), 2);
    }

    #[test]
    fn since_returns_only_new_entries() {
        let mut journal = Journal::new(10);
        journal.record(Level::Info, "t", "первая");
        let first = journal.all()[0].id;

        journal.record(Level::Info, "t", "вторая");
        let new = journal.since(first);
        assert_eq!(new.len(), 1);
        assert_eq!(new[0].text, "вторая");
    }

    #[test]
    fn line_has_date_level_and_target() {
        let mut journal = Journal::new(1);
        let entry = journal
            .record(Level::Error, "http", "Не удалось открыть доску")
            .expect("запись");

        let line = entry.line();
        assert!(
            line.contains("ERROR http: Не удалось открыть доску"),
            "{line}"
        );
        assert_eq!(line.len(), line.trim_end().len());
    }

    #[test]
    fn export_uses_windows_line_endings() {
        let mut journal = Journal::new(2);
        journal.record(Level::Info, "t", "одна");
        journal.record(Level::Warn, "t", "две");

        let text = export(&journal.all());
        assert_eq!(text.lines().count(), 2);
        assert!(text.contains("\r\n"), "блокнот ждёт \\r\\n");
        assert!(text.ends_with("\r\n"));
    }

    #[test]
    fn levels_parse_from_env_values() {
        assert_eq!(Level::parse("DEBUG"), Some(Level::Debug));
        assert_eq!(Level::parse(" warn "), Some(Level::Warn));
        assert_eq!(Level::parse("ошибки"), Some(Level::Error));
        assert_eq!(Level::parse("болтовня"), None);
    }

    #[test]
    fn severity_order_is_stable() {
        assert!(Level::Error < Level::Warn);
        assert!(Level::Warn < Level::Info);
        assert!(Level::Info < Level::Debug);
    }

    #[test]
    fn clear_empties_buffer_but_keeps_numbering() {
        let mut journal = Journal::new(10);
        journal.record(Level::Info, "t", "была");
        journal.clear();
        assert!(journal.is_empty());

        let entry = journal.record(Level::Info, "t", "новая").expect("запись");
        assert!(entry.id > 1, "номер продолжает расти после очистки");
    }
}
