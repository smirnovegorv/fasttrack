//! Окно журнала: что происходило в приложении и выгрузка в текстовый файл.
//!
//! Записи приходят из всех потоков (сеть, картинки, настройки), поэтому окно
//! забирает только новые: буфер журнала живёт отдельно и переживает закрытие
//! окна. Файловые операции делает приложение — окно только просит о них
//! действием, чтобы здесь не было ввода-вывода.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText};

use crate::theme::*;

/// Что окно просит сделать снаружи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalAction {
    /// Положить текст в буфер обмена.
    Copy(String),
    /// Сохранить журнал в файл.
    Export,
    /// Открыть каталог, где лежит файл журнала.
    OpenFolder(PathBuf),
    /// Очистить буфер в памяти.
    Clear,
}

/// Состояние окна: записи, которые оно уже показало, и фильтры.
pub struct JournalUi {
    pub open: bool,
    /// Показывать записи не важнее этого уровня.
    pub min_level: ft_log::Level,
    pub query: String,
    pub autoscroll: bool,
    entries: Vec<ft_log::Entry>,
    /// Номер последней записи: по нему забираются только новые.
    last_id: u64,
}

impl Default for JournalUi {
    fn default() -> Self {
        Self {
            open: false,
            // По умолчанию видно всё, что журнал вообще записал: уровень
            // отсекается при записи, а не при показе.
            min_level: ft_log::Level::Debug,
            query: String::new(),
            autoscroll: true,
            entries: Vec::new(),
            last_id: 0,
        }
    }
}

impl std::fmt::Debug for JournalUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JournalUi")
            .field("open", &self.open)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl JournalUi {
    /// Добавляет записи, появившиеся после прошлого кадра.
    pub fn refresh(&mut self) {
        let new = ft_log::since(self.last_id);
        merge(
            &mut self.entries,
            &mut self.last_id,
            new,
            ft_log::DEFAULT_CAPACITY,
        );
    }

    /// Очищает и показанные записи, и буфер журнала.
    pub fn clear(&mut self) {
        ft_log::clear();
        self.entries.clear();
    }
}

/// Добавляет новые записи к показанным, не давая списку перерасти журнал.
///
/// Отдельная функция: правило проверяется тестом без глобального журнала,
/// который делят между собой все тесты процесса.
fn merge(
    entries: &mut Vec<ft_log::Entry>,
    last_id: &mut u64,
    new: Vec<ft_log::Entry>,
    capacity: usize,
) {
    let Some(last) = new.last() else {
        return;
    };

    *last_id = last.id;
    entries.extend(new);

    if entries.len() > capacity {
        let extra = entries.len() - capacity;
        entries.drain(..extra);
    }
}

/// Записи не важнее порога, в тексте или источнике которых есть подстрока.
pub fn visible<'a>(
    entries: &'a [ft_log::Entry],
    min_level: ft_log::Level,
    query: &str,
) -> Vec<&'a ft_log::Entry> {
    let needle = query.trim().to_lowercase();

    entries
        .iter()
        .filter(|entry| entry.level <= min_level)
        .filter(|entry| {
            needle.is_empty()
                || entry.text.to_lowercase().contains(&needle)
                || entry.target.to_lowercase().contains(&needle)
        })
        .collect()
}

/// Строка для окна: время без даты (все записи одного запуска).
pub fn line(entry: &ft_log::Entry) -> String {
    format!(
        "{} {} {}: {}",
        entry.clock(),
        entry.level.tag(),
        entry.target,
        entry.text
    )
}

/// Текст для буфера обмена: полные строки с датой.
pub fn clipboard_text(entries: &[&ft_log::Entry]) -> String {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&entry.line());
        text.push_str("\r\n");
    }
    text
}

fn level_color(level: ft_log::Level) -> egui::Color32 {
    match level {
        ft_log::Level::Error => DANGER(),
        ft_log::Level::Warn => WARNING(),
        ft_log::Level::Info => TEXT(),
        ft_log::Level::Debug => MUTED(),
    }
}

