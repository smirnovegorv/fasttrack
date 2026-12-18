//! Окно настроек: тема оформления и сведения о системных возможностях.
//!
//! Выбор темы сохраняется сразу: окно настроек не имеет кнопки «Применить»,
//! как и остальные переключатели приложения. Размер текста и контрастную
//! схему Windows приложение читает само, поэтому здесь только показывает, что
//! учтено.

use eframe::egui::{self, RichText};

use crate::config::SavedTheme;
use crate::system::SystemSettings;
use crate::theme::*;
use crate::widgets::footnote;

/// Что окно просит сделать снаружи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    /// Открыть каталог с `config.json` в проводнике.
    OpenFolder,
}

/// Рисует окно настроек. `open` сбрасывается при закрытии крестиком.
pub fn window(
    ctx: &egui::Context,
    open: &mut bool,
    theme: &mut SavedTheme,
    system: &SystemSettings,
) -> Vec<SettingsAction> {
    if !*open {
        return Vec::new();
    }

    let mut actions = Vec::new();

    // Отступ больше обычного: настройки читают, а не пробегают глазами.
    let style = ctx.style_of(ctx.theme());
    let frame = egui::Frame::window(&style).inner_margin(egui::Margin::symmetric(24, 20));

    egui::Window::new("Настройки")
        .open(open)
        .frame(frame)
        .collapsible(false)
        .resizable(false)
        // Якорь запрещал бы перетаскивание: по центру окно стоит только при
        // первом показе, дальше его можно двигать за заголовок.
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.set_width(440.0);

            ui.label(RichText::new("Оформление").font(bold(13.0)).color(TEXT()));
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Тема интерфейса. «Системная» следует за темой Windows и \
                     включается по умолчанию.",
                )
                .font(regular(11.5))
                .color(MUTED()),
            );
            ui.add_space(6.0);

            for (value, title, description) in [
                (
                    SavedTheme::System,
                    "Системная (по умолчанию)",
                    "Светлая или тёмная — как выбрано в Windows.",
                ),
                (
                    SavedTheme::Light,
                    "Светлая",
                    "Всегда светлое оформление.",
                ),
                (
                    SavedTheme::Dark,
                    "Тёмная",
                    "Всегда тёмное оформление.",
                ),
            ] {
                ui.radio_value(
                    theme,
                    value,
                    RichText::new(title).font(regular(13.0)),
                );
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(
                        RichText::new(description)
                            .font(regular(11.0))
                            .color(MUTED()),
                    );
                });
                ui.add_space(4.0);
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            let system_theme = match ctx.system_theme() {
                Some(egui::Theme::Dark) => "тёмная",
                Some(egui::Theme::Light) => "светлая",
                None => "не определена",
            };
            ui.label(
                RichText::new(format!("Сейчас в Windows: {system_theme} тема."))
                    .font(regular(11.5))
                    .color(MUTED()),
            );

            if system.high_contrast {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Включена контрастная схема Windows: цвета интерфейса \
                         взяты из неё, и выбор темы на них не влияет.",
                    )
                    .font(regular(12.0))
                    .color(TEXT()),
                );
            }

            ui.add_space(10.0);
            ui.label(RichText::new("Размер текста Windows").font(bold(12.5)).color(TEXT()));
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "Учтён размер {}%.",
                    system.text_scale_percent
                ))
                .font(regular(12.0))
                .color(TEXT()),
            );
            ui.add_space(2.0);
            footnote(
                ui,
                "Меняется в Windows: Параметры → Специальные возможности → \
                 Размер текста (и масштаб экрана).",
            );

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            if ui
                .button(RichText::new("Открыть папку настроек").font(regular(12.0)))
                .on_hover_text("Там лежит config.json и запасной файл токена")
                .clicked()
            {
                actions.push(SettingsAction::OpenFolder);
            }
        });

    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_window_renders_without_panic() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut open = true;
        let mut theme = SavedTheme::System;
        let system = SystemSettings::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut actions = Vec::new();
        let mut output = ctx.run_pass(input, |ctx| {
            actions = window(ctx, &mut open, &mut theme, &system);
        });
        output.textures_delta.clear();

        assert!(open, "окно остаётся открытым");
        assert!(actions.is_empty(), "без нажатий действий нет");
        assert_eq!(theme, SavedTheme::System);
    }
}
