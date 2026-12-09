//! Мелкие переиспользуемые элементы интерфейса.

use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2};

use ft_core::User;

use crate::theme::{
    ACCENT, ACCENT_HOVER, BG, BORDER, DANGER, DANGER_BG, GHOST, MUTED, PANEL, TEXT,
};

/// Заголовок приложения на экране входа.
pub fn brand(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(10), ACCENT);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "FT",
            FontId::proportional(15.0),
            Color32::WHITE,
        );

        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("FastTracker")
                    .font(egui::FontId::proportional(20.0))
                    .strong()
                    .color(TEXT),
            );
            ui.label(
                egui::RichText::new("Клиент Яндекс Трекера")
                    .font(egui::FontId::proportional(12.0))
                    .color(MUTED),
            );
        });
    });
}

/// Служебная учётная запись: робот Трекера или бот.
///
/// Такие записи не выбирают исполнителем — прячем их из списков.
pub fn is_service_account(user: &User) -> bool {
    let login = user.login.as_deref().unwrap_or_default().to_lowercase();
    let display = user.display.to_lowercase();

    login.contains("robot")
        || login.ends_with("-bot")
        || display.contains("робот")
        || display.contains("bot ")
        || display.ends_with("бот")
}

/// Выбор исполнителя: поиск по имени и логину, без роботов, активные на доске
/// сверху.
///
/// Возвращает выбор, если пользователь его сделал: `Some(None)` — «не назначен».
pub fn assignee_combo(
    ui: &mut egui::Ui,
    id: &str,
    current: &str,
    selected_login: &str,
    users: &[User],
    active: &std::collections::HashSet<String>,
) -> Option<Option<String>> {
    let mut choice = None;

    egui::ComboBox::from_id_salt(id)
        .selected_text(egui::RichText::new(current).font(crate::theme::regular(12.5)))
        .width(240.0)
        .show_ui(ui, |ui| {
            let search_id = ui.scope_id().with("assignee_query");
            let mut query = ui
                .data(|data| data.get_temp::<String>(search_id))
                .unwrap_or_default();

            ui.add(
                egui::TextEdit::singleline(&mut query)
                    .desired_width(240.0)
                    .hint_text("Поиск: имя или логин"),
            );
            ui.data_mut(|data| data.insert_temp(search_id, query.clone()));
            ui.separator();

            if ui
                .selectable_label(selected_login.is_empty(), "не назначен")
                .clicked()
            {
                choice = Some(None);
            }

            let needle = query.trim().to_lowercase();
            let mut suitable: Vec<&User> = users
                .iter()
                .filter(|user| !is_service_account(user))
                .filter(|user| {
                    needle.is_empty()
                        || user.display.to_lowercase().contains(&needle)
                        || user
                            .login
                            .as_deref()
                            .is_some_and(|login| login.to_lowercase().contains(&needle))
                })
                .collect();

            // Активные на доске — вперёд, остальные следом в исходном порядке.
            suitable.sort_by_key(|user| u8::from(!active.contains(&user.id)));

            let mut shown_active = false;
            let mut shown_others = false;

            for user in suitable {
                let Some(login) = user.login.clone() else {
                    continue;
                };
                let here = active.contains(&user.id);

                if here && !shown_active {
                    shown_active = true;
                    ui.label(
                        egui::RichText::new("Работают на этой доске")
                            .font(crate::theme::regular(10.5))
                            .color(crate::theme::MUTED),
                    );
                }
                if !here && !shown_others {
                    shown_others = true;
                    ui.label(
                        egui::RichText::new("Остальные сотрудники")
                            .font(crate::theme::regular(10.5))
                            .color(crate::theme::MUTED),
                    );
                }

                let picked = selected_login == login;
                if ui.selectable_label(picked, &user.display).clicked() {
                    choice = Some(Some(login));
                }
            }

            if shown_active || shown_others {
                return;
            }

            ui.label(
                egui::RichText::new("Никого не нашли")
                    .font(crate::theme::regular(11.5))
                    .color(crate::theme::MUTED),
            );
        });

    choice
}

