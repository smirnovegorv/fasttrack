//! Мелкие переиспользуемые элементы интерфейса.

use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2};

use ft_core::User;

use crate::theme::{ACCENT, BG, MUTED, PANEL};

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
pub fn priority_color(key: &str) -> Color32 {
    match key {
        "critical" | "blocker" => Color32::from_rgb(0xDE, 0x35, 0x35),
        "high" => Color32::from_rgb(0xE8, 0x84, 0x1B),
        "low" | "trivial" => Color32::from_rgb(0x94, 0x9E, 0xAD),
        _ => Color32::from_rgb(0x2F, 0x6F, 0xED),
    }
}

/// Короткая метка приоритета.
pub fn priority_badge(key: &str) -> &'static str {
    match key {
        "critical" | "blocker" => "P1",
        "high" => "P2",
        "low" | "trivial" => "P4",
        _ => "P3",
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
/// Категории задаёт Трекер: `new`, `inProgress`, `done`, `cancelled`.
pub fn status_color(category: Option<&str>) -> Color32 {
    match category {
        Some("inProgress") => ACCENT,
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
    fn sizes_are_human_readable() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(509_423), "497 КБ");
        assert_eq!(human_size(2_231_462), "2,1 МБ");
    }

    #[test]
    fn priorities_map_to_badges() {
        assert_eq!(priority_badge("critical"), "P1");
        assert_eq!(priority_badge("high"), "P2");
        assert_eq!(priority_badge("normal"), "P3");
        assert_eq!(priority_badge("low"), "P4");
        assert_eq!(priority_badge("unknown"), "P3");
    }

    #[test]
    fn priority_colors_differ() {
        assert_ne!(priority_color("critical"), priority_color("normal"));
    }
}
