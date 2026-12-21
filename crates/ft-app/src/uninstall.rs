//! Удаление приложения.
//!
//! Velopack перед удалением запускает само приложение с `--veloapp-uninstall`
//! ([хук](https://docs.velopack.io/integrating/hooks)): папку установки он
//! снесёт сам, а настройки, кеш и токен лежат в других местах — их убираем
//! здесь.
//!
//! Хук ограничен тридцатью секундами и не показывает окон, поэтому всё
//! делается сразу и без вопросов. Если удалить что-то не вышло (файл занят),
//! это не мешает удалению: папку установки установщик всё равно снесёт.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Сколько ждём, пока работающее приложение закроется.
const QUIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Удаляет всё, что приложение оставило вне папки установки.
pub fn run() {
    ft_log::info("uninstall", "удаление: чистка данных пользователя");
    stop_running_instance();

    for path in removed_paths() {
        remove_tree(&path);
    }

    // Иначе после удаления Windows при следующем входе пыталась бы запустить
    // уже несуществующий файл.
    if let Err(error) = crate::autostart::remove() {
        ft_log::warn("uninstall", format!("автозапуск не удалён: {error}"));
    }

    // Хранилище учётных данных не лежит на диске в виде файлов каталога,
    // поэтому его чистим отдельно.
    crate::secret::clear();
    crate::secret::clear_cloud_token();
    crate::secret::clear_mcp_token();
    ft_log::info("uninstall", "удаление: данные очищены");
}

/// Что удаляется: настройки и кеш.
///
/// Каталог установки (`%LOCALAPPDATA%\FastTracker`) сюда не входит: его
/// удаляет установщик, и вместе с ним уходят `current`, `packages` и
/// `Update.exe`. Внутри него остаются только подкаталоги, которые создало
/// приложение.
pub fn removed_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();

    if let Some(dir) = crate::config::Config::settings_dir() {
        paths.push(dir);
    }
    if let Some(dir) = crate::config::Config::local_dir() {
        paths.push(dir.join("images"));
        paths.push(dir.join("logs"));
        paths.push(dir.join("mcp"));
    }

    paths
}

/// Закрывает работающий экземпляр: иначе файлы заняты и папка не удаляется.
fn stop_running_instance() {
    if !crate::single::is_running() {
        return;
    }

    crate::single::ask_to_quit();
    let deadline = Instant::now() + QUIT_TIMEOUT;
    while Instant::now() < deadline {
        if !crate::single::is_running() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    ft_log::warn(
        "uninstall",
        "работающее приложение не закрылось: удаление продолжится",
    );
}

/// Удаляет каталог, если он есть.
fn remove_tree(path: &Path) {
    match std::fs::remove_dir_all(path) {
        Ok(()) => ft_log::info("uninstall", format!("удалено: {}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => ft_log::warn(
            "uninstall",
            format!("не удалено ({}): {error}", path.display()),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("время идёт вперёд")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ft-uninstall-{name}-{stamp}"));
        std::fs::create_dir_all(dir.join("logs")).expect("каталог создан");
        std::fs::write(dir.join("logs").join("fasttracker.log"), "журнал").expect("файл записан");
        dir
    }

    #[test]
    fn removes_directory_with_files() {
        let dir = temp_dir("tree");
        remove_tree(&dir);
        assert!(!dir.exists(), "каталог удалён вместе с содержимым");
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let dir = std::env::temp_dir().join("ft-uninstall-нет-такого-каталога");
        remove_tree(&dir);
    }

    #[test]
    fn does_not_remove_the_install_directory_itself() {
        let local = crate::config::Config::local_dir();
        for path in removed_paths() {
            assert!(
                path.parent().is_some(),
                "удаляем каталог, а не корень диска"
            );
            assert_ne!(
                Some(&path),
                local.as_ref(),
                "каталог установки удаляет установщик"
            );
        }
    }
}
