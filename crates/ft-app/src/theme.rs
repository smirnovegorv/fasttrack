//! Оформление: палитра, шрифты, стиль виджетов.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Vec2,
};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0xF2, 0xF4, 0xF7);
pub const PANEL: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const COLUMN: Color32 = Color32::from_rgb(0xE8, 0xEB, 0xF0);
pub const CARD: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const CARD_DRAGGED: Color32 = Color32::from_rgb(0xC7, 0xD7, 0xF7);
pub const BORDER: Color32 = Color32::from_rgb(0xDD, 0xE1, 0xE8);
pub const TEXT: Color32 = Color32::from_rgb(0x1B, 0x26, 0x3B);
pub const MUTED: Color32 = Color32::from_rgb(0x66, 0x72, 0x85);
pub const ACCENT: Color32 = Color32::from_rgb(0x2F, 0x6F, 0xED);
pub const DANGER: Color32 = Color32::from_rgb(0xC0, 0x39, 0x39);
/// Предупреждение в журнале: заметно, но не так, как ошибка.
pub const WARNING: Color32 = Color32::from_rgb(0xB4, 0x6A, 0x00);
/// Подложка основного действия при наведении.
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x25, 0x5C, 0xCC);
/// Фон плашки с ошибкой.
pub const DANGER_BG: Color32 = Color32::from_rgb(0xFC, 0xEC, 0xEC);
/// Фон второстепенной кнопки.
pub const GHOST: Color32 = Color32::from_rgb(0xF5, 0xF7, 0xFA);
/// Полоса родительской задачи над карточкой.
///
/// Заметно темнее фона колонки: иначе полоса сливается с ним и карточка
/// выглядит так, будто заголовка родителя нет.
pub const PARENT: Color32 = Color32::from_rgb(0xDD, 0xE1, 0xE8);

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

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    ctx.all_styles_mut(|style| {
        style.visuals = make_visuals();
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
    });
}

fn make_visuals() -> egui::Visuals {
    let mut visuals = egui::Visuals::light();

    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::WHITE;
    visuals.faint_bg_color = Color32::from_rgb(0xF7, 0xF9, 0xFC);
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = Color32::from_rgb(0xC7, 0xD9, 0xFB);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
    visuals.widgets.inactive.bg_fill = Color32::WHITE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xF3, 0xF7, 0xFF);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xF3, 0xF7, 0xFF);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0xE4, 0xEE, 0xFF);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0xE4, 0xEE, 0xFF);

    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
    ] {
        widget.corner_radius = CornerRadius::same(8);
    }

    visuals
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
