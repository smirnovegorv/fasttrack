//! Оформление: палитра, шрифты, стиль виджетов.
//!
//! Палитра хранится не константами, а в активном наборе текущей нити
//! интерфейса: при смене темы цвета должны меняться на ходу, без перезапуска
//! окна. Код отрисовки читает цвета через функции [`TEXT`], [`BG`] и т. п.;
//! это позволяет держать имена цветов в одном месте, но брать их из
//! выбранной темы.

#![allow(non_snake_case)]

use std::cell::Cell;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Vec2,
};

use crate::config::SavedTheme;
use crate::system::{SystemColors, SystemSettings};

impl SavedTheme {
    /// Как эту настройку понимает egui.
    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::System => egui::ThemePreference::System,
            Self::Light => egui::ThemePreference::Light,
            Self::Dark => egui::ThemePreference::Dark,
        }
    }
}

/// Цвета одного оформления.
///
/// Копируется целиком и хранится в нити интерфейса: отрисовка идёт в главном
/// потоке, а фоновые потоки цвета не читают.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub high_contrast: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub column: Color32,
    pub card: Color32,
    pub card_dragged: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub on_danger: Color32,
    pub accent_soft: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub success: Color32,
    pub danger_bg: Color32,
    pub ghost: Color32,
    pub parent: Color32,
    pub control: Color32,
    pub field_bg: Color32,
    pub faint_bg: Color32,
    pub selection: Color32,
    pub code_bg: Color32,
    pub file_bg: Color32,
    pub highlight_bg: Color32,
}

impl Palette {
    /// Светлая тема — прежняя палитра приложения.
    pub const LIGHT: Self = Self {
        dark: false,
        high_contrast: false,
        bg: Color32::from_rgb(0xF2, 0xF4, 0xF7),
        panel: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        column: Color32::from_rgb(0xE8, 0xEB, 0xF0),
        card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        card_dragged: Color32::from_rgb(0xC7, 0xD7, 0xF7),
        border: Color32::from_rgb(0xDD, 0xE1, 0xE8),
        text: Color32::from_rgb(0x1B, 0x26, 0x3B),
        muted: Color32::from_rgb(0x66, 0x72, 0x85),
        accent: Color32::from_rgb(0x2F, 0x6F, 0xED),
        accent_hover: Color32::from_rgb(0x25, 0x5C, 0xCC),
        on_accent: Color32::WHITE,
        on_danger: Color32::WHITE,
        accent_soft: Color32::from_rgb(0xF3, 0xF7, 0xFF),
        danger: Color32::from_rgb(0xC0, 0x39, 0x39),
        warning: Color32::from_rgb(0x9A, 0x5A, 0x00),
        success: Color32::from_rgb(0x18, 0x7A, 0x50),
        danger_bg: Color32::from_rgb(0xFC, 0xEC, 0xEC),
        ghost: Color32::from_rgb(0xF5, 0xF7, 0xFA),
        parent: Color32::from_rgb(0xDD, 0xE1, 0xE8),
        control: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        field_bg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        faint_bg: Color32::from_rgb(0xF7, 0xF9, 0xFC),
        selection: Color32::from_rgb(0xC7, 0xD9, 0xFB),
        code_bg: Color32::from_rgb(0xEC, 0xF0, 0xF7),
        file_bg: Color32::from_rgb(0xEA, 0xEF, 0xF9),
        highlight_bg: Color32::from_rgb(0xFF, 0xF3, 0xB8),
    };

