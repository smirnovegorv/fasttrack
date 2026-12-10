//! Запуск журнала: файл, уровень, перехват паники и отметка о запуске.
//!
//! В release-сборке нет консоли, поэтому `eprintln!` не видит никто. Здесь
//! журнал получает файл на диске, а паника — запись в нём. Отметка о запуске
//! нужна для второго случая: если процесс убили или он упал, при следующем
//! старте в журнале и в окне видно, что прошлый запуск не завершился.

use std::path::Path;
use std::sync::OnceLock;

use ft_log::Level;

use crate::build_info;
use crate::config::Config;

/// Файл отметки о текущем запуске.
const MARKER: &str = "running";

/// Запуск, который не завершился: отметка осталась с прошлого раза.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaleRun {
    pub pid: u32,
    pub started: String,
}

impl StaleRun {
    /// Текст для строки состояния: коротко, но с временем и процессом.
    pub fn message(&self) -> String {
        if self.started.is_empty() {
            format!(
                "Прошлый запуск завершился аварийно (процесс {}). Журнал — в меню «⋯»",
                self.pid
            )
        } else {
            format!(
                "Прошлый запуск ({}) завершился аварийно. Журнал — в меню «⋯»",
                self.started
            )
        }
    }
}

static STALE: OnceLock<Option<StaleRun>> = OnceLock::new();

/// Настраивает журнал, перехват паники и пишет шапку запуска.
///
/// Вызывается в самом начале `main`: если что-то случится до открытия окна,
/// это уже будет записано.
pub fn init() {
    let level = ft_log::level_from_env().unwrap_or(if cfg!(debug_assertions) {
        Level::Debug
    } else {
        Level::Info
    });

    let mut file_error = None;
    match Config::log_file() {
        Some(path) => {
            if let Err(error) = ft_log::init(level, Some(path.clone())) {
                file_error = Some(format!("{}: {error}", path.display()));
                // Без файла журнал всё равно нужен: он ещё покажет ошибки в окне.
                let _ = ft_log::init(level, None);
            }
        }
        None => {
            let _ = ft_log::init(level, None);
        }
    }

    install_panic_hook();

    ft_log::info("app", build_info::title_line());
    ft_log::info(
        "app",
        format!(
            "система: {} · egui {}",
            build_info::system_line(),
            build_info::EGUI_VERSION
        ),
    );
    if let Some(path) = Config::default_path() {
        ft_log::info("app", format!("настройки: {}", path.display()));
    }
    if let Some(path) = Config::cache_dir() {
        ft_log::info("app", format!("кеш картинок: {}", path.display()));
    }
    if let Some(error) = file_error {
        ft_log::warn("journal", format!("файл журнала не открыт: {error}"));
    } else if let Some(path) = ft_log::file_path() {
        ft_log::info("app", format!("журнал: {}", path.display()));
    }
}

/// Отмечает начало запуска окна и сообщает, чем закончился прошлый.
pub fn begin_run() -> Option<StaleRun> {
    let stale = Config::log_dir().and_then(|dir| begin(&dir));
    let _ = STALE.set(stale.clone());

    match &stale {
        Some(run) => ft_log::warn(
            "app",
            format!("прошлый запуск не завершился: {}", run.message()),
        ),
        None => ft_log::info("app", "режим: окно"),
    }

    stale
}

/// Снимает отметку о запуске: приложение закрылось штатно.
pub fn finish_run() {
    if let Some(dir) = Config::log_dir() {
        finish(&dir);
    }
}

/// Чем закончился прошлый запуск, если он не завершился.
pub fn stale_run() -> Option<&'static StaleRun> {
    STALE.get().and_then(Option::as_ref)
}

/// Начинает запуск в каталоге: читает прошлую отметку и ставит новую.
fn begin(dir: &Path) -> Option<StaleRun> {
    let path = dir.join(MARKER);
    let stale = read_marker(&path);

    if std::fs::create_dir_all(dir).is_err() {
        return stale;
    }
    if let Err(error) = std::fs::write(&path, marker_text()) {
        ft_log::warn("app", format!("отметка о запуске не записана: {error}"));
    }

    stale
}

/// Убирает отметку; отсутствие файла — норма (запуск без окна).
fn finish(dir: &Path) {
    match std::fs::remove_file(dir.join(MARKER)) {
        Ok(()) => ft_log::info("app", "приложение закрыто"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => ft_log::warn("app", format!("отметка о запуске не удалена: {error}")),
    }
}

fn marker_text() -> String {
    format!(
        "pid={}\nstarted={}\n",
        std::process::id(),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    )
}

fn read_marker(path: &Path) -> Option<StaleRun> {
    let text = std::fs::read_to_string(path).ok()?;

    let mut pid = 0;
    let mut started = String::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("pid=") {
            pid = value.trim().parse().unwrap_or(0);
        }
        if let Some(value) = line.strip_prefix("started=") {
            started = value.trim().to_owned();
        }
    }

    // Даже испорченная отметка значит, что запуск не был закрыт штатно.
    Some(StaleRun { pid, started })
}

/// Пишет панику в журнал, не отменяя обычный вывод (он нужен в debug-сборке).
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ft_log::error("panic", panic_message(info));
        previous(info);
    }));
}

fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = if let Some(text) = info.payload().downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = info.payload().downcast_ref::<String>() {
        text.clone()
    } else {
        "паника без сообщения".to_owned()
    };

    match info.location() {
        Some(location) => format!(
            "{message} ({}:{}:{})",
            location.file(),
            location.line(),
            location.column()
        ),
        None => message,
    }
}

/// Каталог для тестов: уникальный, чтобы тесты не мешали друг другу.
#[cfg(test)]
fn temp_dir(name: &str) -> std::path::PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("время идёт")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("ft-run-{name}-{stamp}"));
    std::fs::create_dir_all(&dir).expect("каталог создан");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_start_has_no_stale_run() {
        let dir = temp_dir("first");
        assert_eq!(begin(&dir), None);
        assert!(dir.join(MARKER).exists(), "отметка поставлена");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unfinished_run_is_reported_once() {
        let dir = temp_dir("stale");
        assert_eq!(begin(&dir), None, "первый запуск чистый");

        let stale = begin(&dir).expect("прошлый запуск не завершился");
        assert_eq!(stale.pid, std::process::id());
        assert!(!stale.started.is_empty());

        finish(&dir);
        assert_eq!(begin(&dir), None, "штатно закрытый запуск не считается");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn broken_marker_still_counts_as_crash() {
        let dir = temp_dir("broken");
        std::fs::write(dir.join(MARKER), "мусор").expect("файл записан");

        let stale = begin(&dir).expect("испорченная отметка — тоже след запуска");
        assert_eq!(stale.pid, 0);
        assert!(stale.message().contains("аварийно"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn finish_without_marker_is_quiet() {
        let dir = temp_dir("quiet");
        finish(&dir);
        assert!(!dir.join(MARKER).exists());
        std::fs::remove_dir_all(&dir).ok();
    }
}
