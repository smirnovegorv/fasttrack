//! Системные настройки Windows, важные для оформления и доступности.
//!
//! Размер текста Windows («Специальные возможности» → «Размер текста») — это
//! не масштаб экрана: он задаётся отдельно и не приходит через DPI. Поэтому
//! читаем его из реестра и применяем как общий масштаб интерфейса. Там же
//! лежит признак контрастной схемы и её цвета.
//!
//! Реестр читается через `winreg`, без собственного FFI: в проекте запрещён
//! `unsafe`. На других системах настройки остаются значениями по умолчанию.

use eframe::egui::Color32;

/// Размер текста по умолчанию, проценты.
pub const DEFAULT_TEXT_SCALE: u32 = 100;

/// Системные цвета контрастной схемы Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SystemColors {
    pub window: Option<Color32>,
    pub window_text: Option<Color32>,
    pub highlight: Option<Color32>,
    pub highlight_text: Option<Color32>,
    pub gray_text: Option<Color32>,
    pub button_face: Option<Color32>,
    pub hot_tracking: Option<Color32>,
}

/// Что Windows сообщает о размере текста и контрастности.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemSettings {
    /// Размер текста в процентах: 100 — обычный, 225 — максимальный.
    pub text_scale_percent: u32,
    /// Включена ли контрастная схема.
    pub high_contrast: bool,
    /// Цвета контрастной схемы; без неё пусты.
    pub colors: SystemColors,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            text_scale_percent: DEFAULT_TEXT_SCALE,
            high_contrast: false,
            colors: SystemColors::default(),
        }
    }
}

impl SystemSettings {
    /// Во сколько раз увеличить интерфейс относительно обычного.
    pub fn scale_factor(&self) -> f32 {
        self.text_scale_percent as f32 / 100.0
    }
}

/// Читает текущие системные настройки.
///
/// Отсутствие ключей или ошибка доступа — не ошибка приложения: остаются
/// значения по умолчанию.
pub fn read() -> SystemSettings {
    read_registry()
}

#[cfg(windows)]
fn read_registry() -> SystemSettings {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut settings = SystemSettings::default();

    if let Ok(key) = hkcu.open_subkey(r"Software\Microsoft\Accessibility") {
        if let Some(raw) = read_text(&key, "TextScaleFactor") {
            if let Some(percent) = parse_text_scale(&raw) {
                settings.text_scale_percent = percent;
            }
        }
    }

    if let Ok(key) = hkcu.open_subkey(r"Control Panel\Accessibility\HighContrast") {
        if let Some(raw) = read_text(&key, "Flags") {
            settings.high_contrast = parse_high_contrast(&raw);
        }
    }

    if settings.high_contrast {
        if let Ok(key) = hkcu.open_subkey(r"Control Panel\Colors") {
            settings.colors = SystemColors {
                window: read_color(&key, "Window"),
                window_text: read_color(&key, "WindowText"),
                highlight: read_color(&key, "Highlight"),
                highlight_text: read_color(&key, "HighlightText"),
                gray_text: read_color(&key, "GrayText"),
                button_face: read_color(&key, "ButtonFace"),
                hot_tracking: read_color(&key, "HotTrackingColor"),
            };
        }
    }

    settings
}

#[cfg(windows)]
fn read_text(key: &winreg::RegKey, name: &str) -> Option<String> {
    key.get_value::<String, _>(name).ok().or_else(|| {
        key.get_value::<u32, _>(name)
            .ok()
            .map(|value| value.to_string())
    })
}

#[cfg(windows)]
fn read_color(key: &winreg::RegKey, name: &str) -> Option<Color32> {
    let text = read_text(key, name)?;
    let [r, g, b] = parse_rgb(&text)?;
    Some(Color32::from_rgb(r, g, b))
}

#[cfg(not(windows))]
fn read_registry() -> SystemSettings {
    SystemSettings::default()
}

/// Разбирает значение `TextScaleFactor`.
///
/// Windows хранит проценты строкой от 100 до 225. Всё остальное считаем
/// неизвестным, чтобы не увеличивать интерфейс случайным числом.
pub fn parse_text_scale(raw: &str) -> Option<u32> {
    let value: u32 = raw.trim().parse().ok()?;
    (100..=225).contains(&value).then_some(value)
}

/// Включена ли контрастная схема по значению `Flags`.
///
/// Младший бит — `HCF_HIGHCONTRASTON`; остальные биты описывают поведение
/// схемы и нас не касаются.
pub fn parse_high_contrast(raw: &str) -> bool {
    raw.trim().parse::<u32>().is_ok_and(|flags| flags & 1 != 0)
}

/// Разбирает цвет Windows вида `255 0 128`.
pub fn parse_rgb(raw: &str) -> Option<[u8; 3]> {
    let mut parts = raw.split_whitespace();
    let r = parts.next()?.parse().ok()?;
    let g = parts.next()?.parse().ok()?;
    let b = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some([r, g, b])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_scale_accepts_windows_range() {
        assert_eq!(parse_text_scale("100"), Some(100));
        assert_eq!(parse_text_scale("125"), Some(125));
        assert_eq!(parse_text_scale("225"), Some(225));
        assert_eq!(parse_text_scale(" 150 "), Some(150));
    }

    #[test]
    fn text_scale_rejects_nonsense() {
        assert_eq!(parse_text_scale(""), None);
        assert_eq!(parse_text_scale("нет"), None);
        assert_eq!(parse_text_scale("99"), None);
        assert_eq!(parse_text_scale("226"), None);
        assert_eq!(parse_text_scale("-125"), None);
    }

    #[test]
    fn high_contrast_is_the_lowest_flag() {
        assert!(parse_high_contrast("127"));
        assert!(parse_high_contrast("1"));
        assert!(!parse_high_contrast("126"));
        assert!(!parse_high_contrast("0"));
        assert!(!parse_high_contrast(""));
        assert!(!parse_high_contrast("не число"));
    }

    #[test]
    fn rgb_is_three_eight_bit_channels() {
        assert_eq!(parse_rgb("255 255 255"), Some([255, 255, 255]));
        assert_eq!(parse_rgb(" 0\t0 0 "), Some([0, 0, 0]));
        assert_eq!(parse_rgb("10 20 30 40"), None);
        assert_eq!(parse_rgb("10 20"), None);
        assert_eq!(parse_rgb("10 20 300"), None);
        assert_eq!(parse_rgb(""), None);
    }

    #[test]
    fn scale_factor_is_percent_over_hundred() {
        let settings = SystemSettings {
            text_scale_percent: 125,
            ..SystemSettings::default()
        };
        assert!((settings.scale_factor() - 1.25).abs() < f32::EPSILON);
    }
}