/// Рисует окно журнала. Пустой список — окно закрыто.
pub fn window(
    ctx: &egui::Context,
    state: &mut JournalUi,
    log_path: Option<&Path>,
) -> Vec<JournalAction> {
    if !state.open {
        return Vec::new();
    }

    let mut actions = Vec::new();
    let mut keep_open = true;

    egui::Window::new("Журнал")
        // Постоянный id: окно должно запоминать место и размер независимо от
        // заголовка, а тесту нужно найти его в памяти egui.
        .id(egui::Id::unique("journal_window"))
        .open(&mut keep_open)
        .default_size([880.0, 560.0])
        .min_size([420.0, 240.0])
        .resizable(true)
        .show(ctx, |ui| {
            // Верхняя строка и нижняя полоса занимают ровно своё место, а
            // список получает остаток. Раньше высота списка считалась как
            // «доступная высота минус 44», верхняя строка в неё не входила,
            // и содержимое оказывалось выше окна. egui при авторасширении
            // только увеличивает окно — каждые полсекунды оно становилось
            // выше на несколько точек и «ползло» вниз до края экрана, хотя
            // новых записей не было.
            egui::Panel::top("journal_filters")
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Показывать:")
                                .font(regular(11.5))
                                .color(MUTED()),
                        );
                        let _ = egui::ComboBox::from_id_salt("journal_level")
                            .selected_text(
                                RichText::new(state.min_level.title()).font(regular(12.0)),
                            )
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                for level in [
                                    ft_log::Level::Error,
                                    ft_log::Level::Warn,
                                    ft_log::Level::Info,
                                    ft_log::Level::Debug,
                                ] {
                                    ui.selectable_value(
                                        &mut state.min_level,
                                        level,
                                        RichText::new(level.title()).font(regular(12.0)),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(
                                "Что журнал записывает, задаётся при запуске: FASTTRACKER_LOG=debug",
                            );

                        ui.add(
                            egui::TextEdit::singleline(&mut state.query)
                                .hint_text("Поиск по тексту и источнику")
                                .desired_width(240.0)
                                .font(regular(12.0)),
                        );

                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.checkbox(
                                    &mut state.autoscroll,
                                    RichText::new("Прокручивать").font(regular(11.5)),
                                );
                            },
                        );
                    });

                    ui.separator();
                });

            let shown = visible(&state.entries, state.min_level, &state.query);

            egui::Panel::bottom("journal_actions")
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show(ui, |ui| {
                    ui.separator();

                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new("Копировать").font(regular(11.5)))
                            .on_hover_text("Скопировать записи, видимые с текущим фильтром")
                            .clicked()
                        {
                            actions.push(JournalAction::Copy(clipboard_text(&shown)));
                        }
                        if ui
                            .button(RichText::new("Экспортировать…").font(regular(11.5)))
                            .on_hover_text("Сохранить весь журнал в текстовый файл")
                            .clicked()
                        {
                            actions.push(JournalAction::Export);
                        }
                        if let Some(path) = log_path {
                            if ui
                                .button(RichText::new("Открыть папку").font(regular(11.5)))
                                .clicked()
                            {
                                if let Some(parent) = path.parent() {
                                    actions.push(JournalAction::OpenFolder(parent.to_path_buf()));
                                }
                            }
                        }
                        if ui
                            .button(RichText::new("Очистить").font(regular(11.5)))
                            .clicked()
                        {
                            actions.push(JournalAction::Clear);
                        }

                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                let text = match log_path {
                                    Some(path) => format!(
                                        "показано {} из {} · {}",
                                        shown.len(),
                                        state.entries.len(),
                                        path.display()
                                    ),
                                    None => {
                                        format!("показано {} из {}", shown.len(), state.entries.len())
                                    }
                                };
                                ui.label(RichText::new(text).font(regular(10.5)).color(MUTED()));
                            },
                        );
                    });
                });

            // Список занимает ровно остаток окна: его высота больше не
            // складывается с высотой строк, поэтому окно не растёт само.
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("journal_list")
                        .auto_shrink([false, false])
                        .stick_to_bottom(state.autoscroll)
                        .show(ui, |ui| {
                            if state.entries.is_empty() {
                                ui.label(
                                    RichText::new(
                                        "Пока пусто. Ошибки сети, записи и сообщения появятся здесь.",
                                    )
                                    .font(regular(12.0))
                                    .color(MUTED()),
                                );
                                return;
                            }
                            if shown.is_empty() {
                                ui.label(
                                    RichText::new("Под фильтр ничего не подходит")
                                        .font(regular(12.0))
                                        .color(MUTED()),
                                );
                                return;
                            }

                            for entry in &shown {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(line(entry))
                                            .font(mono(11.0))
                                            .color(level_color(entry.level)),
                                    )
                                    .selectable(true)
                                    .wrap(),
                                );
                            }
                        });
                });
        });

    if !keep_open {
        state.open = false;
    }

    // Записи приходят из фоновых потоков: без просьбы кадр не случится.
    ctx.request_repaint_after(std::time::Duration::from_millis(500));

    actions
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;
    use ft_log::{Entry, Level};

    fn entry(id: u64, level: Level, target: &str, text: &str) -> Entry {
        Entry {
            id,
            at: Local::now(),
            level,
            target: target.to_owned(),
            text: text.to_owned(),
        }
    }

    fn sample() -> Vec<Entry> {
        vec![
            entry(1, Level::Error, "http", "не удалось открыть доску"),
            entry(2, Level::Warn, "tray", "трей недоступен"),
            entry(3, Level::Info, "app", "задача открыта"),
            entry(4, Level::Debug, "http", "GET /v3/issues → 200"),
        ]
    }

    #[test]
    fn level_filter_keeps_important_only() {
        let entries = sample();
        let errors = visible(&entries, Level::Error, "");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].text.contains("доску"));

        let warnings = visible(&entries, Level::Warn, "");
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn query_matches_text_and_target() {
        let entries = sample();
        assert_eq!(visible(&entries, Level::Debug, "трей").len(), 1);
        assert_eq!(visible(&entries, Level::Debug, "HTTP").len(), 2);
        assert!(visible(&entries, Level::Debug, "нет такого").is_empty());
    }

    #[test]
    fn window_line_has_time_level_and_source() {
        let entries = sample();
        let text = line(&entries[0]);
        assert!(
            text.contains("ERROR http: не удалось открыть доску"),
            "{text}"
        );
        assert!(!text.contains(" 2026"), "в окне дата не нужна: {text}");
    }

    #[test]
    fn clipboard_text_is_windows_friendly() {
        let entries = sample();
        let refs: Vec<&Entry> = entries.iter().collect();
        let text = clipboard_text(&refs);

        assert!(text.contains("\r\n"));
        assert!(text.ends_with("\r\n"));
        assert_eq!(text.lines().count(), 4);
    }

    #[test]
    fn merge_appends_and_keeps_capacity() {
        let mut entries = sample();
        let mut last_id = 2;

        merge(
            &mut entries,
            &mut last_id,
            vec![entry(5, Level::Info, "app", "новая")],
            10,
        );
        assert_eq!(entries.len(), 5);
        assert_eq!(last_id, 5);
        assert_eq!(entries[4].text, "новая");

        // Буфер не растёт бесконечно: старые записи уходят.
        merge(
            &mut entries,
            &mut last_id,
            vec![entry(6, Level::Info, "app", "ещё")],
            3,
        );
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[2].id, 6);
    }

    #[test]
    fn merge_without_new_entries_changes_nothing() {
        let mut entries = sample();
        let mut last_id = 3;

        merge(&mut entries, &mut last_id, Vec::new(), 10);
        assert_eq!(entries.len(), 4);
        assert_eq!(last_id, 3);
    }

    /// Отрисовка без окна: ловит ошибки раскладки, которые не видны в модели.
    fn run_pass(
        ctx: &egui::Context,
        state: &mut JournalUi,
        log: Option<&Path>,
    ) -> Vec<JournalAction> {
        let mut actions = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            ..Default::default()
        };

        let mut output = ctx.run_pass(input, |ctx| {
            actions = window(ctx, state, log);
        });
        // Текстуры — забота настоящего окна: в тесте их некому применить.
        output.textures_delta.clear();

        actions
    }

    fn render(state: &mut JournalUi, log: Option<&Path>) -> Vec<JournalAction> {
        let ctx = egui::Context::default();
        run_pass(&ctx, state, log)
    }

    #[test]
    fn window_renders_entries_and_filters() {
        let mut state = JournalUi {
            open: true,
            entries: sample(),
            last_id: 4,
            ..JournalUi::default()
        };

        assert!(
            render(&mut state, Some(Path::new("C:/logs/fasttracker.log"))).is_empty(),
            "без нажатий окно ничего не просит"
        );
        assert!(state.open, "окно остаётся открытым");

        state.min_level = ft_log::Level::Error;
        state.query = "доску".to_owned();
        assert_eq!(
            super::visible(&state.entries, state.min_level, &state.query).len(),
            1,
            "фильтр действует и после отрисовки"
        );
    }

    /// Окно не должно расти само по себе: содержимое обязано помещаться
    /// в его высоту. Раньше высота списка считалась без верхней строки, и
    /// каждый кадр окно становилось выше — вплоть до края экрана.
    #[test]
    fn window_does_not_grow_on_its_own() {
        let ctx = egui::Context::default();
        // Тема задаёт отступы и шрифты приложения, а 125 % — масштаб, на
        // котором старый расчёт давал лишние точки на кадр. С ними высота
        // содержимого выходила за окно, и оно росло до края экрана.
        crate::theme::install(&ctx);
        ctx.set_pixels_per_point(1.25);
        let mut state = JournalUi {
            open: true,
            entries: sample(),
            last_id: 4,
            ..JournalUi::default()
        };
        let window_id = egui::Id::unique("journal_window");

        let mut heights = Vec::new();
        for _ in 0..8 {
            let actions = run_pass(&ctx, &mut state, None);
            assert!(actions.is_empty(), "без нажатий действий нет");
            let rect = ctx
                .memory(|memory| memory.area_rect(window_id))
                .expect("окно нарисовано");
            heights.push(rect.height());
        }

        // Первый кадр ещё расставляет размеры, дальше высота не меняется.
        for pair in heights.windows(2).skip(1) {
            assert!(
                (pair[0] - pair[1]).abs() < 0.5,
                "окно растёт само: {heights:?}"
            );
        }
        assert!(
            heights[heights.len() - 1] < 800.0,
            "окно не развернулось на весь экран: {heights:?}"
        );
    }

    #[test]
    fn closed_window_requests_nothing() {
        let mut state = JournalUi::default();
        assert!(render(&mut state, None).is_empty());
        assert!(!state.open);
    }
}