    /// Тёмная тема.
    ///
    /// Акцент здесь светлее, чем в светлой: на тёмном фоне он должен читаться
    /// как ссылка и как подпись. Поэтому текст на залитых акцентом кнопках
    /// тёмный — белый на таком голубом не дал бы достаточного контраста.
    pub const DARK: Self = Self {
        dark: true,
        high_contrast: false,
        bg: Color32::from_rgb(0x14, 0x18, 0x1F),
        panel: Color32::from_rgb(0x1A, 0x1F, 0x28),
        column: Color32::from_rgb(0x20, 0x26, 0x31),
        card: Color32::from_rgb(0x25, 0x2C, 0x38),
        card_dragged: Color32::from_rgb(0x2D, 0x41, 0x64),
        border: Color32::from_rgb(0x34, 0x3D, 0x4C),
        text: Color32::from_rgb(0xE6, 0xEB, 0xF2),
        muted: Color32::from_rgb(0x98, 0xA4, 0xB5),
        accent: Color32::from_rgb(0x79, 0xA6, 0xFF),
        accent_hover: Color32::from_rgb(0x93, 0xB8, 0xFF),
        on_accent: Color32::from_rgb(0x0E, 0x15, 0x22),
        on_danger: Color32::from_rgb(0x0E, 0x15, 0x22),
        accent_soft: Color32::from_rgb(0x2B, 0x37, 0x50),
        danger: Color32::from_rgb(0xF0, 0x71, 0x71),
        warning: Color32::from_rgb(0xE0, 0xA3, 0x3A),
        success: Color32::from_rgb(0x4C, 0xC3, 0x8A),
        danger_bg: Color32::from_rgb(0x3A, 0x20, 0x23),
        ghost: Color32::from_rgb(0x27, 0x2F, 0x3C),
        parent: Color32::from_rgb(0x2D, 0x35, 0x43),
        control: Color32::from_rgb(0x27, 0x2F, 0x3C),
        field_bg: Color32::from_rgb(0x11, 0x15, 0x1B),
        faint_bg: Color32::from_rgb(0x1F, 0x25, 0x30),
        selection: Color32::from_rgb(0x2F, 0x4A, 0x73),
        code_bg: Color32::from_rgb(0x2A, 0x33, 0x41),
        file_bg: Color32::from_rgb(0x2C, 0x3B, 0x54),
        highlight_bg: Color32::from_rgb(0x4D, 0x43, 0x1F),
    };

    /// Палитра по системной контрастной схеме Windows.
    ///
    /// Цвета берутся из «Панели управления» Windows: в контрастных темах
    /// нельзя подставлять свои оттенки — пользователь выбрал их именно ради
    /// различимости. Если какое-то значение не прочиталось, остаётся
    /// безопасная чёрно-белая схема.
    pub fn high_contrast(colors: &SystemColors) -> Self {
        let window = colors.window.unwrap_or(Color32::BLACK);
        let window_text = colors.window_text.unwrap_or(Color32::WHITE);
        let highlight = colors
            .highlight
            .unwrap_or(Color32::from_rgb(0xFF, 0xFF, 0x00));
        let highlight_text = colors.highlight_text.unwrap_or(Color32::BLACK);
        let button_face = colors.button_face.unwrap_or(window);
        let gray_text = colors.gray_text.unwrap_or(window_text);
        let hot_tracking = colors.hot_tracking.unwrap_or(highlight);
        let dark = relative_luminance(window) < 0.4;

        Self {
            dark,
            high_contrast: true,
            bg: window,
            panel: window,
            column: button_face,
            card: window,
            card_dragged: highlight,
            border: window_text,
            text: window_text,
            muted: gray_text,
            accent: highlight,
            accent_hover: highlight,
            on_accent: highlight_text,
            on_danger: window,
            accent_soft: button_face,
            danger: window_text,
            warning: hot_tracking,
            success: window_text,
            danger_bg: window,
            ghost: button_face,
            parent: button_face,
            control: button_face,
            field_bg: window,
            faint_bg: button_face,
            selection: button_face,
            code_bg: button_face,
            file_bg: button_face,
            highlight_bg: button_face,
        }
    }
}

thread_local! {
    static ACTIVE: Cell<Palette> = const { Cell::new(Palette::LIGHT) };
}

/// Палитра, которой сейчас рисуется интерфейс.
pub fn palette() -> Palette {
    ACTIVE.with(Cell::get)
}

/// Основной фон окна.
pub fn BG() -> Color32 {
    palette().bg
}

/// Фон панелей и карточек.
pub fn PANEL() -> Color32 {
    palette().panel
}

/// Фон колонок доски.
pub fn COLUMN() -> Color32 {
    palette().column
}

/// Фон карточки.
pub fn CARD() -> Color32 {
    palette().card
}

/// Фон перетаскиваемой карточки.
pub fn CARD_DRAGGED() -> Color32 {
    palette().card_dragged
}

/// Рамки и разделители.
pub fn BORDER() -> Color32 {
    palette().border
}

