//! Вложения: плитки, значки и ключи кеша.
//!
//! Одно место для всех случаев — строка вложений в панели, картинки в описании
//! и в комментариях. Ключ кеша общий, поэтому одна и та же картинка грузится
//! один раз, независимо от того, где она показана.

use eframe::egui::{
    self, CornerRadius, CursorIcon, Rect, RichText, Sense, Stroke, TextureHandle, Ui, Vec2,
};
use ft_core::{Attachment, IssueKey};

use crate::theme::*;

/// Сторона плитки вложения.
const TILE: f32 = 46.0;

/// Ширина колонки с кнопками справа от плитки.
///
/// Место резервируется всегда: иначе при наведении плитка прыгала бы, а
/// кнопки, нарисованные поверх картинки, перекрывали её и мерцали.
const ACTIONS: f32 = 22.0;

/// Ключ миниатюры: она же показывается в тексте задачи и в списке вложений.
pub fn image_key(issue: &IssueKey, attachment_id: &str) -> String {
    format!("inline:{issue}:{attachment_id}")
}

/// Ключ полной картинки для окна просмотра.
pub fn full_image_key(issue: &IssueKey, attachment_id: &str) -> String {
    format!("full:{issue}:{attachment_id}")
}

/// Ключ аватарки. В ключ входит адрес: новая фотография — новый ключ,
/// поэтому старый кеш не приходится сбрасывать вручную.
pub fn avatar_key(url: &str) -> String {
    format!("avatar:{url}")
}

