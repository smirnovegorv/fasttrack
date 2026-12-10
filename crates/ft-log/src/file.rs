//! Файл журнала: дозапись и ротация по размеру.
//!
//! Файл нужен, чтобы ошибки пережили перезапуск: в памяти буфер живёт только
//! до закрытия окна. Ротация простая, по размеру: один большой файл неудобно
//! пересылать, а вечная дозапись рано или поздно займёт диск.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Строка журнала дописывается сразу: если приложение упадёт, запись о
/// падении уже будет на диске.
#[derive(Debug)]
pub struct FileSink {
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
    /// Сколько прошлых файлов сохраняем рядом (`fasttracker.1.log` и дальше).
    keep: usize,
}

impl FileSink {
    /// Открывает файл на дозапись, создавая каталог при необходимости.
    pub fn open(path: impl Into<PathBuf>, max_bytes: u64, keep: usize) -> io::Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata().map(|meta| meta.len()).unwrap_or(0);

        Ok(Self {
            path,
            file,
            written,
            max_bytes: max_bytes.max(1),
            keep: keep.max(1),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Дописывает строку, при необходимости прокрутив файл.
    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.written >= self.max_bytes {
            self.rotate()?;
        }

        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\r\n")?;
        self.file.flush()?;
        self.written += line.len() as u64 + 2;

        Ok(())
    }

    /// Сдвигает прошлые файлы и начинает новый.
    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;

        let oldest = rotated_path(&self.path, self.keep);
        if oldest.exists() {
            std::fs::remove_file(&oldest)?;
        }

        for index in (1..self.keep).rev() {
            let from = rotated_path(&self.path, index);
            if from.exists() {
                std::fs::rename(from, rotated_path(&self.path, index + 1))?;
            }
        }

        if self.path.exists() {
            std::fs::rename(&self.path, rotated_path(&self.path, 1))?;
        }

        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written = 0;

        Ok(())
    }
}

/// Имя прошлого файла: `fasttracker.log` → `fasttracker.1.log`.
fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("fasttracker");
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("log");

    path.with_file_name(format!("{stem}.{index}.{extension}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("время идёт")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ft-log-{name}-{stamp}"));
        std::fs::create_dir_all(&dir).expect("каталог создан");
        dir
    }

    fn long_line() -> String {
        "ERROR http: очень длинная строка журнала, проверяющая ротацию по размеру".to_owned()
    }

    #[test]
    fn writes_lines_to_file() {
        let dir = temp_dir("write");
        let path = dir.join("fasttracker.log");
        let mut sink = FileSink::open(&path, 10_000, 2).expect("файл открыт");

        sink.write_line("первая").expect("записано");
        sink.write_line("вторая").expect("записано");

        let text = std::fs::read_to_string(&path).expect("файл прочитан");
        assert!(text.contains("первая\r\nвторая\r\n"), "{text:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rotates_when_size_exceeded() {
        let dir = temp_dir("rotate");
        let path = dir.join("fasttracker.log");
        let mut sink = FileSink::open(&path, 60, 2).expect("файл открыт");

        for _ in 0..8 {
            sink.write_line(&long_line()).expect("записано");
        }

        assert!(path.exists(), "текущий файл на месте");
        assert!(rotated_path(&path, 1).exists(), "прошлый файл сохранён");
        assert!(!rotated_path(&path, 3).exists(), "больше keep не храним");

        let current = std::fs::read_to_string(&path).expect("файл прочитан");
        assert!(
            current.len() < 200,
            "после ротации размер снова небольшой: {}",
            current.len()
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reopens_in_append_mode() {
        let dir = temp_dir("append");
        let path = dir.join("fasttracker.log");
        FileSink::open(&path, 10_000, 2)
            .expect("файл открыт")
            .write_line("до перезапуска")
            .expect("записано");

        let mut sink = FileSink::open(&path, 10_000, 2).expect("файл открыт снова");
        sink.write_line("после перезапуска").expect("записано");

        let text = std::fs::read_to_string(&path).expect("файл прочитан");
        assert!(text.contains("до перезапуска"));
        assert!(text.contains("после перезапуска"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
