//! Окно «О программе»: версия, сборка, система и папки приложения.
//!
//! Версия сама по себе ничего не говорит: у двух сборок с номером `0.1.0`
//! может быть разное поведение. Поэтому здесь же дата сборки, коммит и профиль,
//! а рядом — кнопка «Скопировать сведения»: это то, что просят прислать при
//! сообщении об ошибке.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};

use crate::build_info;
use crate::config::Config;
use crate::theme::*;
use crate::widgets::{footnote, github_button};

/// Ссылка на исходники: единственный адрес, который пока есть в приложении.
pub const REPOSITORY: &str = "https://github.com/smirnovegorv/fasttrack";

/// Что окно просит сделать снаружи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AboutAction {
    /// Открыть папку в проводнике.
    OpenFolder(PathBuf),
    /// Открыть адрес в браузере.
    OpenUrl(String),
}

/// Пары «поле — значение» для окна и буфера обмена.
pub fn rows() -> Vec<(&'static str, String)> {
    vec![
        ("Версия", build_info::VERSION.to_owned()),
        ("Сборка", build_info::BUILD_DATE.to_owned()),
        ("Коммит", build_info::GIT_COMMIT.to_owned()),
        ("Профиль", build_info::PROFILE.to_owned()),
        ("Система", build_info::system_line()),
        ("Отрисовка", format!("egui {}", build_info::EGUI_VERSION)),
    ]
}

/// Папки, которые показываем с кнопкой «Открыть».
pub fn folders() -> Vec<(&'static str, Option<PathBuf>)> {
    vec![
        ("Настройки", Config::default_path()),
        ("Кеш картинок", Config::cache_dir()),
        ("Журнал", ft_log::file_path().or_else(Config::log_file)),
    ]
}

/// Текст для буфера обмена: по строке на поле, затем пути.
pub fn summary() -> String {
    let mut text = build_info::title_line();
    text.push('\n');

    for (name, value) in rows() {
        text.push_str(&format!("{name}: {value}\n"));
    }
    for (name, path) in folders() {
        if let Some(path) = path {
            text.push_str(&format!("{name}: {}\n", path.display()));
        }
    }

    text
}

/// Сокращает длинный путь до хвоста: начало у всех одинаковое.
pub fn shorten(path: &Path) -> String {
    const LIMIT: usize = 46;
    let text = path.display().to_string();

    if text.chars().count() <= LIMIT {
        return text;
    }

    let tail: String = text
        .chars()
        .skip(text.chars().count() - (LIMIT - 1))
        .collect();
    format!("…{tail}")
}

/// Рисует окно. `open` сбрасывается, когда окно закрыли крестиком.
pub fn window(ctx: &egui::Context, open: &mut bool) -> Vec<AboutAction> {
    if !*open {
        return Vec::new();
    }

    let mut actions = Vec::new();

    // Отступ от краёв больше обычного: окно читают, а не пробегают глазами.
    let style = ctx.style_of(ctx.theme());
    let frame = egui::Frame::window(&style).inner_margin(egui::Margin::symmetric(24, 20));

    egui::Window::new("О программе")
        .open(open)
        .frame(frame)
        .collapsible(false)
        .resizable(false)
        // Якорь запрещал бы перетаскивание: окно стоит по центру только при
        // первом показе, дальше его можно двигать за заголовок.
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            ui.set_width(440.0);

            ui.label(RichText::new("FastTracker").font(bold(20.0)).color(TEXT()));
            ui.label(
                RichText::new("Нативный клиент Яндекс Трекера")
                    .font(regular(11.5))
                    .color(MUTED()),
            );
            ui.add_space(10.0);

            egui::Grid::new("about_fields")
                .num_columns(2)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    for (name, value) in rows() {
                        ui.label(RichText::new(name).font(regular(11.5)).color(MUTED()));
                        ui.label(RichText::new(value).font(mono(11.5)).color(TEXT()));
                        ui.end_row();
                    }
                });

            ui.add_space(10.0);
            ui.separator();
            ui.label(RichText::new("Папки").font(bold(12.0)).color(TEXT()));

            for (name, path) in folders() {
                let Some(path) = path else {
                    continue;
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).font(regular(11.5)).color(MUTED()));
                    ui.label(RichText::new(shorten(&path)).font(mono(10.5)).color(TEXT()))
                        .on_hover_text(path.display().to_string());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(RichText::new("Открыть").font(regular(11.5)))
                            .clicked()
                        {
                            // Для файла журнала открываем его каталог.
                            let folder = match path.extension() {
                                Some(_) => path
                                    .parent()
                                    .map_or_else(|| path.clone(), Path::to_path_buf),
                                None => path.clone(),
                            };
                            actions.push(AboutAction::OpenFolder(folder));
                        }
                    });
                });
            }

            ui.add_space(10.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new("Скопировать сведения").font(regular(11.5)))
                    .on_hover_text("Версия, сборка, система и пути — для сообщения об ошибке")
                    .clicked()
                {
                    ui.ctx().copy_text(summary());
                }
                if github_button(ui, "GitHub проекта") {
                    actions.push(AboutAction::OpenUrl(REPOSITORY.to_owned()));
                }
            });

            ui.add_space(4.0);
            footnote(ui, "© 2026 Егор Смирнов · лицензия MIT");
        });

    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_include_what_a_report_needs() {
        let rows = rows();
        let names: Vec<&str> = rows.iter().map(|(name, _)| *name).collect();

        for expected in ["Версия", "Сборка", "Коммит", "Профиль", "Система"]
        {
            assert!(
                names.contains(&expected),
                "нет строки {expected}: {names:?}"
            );
        }
    }

    #[test]
    fn summary_starts_with_build_line_and_lists_folders() {
        let text = summary();
        assert!(text.starts_with(&build_info::title_line()), "{text}");
        assert!(text.contains("Настройки:"), "{text}");
        assert!(text.contains("Версия: "), "{text}");
    }

    #[test]
    fn shorten_keeps_tail_of_long_path() {
        let path = Path::new(r"C:\Users\someone\AppData\Roaming\FastTracker\config.json");
        let short = shorten(path);
        assert!(short.starts_with('…'), "{short}");
        assert!(short.ends_with(r"FastTracker\config.json"), "{short}");

        let small = Path::new(r"C:\temp\a.json");
        assert_eq!(shorten(small), r"C:\temp\a.json");
    }

    /// Отрисовка без окна: окно состоит из сетки и кнопок, их раскладку нужно
    /// проверить хотя бы на отсутствие паники.
    #[test]
    fn about_window_renders_without_panic() {
        let ctx = egui::Context::default();
        let mut open = true;
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut output = ctx.run_pass(input, |ctx| {
            actions = window(ctx, &mut open);
        });
        // Текстуры — забота настоящего окна: в тесте их некому применить.
        output.textures_delta.clear();

        assert!(open, "окно остаётся открытым");
        assert!(actions.is_empty(), "без нажатий действий нет");
    }
}