/// Значок вложения: плитка с картинкой или файлом, имя — в подсказке.
///
/// Вложения показываются строкой мелких плиток: столбец с именами занимал
/// пол-экрана и сдвигал комментарии вниз.
pub fn attachment_tile(ui: &mut egui::Ui, is_image: bool, name: &str, size: u64) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let hovered = response.hovered();

    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(7),
        if hovered { GHOST } else { PANEL },
    );
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(7),
        egui::Stroke::new(1.0, if hovered { ACCENT } else { BORDER }),
        egui::StrokeKind::Inside,
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let color = if hovered { ACCENT } else { MUTED };
    let stroke = egui::Stroke::new(1.3, color);
    let inner = rect.shrink(9.0);

    if is_image {
        // Рамка с горкой и солнцем — узнаваемый значок картинки.
        ui.painter().rect_stroke(
            inner,
            egui::CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [
                egui::pos2(inner.left() + 1.5, inner.bottom() - 1.5),
                egui::pos2(inner.center().x - 1.0, inner.center().y + 0.5),
            ],
            stroke,
        );
        ui.painter().line_segment(
            [
                egui::pos2(inner.center().x - 1.0, inner.center().y + 0.5),
                egui::pos2(inner.right() - 1.5, inner.bottom() - 1.5),
            ],
            stroke,
        );
        ui.painter().circle_filled(
            egui::pos2(inner.right() - 3.5, inner.top() + 3.0),
            1.2,
            color,
        );
    } else {
        // Лист с загнутым углом.
        ui.painter().rect_stroke(
            inner,
            egui::CornerRadius::same(2),
            stroke,
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [
                egui::pos2(inner.right() - 4.0, inner.top()),
                egui::pos2(inner.right(), inner.top() + 4.0),
            ],
            stroke,
        );
    }

    response.on_hover_text(format!("{name} · {}", human_size(size)))
}

/// Основное действие: залитая кнопка во всю ширину.
///
/// Недоступная кнопка становится серой: полупрозрачный синий с белым текстом
/// читается плохо и не показывает, что нажимать пока нельзя.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> bool {
    let width = ui.available_width();
    let enabled = ui.is_enabled();
    let (fill, hover, color) = if enabled {
        (ACCENT, ACCENT_HOVER, Color32::WHITE)
    } else {
        (GHOST, GHOST, MUTED)
    };

    ui.scope(|ui| {
        let widgets = &mut ui.style_mut().visuals.widgets;
        for (state, background) in [
            (&mut widgets.inactive, fill),
            (&mut widgets.hovered, hover),
            (&mut widgets.active, hover),
        ] {
            state.weak_bg_fill = background;
            state.bg_stroke = egui::Stroke::NONE;
            state.corner_radius = egui::CornerRadius::same(8);
        }

        ui.add(
            egui::Button::new(
                egui::RichText::new(text)
                    .font(egui::FontId::proportional(14.0))
                    .color(color),
            )
            .min_size(Vec2::new(width, 40.0)),
        )
        .clicked()
    })
    .inner
}

/// Второстепенное действие: светлая кнопка с рамкой.
pub fn secondary_button(ui: &mut egui::Ui, text: &str) -> bool {
    let width = ui.available_width();
    let button = egui::Button::new(
        egui::RichText::new(text)
            .font(egui::FontId::proportional(13.0))
            .color(TEXT),
    )
    .fill(GHOST)
    .stroke(egui::Stroke::new(1.0, BORDER))
    .corner_radius(egui::CornerRadius::same(8))
    .min_size(Vec2::new(width, 34.0));

    ui.add(button).clicked()
}

/// Подпись над полем ввода.
pub fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(egui::FontId::proportional(12.0))
            .color(MUTED),
    );
}

/// Поле ввода во всю ширину карточки.
pub fn field(ui: &mut egui::Ui, value: &mut String, hint: &str, password: bool) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(ui.available_width())
            .password(password)
            .hint_text(hint)
            .font(egui::FontId::proportional(13.0))
            .margin(egui::Margin::symmetric(10, 8)),
    )
}

