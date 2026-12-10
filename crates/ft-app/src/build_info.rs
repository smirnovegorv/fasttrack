//! Сведения о сборке для окна «О программе», `--version` и шапки журнала.
//!
//! Дату и коммит подставляет [`build.rs`](../build.rs): без них по сообщению
//! пользователя невозможно понять, какой билд у него запущен. Версия egui
//! читается из `Cargo.lock` при сборке — своя константа в коде устарела бы
//! при обновлении зависимости.

/// Версия приложения из `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_DATE: &str = env!("FT_BUILD_DATE");
pub const GIT_COMMIT: &str = env!("FT_GIT_COMMIT");
pub const PROFILE: &str = env!("FT_PROFILE");
pub const TARGET: &str = env!("FT_TARGET");
pub const EGUI_VERSION: &str = env!("FT_EGUI_VERSION");

/// Одна строка, по которой видно, что за сборка: её печатает `--version`,
/// пишет журнал и показывает окно «О программе».
pub fn title_line() -> String {
    format!("FastTracker {VERSION} · сборка {BUILD_DATE} · коммит {GIT_COMMIT}")
}

/// Название системы для человека: `windows` → `Windows`.
pub fn os_title() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    }
}

/// Система, архитектура и цель сборки: по ним видно, какой линкер и ABI
/// использовались (это первое, что различается между машинами).
pub fn system_line() -> String {
    format!("{} {} ({TARGET})", os_title(), std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_has_version_date_and_commit() {
        let line = title_line();
        assert!(
            line.starts_with(&format!("FastTracker {VERSION}")),
            "{line}"
        );
        assert!(line.contains("сборка"), "{line}");
        assert!(line.contains("коммит"), "{line}");
    }

    #[test]
    fn build_fields_are_filled() {
        assert!(!BUILD_DATE.is_empty());
        assert!(!GIT_COMMIT.is_empty());
        assert!(PROFILE == "release" || PROFILE == "debug", "{PROFILE}");
        assert!(!TARGET.is_empty());
        assert!(!EGUI_VERSION.is_empty());
    }

    #[test]
    fn system_line_names_the_os() {
        let line = system_line();
        assert!(line.starts_with(os_title()), "{line}");
        assert!(line.contains(std::env::consts::ARCH), "{line}");
    }
}
