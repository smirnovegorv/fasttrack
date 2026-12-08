//! Мелкие переиспользуемые элементы интерфейса.

use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2};

use ft_core::User;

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

#[cfg(test)]
mod tests {
    use super::*;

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