/// Разделитель с подписью посередине: «──── или ────».
pub fn divider(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    let height = 18.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let line = egui::Stroke::new(1.0, BORDER);
    let center = rect.center();

    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.5), MUTED);
    let width = galley.size().x + 16.0;

    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), center.y),
            egui::pos2(center.x - width / 2.0, center.y),
        ],
        line,
    );
    ui.painter().line_segment(
        [
            egui::pos2(center.x + width / 2.0, center.y),
            egui::pos2(rect.right(), center.y),
        ],
        line,
    );
    ui.painter().galley(
        egui::pos2(
            center.x - galley.size().x / 2.0,
            center.y - galley.size().y / 2.0,
        ),
        galley,
        MUTED,
    );
    ui.add_space(6.0);
}

/// Плашка с сообщением: ошибка или пояснение.
pub fn notice(ui: &mut egui::Ui, text: &str, danger: bool) {
    let (fill, color) = if danger {
        (DANGER_BG, DANGER)
    } else {
        (GHOST, MUTED)
    };

    egui::Frame::NONE
        .fill(fill)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(text)
                    .font(egui::FontId::proportional(12.0))
                    .color(color),
            );
        });
}

/// Мелкая подпись внизу карточки.
pub fn footnote(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(egui::FontId::proportional(11.0))
            .color(MUTED),
    );
}

/// Устойчивый цвет по имени: один и тот же человек всегда одного цвета.
fn color_for(name: &str) -> Color32 {
    const PALETTE: [Color32; 6] = [
        Color32::from_rgb(0x2F, 0x6F, 0xED),
        Color32::from_rgb(0x1E, 0x9E, 0x62),
        Color32::from_rgb(0xC2, 0x7B, 0x0E),
        Color32::from_rgb(0x8B, 0x5C, 0xF6),
        Color32::from_rgb(0xDE, 0x35, 0x35),
        Color32::from_rgb(0x0E, 0x9A, 0xA8),
    ];
    let sum: u32 = name.bytes().map(u32::from).sum();
    PALETTE[(sum as usize) % PALETTE.len()]
}

/// Кружок с инициалами.
pub fn avatar(ui: &mut egui::Ui, user: &User, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), size / 2.0, color_for(&user.display));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        user.initials(),
        FontId::proportional(size * 0.42),
        Color32::WHITE,
    );
}

/// Цвет приоритета по ключу Трекера.
///
/// Ключи задаёт сам Трекер: blocker, critical, important, normal, minor,
/// minimal, trivial.
pub fn priority_color(key: &str) -> Color32 {
    match key {
        "blocker" | "critical" => Color32::from_rgb(0xDE, 0x35, 0x35),
        "important" => Color32::from_rgb(0xE8, 0x84, 0x1B),
        "normal" => Color32::from_rgb(0x2F, 0x6F, 0xED),
        _ => Color32::from_rgb(0x94, 0x9E, 0xAD),
    }
}

/// Значок на кнопке. Рисуем сами: подходящих символов в шрифтах может не быть.
#[derive(Clone, Copy, Debug)]
pub enum Icon {
    /// Открыть в браузере: квадрат со стрелкой наружу.
    ExternalLink,
    /// Скопировать: два наложенных прямоугольника.
    Copy,
}