/// Основной текст.
pub fn TEXT() -> Color32 {
    palette().text
}

/// Второстепенный текст.
pub fn MUTED() -> Color32 {
    palette().muted
}

/// Акцент: ссылки, выбранные вкладки, основные действия.
pub fn ACCENT() -> Color32 {
    palette().accent
}

/// Акцент при наведении.
pub fn ACCENT_HOVER() -> Color32 {
    palette().accent_hover
}

/// Текст на залитой акцентом кнопке.
pub fn ON_ACCENT() -> Color32 {
    palette().on_accent
}

/// Текст на кнопке удаления.
pub fn ON_DANGER() -> Color32 {
    palette().on_danger
}

/// Мягкая подложка акцента: наведение и выбранные элементы.
pub fn ACCENT_SOFT() -> Color32 {
    palette().accent_soft
}

/// Ошибка.
pub fn DANGER() -> Color32 {
    palette().danger
}

/// Предупреждение.
pub fn WARNING() -> Color32 {
    palette().warning
}

/// Успешное состояние.
pub fn SUCCESS() -> Color32 {
    palette().success
}

/// Подложка плашки с ошибкой.
pub fn DANGER_BG() -> Color32 {
    palette().danger_bg
}

/// Фон второстепенной кнопки.
pub fn GHOST() -> Color32 {
    palette().ghost
}

/// Полоса родительской задачи над карточкой.
pub fn PARENT() -> Color32 {
    palette().parent
}

/// Подложка блока кода.
pub fn CODE_BG() -> Color32 {
    palette().code_bg
}

/// Подложка ссылки на файл в тексте.
pub fn FILE_BG() -> Color32 {
    palette().file_bg
}

/// Подложка найденного фрагмента в тексте.
pub fn HIGHLIGHT_BG() -> Color32 {
    palette().highlight_bg
}

/// Тёмная ли сейчас тема (нужно отдельным цветам статусов).
pub fn is_dark() -> bool {
    palette().dark
}

/// Включена ли системная контрастная схема.
pub fn is_high_contrast() -> bool {
    palette().high_contrast
}

const BOLD_FAMILY: &str = "bold";

/// Жирный шрифт: egui не синтезирует начертание, поэтому подключаем отдельный
/// файл Segoe UI Bold как собственное семейство.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD_FAMILY.into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Начальная установка: шрифты и оба варианта оформления.
///
/// Настоящую тему из настроек применяет [`apply`] при создании окна. Здесь
/// по умолчанию светлая — чтобы окна, нарисованные в тестах без приложения,
/// выглядели как раньше.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    ACTIVE.with(|active| active.set(Palette::LIGHT));

    ctx.options_mut(|options| {
        options.theme_preference = egui::ThemePreference::Light;
        options.fallback_theme = egui::Theme::Light;
        // Масштаб задаёт размер текста Windows; встроенные Ctrl+0/+/- не
        // должны его сбрасывать или перебивать.
        options.zoom_with_keyboard = false;
    });
    install_standard_styles(ctx);
}

/// Применяет выбранную тему, системную контрастность и текущую тему Windows.
///
/// Вызывать при изменении настроек, системной темы или контрастной схемы, а не
/// каждый кадр: замена стилей пересобирает общие стили egui.
pub fn apply(
    ctx: &egui::Context,
    preference: SavedTheme,
    system_theme: Option<egui::Theme>,
    system: &SystemSettings,
) {
    ctx.set_theme(preference.preference());

    let active = palette_for(preference, system_theme, system);
    ACTIVE.with(|current| current.set(active));

    if active.high_contrast {
        // В контрастном режиме выбор темы не должен менять цвета: обе схемы
        // egui получают одну системную палитру.
        install_high_contrast_styles(ctx, active);
    } else {
        install_standard_styles(ctx);
    }
}

/// Какую тему показывать с учётом выбора пользователя и ответа Windows.
pub fn resolved_theme(preference: SavedTheme, system_theme: Option<egui::Theme>) -> egui::Theme {
    match preference {
        SavedTheme::System => system_theme.unwrap_or(egui::Theme::Light),
        SavedTheme::Light => egui::Theme::Light,
        SavedTheme::Dark => egui::Theme::Dark,
    }
}