/// Номер вложения из адреса картинки в тексте.
///
/// Трекер пишет в описании относительные адреса вида
/// `/ajax/v2/attachments/1311?inline=true`, а скачать файл можно по адресу из
/// списка вложений задачи.
pub fn attachment_id_from_source(source: &str) -> Option<u64> {
    let start = source.find("attachments/")? + "attachments/".len();
    let digits: String = source[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Что пользователь сделал с плиткой.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentAction {
    /// Открыть окно просмотра.
    Open,
    /// Сохранить файл на диск.
    Download,
    /// Удалить вложение (с подтверждением).
    Remove,
}

/// Плитка вложения: для картинки — миниатюра, для остального — значок файла.
///
/// Справа от плитки зарезервировано место под «скачать» и «удалить»; кнопки
/// появляются при наведении, но картинку не перекрывают.
pub fn tile(
    ui: &mut Ui,
    attachment: &Attachment,
    texture: Option<&TextureHandle>,
) -> Option<AttachmentAction> {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(TILE + ACTIONS, TILE), Sense::click());
    let tile_rect = Rect::from_min_size(rect.min, Vec2::splat(TILE));
    let painter = ui.painter().clone();

    painter.rect_filled(tile_rect, CornerRadius::same(9), BG);

    match texture {
        Some(texture) => {
            // Картинка заполняет плитку: лишнее обрезается по центру.
            let native = texture.resolution_vec2();
            let scale = (TILE / native.x).max(TILE / native.y);
            let uv = {
                let visible_x = (TILE / (native.x * scale)).min(1.0);
                let visible_y = (TILE / (native.y * scale)).min(1.0);
                let inset_x = (1.0 - visible_x) / 2.0;
                let inset_y = (1.0 - visible_y) / 2.0;
                Rect::from_min_max(
                    egui::pos2(inset_x, inset_y),
                    egui::pos2(1.0 - inset_x, 1.0 - inset_y),
                )
            };
            painter.image(texture.id(), tile_rect, uv, egui::Color32::WHITE);
        }
        None => file_icon(ui, tile_rect, attachment),
    }

    painter.rect_stroke(
        tile_rect,
        CornerRadius::same(9),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let mut action = if response.clicked() {
        Some(AttachmentAction::Open)
    } else {
        None
    };

    // Кнопки сбоку от плитки, а не поверх неё: место под них зарезервировано,
    // поэтому при наведении ничего не прыгает и не перекрывает картинку.
    let button = Vec2::splat(18.0);
    let x = rect.right() - button.x;
    let download = Rect::from_min_size(egui::pos2(x, rect.top()), button);
    let remove = Rect::from_min_size(egui::pos2(x, rect.bottom() - button.y), button);

    if side_button(ui, download, "↓", "Скачать") {
        action = Some(AttachmentAction::Download);
    }
    if side_button(ui, remove, "×", "Удалить") {
        action = Some(AttachmentAction::Remove);
    }

    response.on_hover_text(tooltip(attachment));

    action
}

/// Кнопка сбоку от плитки: светлый квадрат со значком.
fn side_button(ui: &mut Ui, rect: Rect, glyph: &str, hint: &str) -> bool {
    let response = ui.put(
        rect,
        egui::Button::new(RichText::new(glyph).font(regular(12.0)).color(TEXT))
            .fill(PANEL)
            .corner_radius(CornerRadius::same(6)),
    );

    response.on_hover_text(hint).clicked()
}

/// Подсказка с именем и размером файла.
fn tooltip(attachment: &Attachment) -> String {
    format!("{}\n{}", attachment.name, human_size(attachment.size))
}

/// Значок файла: лист с загнутым углом и расширением.
fn file_icon(ui: &mut Ui, rect: Rect, attachment: &Attachment) {
    let painter = ui.painter().clone();
    let page = Rect::from_center_size(rect.center() - Vec2::new(0.0, 3.0), Vec2::new(18.0, 22.0));

    painter.rect_filled(page, CornerRadius::same(3), CARD);
    painter.rect_stroke(
        page,
        CornerRadius::same(3),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );

    // Строки текста на листе.
    for index in 0..3 {
        let y = page.top() + 7.0 + index as f32 * 4.0;
        painter.line_segment(
            [
                egui::pos2(page.left() + 4.0, y),
                egui::pos2(page.right() - 4.0, y),
            ],
            Stroke::new(1.0, MUTED),
        );
    }

    let extension = attachment
        .name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_uppercase())
        .filter(|extension| extension.len() <= 4)
        .unwrap_or_default();

    if !extension.is_empty() {
        painter.text(
            egui::pos2(rect.center().x, rect.bottom() - 7.0),
            egui::Align2::CENTER_CENTER,
            extension,
            regular(8.5),
            MUTED,
        );
    }
}

/// Размер файла словами: «12 КБ», «3,4 МБ».
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;

    let bytes = bytes as f64;
    if bytes >= MB {
        format!("{:.1} МБ", bytes / MB).replace('.', ",")
    } else if bytes >= KB {
        format!("{:.0} КБ", bytes / KB)
    } else {
        format!("{bytes:.0} Б")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_id_is_taken_from_the_source() {
        assert_eq!(
            attachment_id_from_source("/ajax/v2/attachments/1311?inline=true"),
            Some(1311)
        );
        assert_eq!(
            attachment_id_from_source("https://example.com/logo.png"),
            None
        );
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(human_size(512), "512 Б");
        assert_eq!(human_size(2048), "2 КБ");
        assert_eq!(human_size(3 * 1024 * 1024), "3,0 МБ");
    }

    #[test]
    fn thumbnail_and_full_keys_differ() {
        let issue = IssueKey::parse("ARCHGAN-1").expect("ключ");
        assert_ne!(image_key(&issue, "7"), full_image_key(&issue, "7"));
    }

    #[test]
    fn avatar_key_changes_with_the_photo() {
        let first = avatar_key("https://avatars.yandex.net/get-yapic/1/islands-200");
        let second = avatar_key("https://avatars.yandex.net/get-yapic/2/islands-200");
        assert_ne!(first, second, "новая фотография — новый ключ кеша");
        assert_eq!(
            first,
            avatar_key("https://avatars.yandex.net/get-yapic/1/islands-200")
        );
    }
}