/// Кнопка-значок размером со строку текста.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), BG);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let color = if hovered { ACCENT } else { MUTED };
    let stroke = egui::Stroke::new(1.2, color);
    let inner = rect.shrink(5.0);

    match icon {
        Icon::ExternalLink => {
            // Рамка «окна» с вырезанным верхним правым углом и стрелка наружу.
            let window =
                egui::Rect::from_min_max(inner.min, egui::pos2(inner.max.x - 5.0, inner.max.y));
            ui.painter().rect_stroke(
                window,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );

            let tail = egui::pos2(inner.max.x, inner.min.y);
            let head = egui::pos2(inner.min.x + 3.0, inner.max.y - 3.0);
            ui.painter().line_segment([head, tail], stroke);
            ui.painter()
                .line_segment([tail, egui::pos2(tail.x - 4.0, tail.y)], stroke);
            ui.painter()
                .line_segment([tail, egui::pos2(tail.x, tail.y + 4.0)], stroke);
        }
        Icon::Copy => {
            let back = egui::Rect::from_min_size(
                egui::pos2(inner.min.x + 3.5, inner.min.y),
                inner.size() - Vec2::splat(3.5),
            );
            ui.painter().rect_stroke(
                back,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );

            let front = egui::Rect::from_min_size(inner.min, inner.size() - Vec2::splat(3.5));
            ui.painter()
                .rect_filled(front, egui::CornerRadius::same(2), PANEL);
            ui.painter().rect_stroke(
                front,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }

    response.on_hover_text(tooltip).clicked()
}

/// Размер файла по-человечески: «509 КБ», «2,2 МБ».
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;

    let value = bytes as f64;
    if value >= MB {
        format!("{:.1} МБ", value / MB).replace('.', ",")
    } else if value >= KB {
        format!("{:.0} КБ", value / KB)
    } else {
        format!("{bytes} Б")
    }
}

/// Цвет статуса по его категории.
///
/// Категории задаёт Трекер: `new`, `paused`, `inProgress`, `done`, `cancelled`.
/// `paused` — это ожидание («требуется информация», «ожидает деплоя»),
/// в веб-клиенте такие статусы жёлтые.
pub fn status_color(category: Option<&str>) -> Color32 {
    match category {
        Some("inProgress") => ACCENT,
        Some("paused") => Color32::from_rgb(0xB0, 0x7A, 0x00),
        Some("done") => Color32::from_rgb(0x1E, 0x9E, 0x62),
        Some("cancelled") => Color32::from_rgb(0xC0, 0x39, 0x39),
        Some("new") | None => Color32::from_rgb(0x5C, 0x6B, 0x85),
        Some(_) => MUTED,
    }
}

/// Сколько задача висит в статусе: «8 ч 28 мин», «3 дн 4 ч».
pub fn human_duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let minutes = seconds / 60;
    let hours = minutes / 60;
    let days = hours / 24;

    if days > 0 {
        let rest = hours % 24;
        format!("{days} дн {rest} ч")
    } else if hours > 0 {
        let rest = minutes % 60;
        format!("{hours} ч {rest} мин")
    } else if minutes > 0 {
        format!("{minutes} мин")
    } else {
        "меньше минуты".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_readable() {
        assert_eq!(human_duration(30), "меньше минуты");
        assert_eq!(human_duration(60 * 12), "12 мин");
        assert_eq!(human_duration(60 * (8 * 60 + 28)), "8 ч 28 мин");
        assert_eq!(human_duration(60 * 60 * 26), "1 дн 2 ч");
        assert_eq!(human_duration(-5), "меньше минуты");
    }

    #[test]
    fn status_colors_differ_by_category() {
        assert_ne!(status_color(Some("inProgress")), status_color(Some("done")));
        assert_ne!(status_color(Some("done")), status_color(Some("cancelled")));
        assert_eq!(status_color(Some("new")), status_color(None));
        assert_eq!(status_color(Some("странное")), MUTED);
    }

    #[test]
    fn robots_are_not_offered_as_assignee() {
        let robot = User::new("1", "Трекер-робот");
        let bot = User {
            login: Some("tracker-robot".to_owned()),
            ..User::new("2", "Служба")
        };
        let person = User {
            login: Some("ivan.petrov".to_owned()),
            ..User::new("3", "Иван Петров")
        };

        assert!(is_service_account(&robot));
        assert!(is_service_account(&bot));
        assert!(!is_service_account(&person));
    }

    #[test]
    fn sizes_are_human_readable() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(509_423), "497 КБ");
        assert_eq!(human_size(2_231_462), "2,1 МБ");
    }

    #[test]
    fn priority_colors_differ() {
        assert_ne!(priority_color("critical"), priority_color("normal"));
    }
}