/// Палитра для текущего состояния.
pub fn palette_for(
    preference: SavedTheme,
    system_theme: Option<egui::Theme>,
    system: &SystemSettings,
) -> Palette {
    if system.high_contrast {
        return Palette::high_contrast(&system.colors);
    }

    match resolved_theme(preference, system_theme) {
        egui::Theme::Dark => Palette::DARK,
        egui::Theme::Light => Palette::LIGHT,
    }
}

fn install_standard_styles(ctx: &egui::Context) {
    for (theme, palette) in [
        (egui::Theme::Light, Palette::LIGHT),
        (egui::Theme::Dark, Palette::DARK),
    ] {
        install_style(ctx, theme, palette);
    }
}

fn install_high_contrast_styles(ctx: &egui::Context, palette: Palette) {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        install_style(ctx, theme, palette);
    }
}

fn install_style(ctx: &egui::Context, theme: egui::Theme, palette: Palette) {
    let mut style = (*ctx.style_of(theme)).clone();
    style.visuals = make_visuals(palette);
    apply_spacing(&mut style);
    ctx.set_style_of(theme, style);
}

fn apply_spacing(style: &mut egui::Style) {
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);

    // Полосы прокрутки: узкие и заметные без наведения. Цвет ручки egui
    // берёт из цвета текста виджетов, поэтому чёрной её делает
    // непрозрачность — снижаем её, не трогая цвет текста.
    style.spacing.scroll.bar_width = 9.0;
    style.spacing.scroll.dormant_handle_opacity = 0.45;
    style.spacing.scroll.dormant_background_opacity = 0.0;
    style.spacing.scroll.interact_handle_opacity = 0.7;

    style.text_styles = [
        (TextStyle::Heading, bold(20.0)),
        (TextStyle::Body, regular(14.0)),
        (TextStyle::Button, regular(13.5)),
        (TextStyle::Small, regular(12.0)),
        (TextStyle::Monospace, mono(12.0)),
    ]
    .into();
}

fn make_visuals(palette: Palette) -> egui::Visuals {
    let mut visuals = if palette.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.dark_mode = palette.dark;
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.panel;
    visuals.window_stroke = Stroke::new(1.0, palette.border);
    visuals.extreme_bg_color = palette.field_bg;
    visuals.text_edit_bg_color = Some(palette.field_bg);
    visuals.faint_bg_color = palette.faint_bg;
    visuals.override_text_color = Some(palette.text);
    visuals.weak_text_color = Some(palette.muted);
    visuals.hyperlink_color = palette.accent;
    visuals.warn_fg_color = palette.warning;
    visuals.error_fg_color = palette.danger;
    visuals.code.bg_color = palette.code_bg;
    visuals.code.stroke = Stroke::new(1.0, palette.border);
    visuals.selection.bg_fill = palette.selection;
    visuals.selection.stroke = Stroke::new(1.0, palette.text);
    visuals.text_cursor.stroke = Stroke::new(2.0, palette.text);

    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.weak_bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, palette.text);

    visuals.widgets.inactive.bg_fill = palette.control;
    visuals.widgets.inactive.weak_bg_fill = palette.control;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, palette.text);

    visuals.widgets.hovered.bg_fill = palette.accent_soft;
    visuals.widgets.hovered.weak_bg_fill = palette.accent_soft;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, palette.text);

    visuals.widgets.active.bg_fill = palette.selection;
    visuals.widgets.active.weak_bg_fill = palette.selection;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, palette.text);

    visuals.widgets.open = visuals.widgets.hovered;

    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(8);
    }

    visuals
}

