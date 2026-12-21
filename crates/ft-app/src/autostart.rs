//! Автозапуск FastTracker при входе в Windows.
//!
//! Windows запускает программы из раздела реестра текущего пользователя
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`: права администратора
//! для этого не нужны. У нас там одно значение `FastTracker` с полным путём
//! к исполняемому файлу в кавычках — путь установки может содержать пробелы.
//!
//! Источник истины — поле `autostart` в `config.json`. При запуске запись
//! реестра приводится к настройке: включённая обновляет путь после переноса
//! или обновления приложения, выключенная удаляет только наше значение и не
//! трогает чужие записи в разделе `Run`.

use std::path::Path;

/// Раздел реестра с программами, запускаемыми при входе пользователя.
#[cfg_attr(not(windows), allow(dead_code))]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Имя нашего значения в разделе `Run`.
#[cfg_attr(not(windows), allow(dead_code))]
const VALUE_NAME: &str = "FastTracker";

/// Команда для раздела `Run`: полный путь в кавычках, без аргументов.
pub fn startup_command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// Куда пишется запись автозапуска. Отделено от реестра, чтобы поведение
/// включения и выключения проверялось тестами, не меняя настройки машины.
trait RunEntries {
    fn set(&mut self, command: &str) -> Result<(), String>;
    fn remove(&mut self) -> Result<(), String>;
}

fn apply_to(store: &mut impl RunEntries, enabled: bool, exe: &Path) -> Result<(), String> {
    if enabled {
        store.set(&startup_command(exe))
    } else {
        store.remove()
    }
}

/// Включает или выключает автозапуск при входе в Windows.
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut registry = RegistryRun { path: RUN_KEY };
        if enabled {
            let exe = std::env::current_exe()
                .map_err(|error| format!("не удалось определить путь к приложению: {error}"))?;
            apply_to(&mut registry, true, &exe)
        } else {
            registry.remove()
        }
    }

    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("автозапуск поддерживается только в Windows".to_owned())
    }
}

/// Убирает запись автозапуска при удалении приложения.
pub fn remove() -> Result<(), String> {
    set_enabled(false)
}

#[cfg(windows)]
struct RegistryRun<'a> {
    path: &'a str,
}

#[cfg(windows)]
impl RunEntries for RegistryRun<'_> {
    fn set(&mut self, command: &str) -> Result<(), String> {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey_with_flags(self.path, KEY_SET_VALUE)
            .map_err(|error| format!("не удалось открыть раздел автозагрузки: {error}"))?;
        key.set_value(VALUE_NAME, &command)
            .map_err(|error| format!("не удалось записать автозагрузку: {error}"))
    }

    fn remove(&mut self) -> Result<(), String> {
        use std::io::ErrorKind;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(self.path, KEY_SET_VALUE) {
            Ok(key) => key,
            // Раздела нет — значит, и нашей записи в нём нет.
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!("не удалось открыть раздел автозагрузки: {error}"));
            }
        };

        match key.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            // Настройка уже выключена: повторное удаление не ошибка.
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("не удалось удалить автозагрузку: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeRun {
        command: Option<String>,
        error: Option<&'static str>,
    }

    impl RunEntries for FakeRun {
        fn set(&mut self, command: &str) -> Result<(), String> {
            if let Some(error) = self.error {
                return Err(error.to_owned());
            }
            self.command = Some(command.to_owned());
            Ok(())
        }

        fn remove(&mut self) -> Result<(), String> {
            if let Some(error) = self.error {
                return Err(error.to_owned());
            }
            self.command = None;
            Ok(())
        }
    }

    fn exe_with_spaces() -> &'static Path {
        Path::new(r"C:\Program Files\Fast Tracker\fasttracker.exe")
    }

    #[test]
    fn startup_command_quotes_the_full_executable_path() {
        assert_eq!(
            startup_command(exe_with_spaces()),
            r#""C:\Program Files\Fast Tracker\fasttracker.exe""#
        );
    }

    #[test]
    fn enabling_writes_the_command_and_disabling_removes_it() {
        let mut run = FakeRun::default();

        apply_to(&mut run, true, exe_with_spaces()).expect("включение");
        assert_eq!(
            run.command.as_deref(),
            Some(r#""C:\Program Files\Fast Tracker\fasttracker.exe""#)
        );

        apply_to(&mut run, false, exe_with_spaces()).expect("выключение");
        assert!(run.command.is_none(), "выключение убирает запись");
    }

    #[test]
    fn enabling_again_refreshes_the_path_after_the_app_moves() {
        let mut run = FakeRun::default();
        apply_to(
            &mut run,
            true,
            Path::new(r"C:\Users\test\AppData\Local\FastTracker\old\fasttracker.exe"),
        )
        .expect("первая запись");

        apply_to(&mut run, true, exe_with_spaces()).expect("обновление пути");
        assert_eq!(
            run.command.as_deref(),
            Some(r#""C:\Program Files\Fast Tracker\fasttracker.exe""#)
        );
    }

    #[test]
    fn registry_errors_reach_the_settings_window() {
        let mut run = FakeRun {
            error: Some("нет доступа к реестру"),
            ..FakeRun::default()
        };

        assert_eq!(
            apply_to(&mut run, true, exe_with_spaces()),
            Err("нет доступа к реестру".to_owned())
        );
        assert_eq!(
            apply_to(&mut run, false, exe_with_spaces()),
            Err("нет доступа к реестру".to_owned())
        );
    }

    #[cfg(windows)]
    #[test]
    fn real_registry_adapter_roundtrips_in_a_temporary_key() {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("время идёт")
            .as_nanos();
        let path = format!(
            r"Software\FastTracker-autostart-test-{}-{stamp}",
            std::process::id()
        );
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let mut registry = RegistryRun { path: &path };

        // Удаление отсутствующей записи идемпотентно.
        let missing = registry.remove();

        let expected = startup_command(exe_with_spaces());
        let written = registry.set(&expected);
        let stored = hkcu
            .open_subkey(&path)
            .and_then(|key| key.get_value::<String, _>(VALUE_NAME));
        let removed = registry.remove();
        let after_remove = hkcu
            .open_subkey(&path)
            .and_then(|key| key.get_value::<String, _>(VALUE_NAME));
        let removed_again = registry.remove();
        let _ = hkcu.delete_subkey_all(&path);

        missing.expect("отсутствующей записи нет — выключение не ошибка");
        written.expect("запись в тестовый ключ");
        assert_eq!(stored.as_deref().ok(), Some(expected.as_str()));
        removed.expect("удаление тестовой записи");
        assert!(after_remove.is_err(), "после выключения значения нет");
        removed_again.expect("повторное выключение не ошибка");
    }
}
