//! Обновления приложения.
//!
//! Обновлениями занимается Velopack: он знает, куда установлена копия, умеет
//! скачивать только разницу между версиями и перезапускать приложение после
//! замены файлов. Наша часть — спросить ленту релизов на GitHub и показать
//! ответ в интерфейсе.
//!
//! Проверка ничего не ломает, если приложение запущено не из установленной
//! копии (например, `target\release\fasttracker.exe` после `cargo build`):
//! в этом случае Velopack сообщает, что установки нет, и мы просто молчим.

use velopack::sources::GithubSource;
use velopack::{UpdateCheck, UpdateInfo, UpdateManager};

/// Репозиторий, из релизов которого берутся обновления.
pub const REPO_URL: &str = "https://github.com/smirnovegorv/fasttrack";

/// Чем закончилась проверка.
#[derive(Debug)]
pub enum Check {
    /// Вышла новая версия: данные для скачивания.
    Available(Box<UpdateInfo>),
    /// Новых версий нет.
    UpToDate,
    /// Приложение запущено не из установленной копии.
    NotInstalled(String),
}

/// Номер версии, до которой предлагается обновиться.
pub fn version(info: &UpdateInfo) -> String {
    info.TargetFullRelease.Version.clone()
}

/// Спрашивает у GitHub, вышла ли новая версия.
pub fn check() -> Result<Check, String> {
    let Some(manager) = manager() else {
        return Ok(Check::NotInstalled(
            "приложение запущено не из установленной копии".to_owned(),
        ));
    };

    match manager.check_for_updates() {
        Ok(UpdateCheck::UpdateAvailable(info)) => Ok(Check::Available(info)),
        Ok(_) => Ok(Check::UpToDate),
        Err(error) => Err(format!("проверка обновлений: {error}")),
    }
}

/// Скачивает обновление и перезапускает приложение.
///
/// Успешный вызов не возвращается: Velopack запускает установку и завершает
/// процесс, чтобы заменить файлы на диске.
pub fn install(info: &UpdateInfo) -> Result<(), String> {
    let Some(manager) = manager() else {
        return Err("приложение запущено не из установленной копии".to_owned());
    };

    manager
        .download_updates(info, None)
        .map_err(|error| format!("скачивание обновления: {error}"))?;
    manager
        .apply_updates_and_restart(info)
        .map_err(|error| format!("установка обновления: {error}"))
}

/// Менеджер обновлений или `None`, если приложение не установлено.
///
/// Ошибку создания менеджера не показываем: чаще всего это обычный запуск
/// из исходников, а не сбой. Причину пишем в журнал — её видно в окне журнала.
fn manager() -> Option<UpdateManager> {
    // Токен GitHub не нужен: репозиторий публичный, анонимных запросов
    // хватает с запасом.
    let source = GithubSource::new(REPO_URL, None, false);
    match UpdateManager::new(source, None, None) {
        Ok(manager) => Some(manager),
        Err(error) => {
            ft_log::debug("updates", format!("обновления недоступны: {error}"));
            None
        }
    }
}