/// Относительная яркость по WCAG: по ней выбирается тёмный или светлый
/// вариант контрастной схемы.
fn relative_luminance(color: Color32) -> f32 {
    fn linear(channel: u8) -> f32 {
        let value = f32::from(channel) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }

    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
        fonts
            .font_data
            .insert("ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        let mut family = vec!["ui".to_owned()];
        family.extend(
            fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default(),
        );
        fonts.families.insert(FontFamily::Proportional, family);
    }

    let proportional = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeuib.ttf") {
        fonts
            .font_data
            .insert("ui-bold".to_owned(), Arc::new(FontData::from_owned(bytes)));
        let mut family = vec!["ui-bold".to_owned()];
        family.extend(proportional.clone());
        fonts
            .families
            .insert(FontFamily::Name(BOLD_FAMILY.into()), family);
    } else {
        fonts
            .families
            .insert(FontFamily::Name(BOLD_FAMILY.into()), proportional);
    }

    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/consola.ttf") {
        fonts
            .font_data
            .insert("mono".to_owned(), Arc::new(FontData::from_owned(bytes)));
        let mut family = vec!["mono".to_owned()];
        family.extend(
            fonts
                .families
                .get(&FontFamily::Monospace)
                .cloned()
                .unwrap_or_default(),
        );
        fonts.families.insert(FontFamily::Monospace, family);
    }

    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::SystemColors;

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (la, lb) = (relative_luminance(a), relative_luminance(b));
        let (light, dark) = if la > lb { (la, lb) } else { (lb, la) };
        (light + 0.05) / (dark + 0.05)
    }

    #[test]
    fn dark_palette_has_readable_text_and_controls() {
        let palette = Palette::DARK;
        assert!(relative_luminance(palette.bg) < 0.1);
        assert!(contrast(palette.text, palette.card) >= 4.5);
        assert!(contrast(palette.text, palette.column) >= 4.5);
        assert!(contrast(palette.muted, palette.card) >= 4.5);
        assert!(contrast(palette.accent, palette.card) >= 4.5);
        assert!(contrast(palette.on_accent, palette.accent) >= 4.5);
        assert!(contrast(palette.on_danger, palette.danger) >= 4.5);
    }

    #[test]
    fn light_palette_keeps_readable_contrast() {
        let palette = Palette::LIGHT;
        assert!(relative_luminance(palette.bg) > 0.8);
        assert!(contrast(palette.text, palette.card) >= 4.5);
        assert!(contrast(palette.muted, palette.card) >= 4.5);
        assert!(contrast(palette.on_accent, palette.accent) >= 4.5);
    }

    #[test]
    fn theme_resolution_follows_system_only_when_asked() {
        assert_eq!(
            resolved_theme(SavedTheme::System, Some(egui::Theme::Dark)),
            egui::Theme::Dark
        );
        assert_eq!(
            resolved_theme(SavedTheme::System, Some(egui::Theme::Light)),
            egui::Theme::Light
        );
        assert_eq!(
            resolved_theme(SavedTheme::System, None),
            egui::Theme::Light,
            "если Windows не сообщила тему, остаётся прежняя светлая"
        );
        assert_eq!(
            resolved_theme(SavedTheme::Light, Some(egui::Theme::Dark)),
            egui::Theme::Light
        );
        assert_eq!(
            resolved_theme(SavedTheme::Dark, Some(egui::Theme::Light)),
            egui::Theme::Dark
        );
    }

    #[test]
    fn high_contrast_uses_system_colors() {
        let colors = SystemColors {
            window: Some(Color32::BLACK),
            window_text: Some(Color32::WHITE),
            highlight: Some(Color32::from_rgb(0xFF, 0xFF, 0x00)),
            highlight_text: Some(Color32::BLACK),
            gray_text: Some(Color32::from_rgb(0xC0, 0xC0, 0xC0)),
            button_face: Some(Color32::BLACK),
            hot_tracking: Some(Color32::from_rgb(0xFF, 0x00, 0x00)),
        };
        let palette = Palette::high_contrast(&colors);

        assert!(palette.high_contrast);
        assert!(palette.dark);
        assert_eq!(palette.bg, Color32::BLACK);
        assert_eq!(palette.text, Color32::WHITE);
        assert_eq!(palette.accent, Color32::from_rgb(0xFF, 0xFF, 0x00));
        assert_eq!(palette.on_accent, Color32::BLACK);
    }

    #[test]
    fn apply_switches_style_and_palette() {
        let ctx = egui::Context::default();
        install(&ctx);
        let system = SystemSettings::default();

        apply(&ctx, SavedTheme::Dark, None, &system);
        assert_eq!(palette(), Palette::DARK);
        assert!(ctx.style_of(egui::Theme::Dark).visuals.dark_mode);
        assert_eq!(ctx.theme(), egui::Theme::Dark);

        apply(&ctx, SavedTheme::Light, None, &system);
        assert_eq!(palette(), Palette::LIGHT);
        assert_eq!(ctx.theme(), egui::Theme::Light);
    }
}
