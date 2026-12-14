//! Вложения: плитки, значки, кнопки действий и ключи кеша.
//!
//! Одно место для всех случаев — строка вложений в панели, картинки в описании
//! и в комментариях. Ключ кеша общий, поэтому одна и та же картинка грузится
//! один раз, независимо от того, где она показана.

use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, TextureHandle, Ui, Vec2,
};
use ft_core::{Attachment, IssueKey};

use crate::theme::*;

/// Ширина плитки вложения вместе с подписью.
const CELL_WIDTH: f32 = 88.0;
/// Сторона миниатюры: крупнее прежней, чтобы под ней помещалось имя файла.
const IMAGE: f32 = 72.0;
/// Высота подписи под миниатюрой.
const LABEL_HEIGHT: f32 = 17.0;
/// Высота плитки целиком: миниатюра, зазор и подпись.
const CELL_HEIGHT: f32 = IMAGE + 4.0 + LABEL_HEIGHT;
/// Сколько символов имени файла показываем под миниатюрой.
const NAME_CHARS: usize = 14;
/// Сторона кнопки действия над вложением.
const ACTION: f32 = 18.0;
/// Зазор между плиткой и кнопками.
const ACTION_GAP: f32 = 2.0;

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

/// Номера вложений, на которые ссылается текст.
///
/// Ищем адреса `attachments/{id}` в тексте: так находятся и картинки, и роли
/// `:file`, и обычные markdown-ссылки. Повторные номера не дублируются.
pub fn ids_in_text(text: &str) -> Vec<u64> {
    let mut ids = Vec::new();
    let mut from = 0;

    while let Some(found) = text[from..].find("attachments/") {
        let start = from + found;
        if let Some(id) = attachment_id_from_source(&text[start..]) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        from = start + "attachments/".len();
    }

    ids
}

/// Что пользователь сделал с плиткой.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentAction {
    /// Сохранить файл на диск.
    Download,
    /// Удалить вложение (с подтверждением).
    Remove,
}

/// Плитка вложения: миниатюра с подписью, для остального — значок файла.
///
/// Имя под миниатюрой обрезается, полное видно в подсказке. Место под кнопки
/// действий не резервируется: они появляются при наведении поверх ряда сбоку
/// от плитки, поэтому много вложений помещается в строку.
/// Возвращает прямоугольник плитки и признак клика по ней.
pub fn tile(ui: &mut Ui, attachment: &Attachment, texture: Option<&TextureHandle>) -> (Rect, bool) {
    let (cell, response) =
        ui.allocate_exact_size(Vec2::new(CELL_WIDTH, CELL_HEIGHT), Sense::click());
    let image = Rect::from_min_size(
        egui::pos2(cell.center().x - IMAGE / 2.0, cell.top()),
        Vec2::splat(IMAGE),
    );
    let painter = ui.painter().clone();

    painter.rect_filled(image, CornerRadius::same(10), BG);

    match texture {
        Some(texture) => {
            // Картинка заполняет миниатюру: лишнее обрезается по центру.
            let native = texture.resolution_vec2();
            let scale = (IMAGE / native.x).max(IMAGE / native.y);
            let uv = {
                let visible_x = (IMAGE / (native.x * scale)).min(1.0);
                let visible_y = (IMAGE / (native.y * scale)).min(1.0);
                let inset_x = (1.0 - visible_x) / 2.0;
                let inset_y = (1.0 - visible_y) / 2.0;
                Rect::from_min_max(
                    egui::pos2(inset_x, inset_y),
                    egui::pos2(1.0 - inset_x, 1.0 - inset_y),
                )
            };
            painter.image(texture.id(), image, uv, egui::Color32::WHITE);
        }
        None => file_badge(ui, image, &attachment.name),
    }

    painter.rect_stroke(
        image,
        CornerRadius::same(10),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );

    painter.text(
        egui::pos2(cell.center().x, image.bottom() + 3.0),
        egui::Align2::CENTER_TOP,
        truncate_name(&attachment.name, NAME_CHARS),
        regular(10.5),
        MUTED,
    );

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let clicked = response.clicked();
    response.on_hover_text(tooltip(attachment));

    (cell, clicked)
}

/// Обрезает имя файла для подписи под миниатюрой.
///
/// Считаем символы, а не байты: имя может быть на кириллице, и разрезать его
/// посередине символа нельзя.
fn truncate_name(name: &str, limit: usize) -> String {
    if name.chars().count() <= limit {
        return name.to_owned();
    }

    let mut short: String = name.chars().take(limit.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// Какая плитка показывает кнопки: та, на которой курсор, или та, чьи кнопки
/// уже видны и наведены.
///
/// Состояние живёт в памяти egui, а не в модели: это чисто интерфейсная
/// мелочь, и она должна переживать кадры, пока курсор переезжает с плитки на
/// кнопку. Иначе кнопки исчезали бы в зазоре между ними.
pub fn shown_action(ui: &Ui, salt: &str, tiles: &[(Rect, String)]) -> Option<usize> {
    let pointer = ui.ctx().pointer_hover_pos()?;
    let limit = ui.clip_rect().right();
    let state = ui.make_persistent_id(("attachment_actions", salt));

    if let Some(shown) = ui.data(|data| data.get_temp::<String>(state)) {
        if let Some(index) = tiles
            .iter()
            .position(|(_, attachment_id)| attachment_id == &shown)
        {
            if action_area(tiles[index].0, limit).contains(pointer) {
                return Some(index);
            }
        }
    }

    let index = tiles.iter().position(|(rect, _)| rect.contains(pointer));

    ui.data_mut(|data| match index {
        Some(index) => {
            data.insert_temp(state, tiles[index].1.clone());
        }
        None => {
            data.remove_temp::<String>(state);
        }
    });

    index
}

/// Кнопки действий над плиткой: рисуются поверх ряда сбоку от неё.
///
/// Кнопки не занимают места в раскладке (`Ui::interact`, а не `Ui::put`),
/// поэтому появление не сдвигает соседние вложения. Если справа от плитки
/// места нет, кнопки встают слева — иначе последняя плитка у края панели
/// осталась бы без действий.
pub fn actions(ui: &mut Ui, tile: Rect, attachment: &Attachment) -> Option<AttachmentAction> {
    let (download, remove) = action_rects(tile, ui.clip_rect().right());
    let mut action = None;

    if action_button(
        ui,
        download,
        ui.make_persistent_id(("attachment_download", attachment.id.as_str())),
        Glyph::Download,
        "Скачать",
    ) {
        action = Some(AttachmentAction::Download);
    }

    if action_button(
        ui,
        remove,
        ui.make_persistent_id(("attachment_remove", attachment.id.as_str())),
        Glyph::Remove,
        "Удалить",
    ) {
        action = Some(AttachmentAction::Remove);
    }

    action
}

/// Кнопка «Скачать» над плиткой.
///
/// Нужна там, где удалять вложение нельзя — например, под комментарием:
/// `salt` разводит идентификаторы кнопок одной и той же картинки в разных
/// местах панели.
pub fn download_in(ui: &mut Ui, tile: Rect, attachment: &Attachment, salt: &str) -> bool {
    let (download, _) = action_rects(tile, ui.clip_rect().right());
    action_button(
        ui,
        download,
        ui.make_persistent_id((salt, "attachment_download", attachment.id.as_str())),
        Glyph::Download,
        "Скачать",
    )
}

/// Место кнопок: сверху и снизу с той стороны плитки, где есть ширина.
fn action_rects(tile: Rect, right_limit: f32) -> (Rect, Rect) {
    let right = tile.right() + ACTION_GAP;
    let x = if right + ACTION <= right_limit - ACTION_GAP {
        right
    } else {
        (tile.left() - ACTION_GAP - ACTION).max(0.0)
    };

    (
        Rect::from_min_size(egui::pos2(x, tile.top()), Vec2::splat(ACTION)),
        Rect::from_min_size(egui::pos2(x, tile.bottom() - ACTION), Vec2::splat(ACTION)),
    )
}

/// Область наведения плитки вместе с её кнопками.
fn action_area(tile: Rect, right_limit: f32) -> Rect {
    let (top, bottom) = action_rects(tile, right_limit);
    tile.union(top).union(bottom)
}

#[derive(Clone, Copy)]
enum Glyph {
    Download,
    Remove,
}

/// Кнопка действия: светлый квадрат со значком, нарисованным вручную.
fn action_button(ui: &mut Ui, rect: Rect, id: Id, glyph: Glyph, hint: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();
    let radius = CornerRadius::same(6);

    painter.rect_filled(
        rect,
        radius,
        if hovered {
            Color32::from_rgb(0xF3, 0xF7, 0xFF)
        } else {
            PANEL
        },
    );
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, if hovered { ACCENT } else { BORDER }),
        egui::StrokeKind::Inside,
    );

    let stroke = Stroke::new(1.4, if hovered { ACCENT } else { TEXT });
    let center = rect.center();

    match glyph {
        Glyph::Download => {
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y - 4.5),
                    egui::pos2(center.x, center.y + 3.5),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y + 4.0),
                    egui::pos2(center.x - 3.0, center.y + 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y + 4.0),
                    egui::pos2(center.x + 3.0, center.y + 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x - 4.5, center.y + 6.0),
                    egui::pos2(center.x + 4.5, center.y + 6.0),
                ],
                stroke,
            );
        }
        Glyph::Remove => {
            painter.line_segment(
                [center + Vec2::new(-3.0, -3.0), center + Vec2::new(3.0, 3.0)],
                stroke,
            );
            painter.line_segment(
                [center + Vec2::new(3.0, -3.0), center + Vec2::new(-3.0, 3.0)],
                stroke,
            );
        }
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    response.on_hover_text(hint).clicked()
}

/// Подсказка с именем и размером файла.
fn tooltip(attachment: &Attachment) -> String {
    format!("{}\n{}", attachment.name, human_size(attachment.size))
}

/// Значок файла: лист с загнутым углом и расширением.
///
/// Рисуется вручную: символов для разных типов файлов в шрифтах нет, а
/// расширение показывает, что за файл, лучше любого значка. Размер листа
/// считается от прямоугольника, поэтому значок работает и в крупной плитке,
/// и в маленькой карточке файла в тексте.
pub fn file_badge(ui: &Ui, rect: Rect, name: &str) {
    let painter = ui.painter();
    let page = Vec2::new(
        (rect.width() * 0.42).max(18.0),
        (rect.height() * 0.5).max(22.0),
    );
    let page = Rect::from_center_size(rect.center() - Vec2::new(0.0, page.y * 0.1), page);

    painter.rect_filled(page, CornerRadius::same(3), CARD);
    painter.rect_stroke(
        page,
        CornerRadius::same(3),
        Stroke::new(1.0, BORDER),
        egui::StrokeKind::Inside,
    );

    // Строки текста на листе.
    for index in 0..3 {
        let y = page.top() + page.height() * (0.32 + index as f32 * 0.17);
        let inset = (page.width() * 0.2).max(4.0);
        painter.line_segment(
            [
                egui::pos2(page.left() + inset, y),
                egui::pos2(page.right() - inset, y),
            ],
            Stroke::new(1.0, MUTED),
        );
    }

    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_uppercase())
        .filter(|extension| extension.len() <= 4)
        .unwrap_or_default();

    if !extension.is_empty() {
        painter.text(
            egui::pos2(page.center().x, page.bottom() - 3.0),
            egui::Align2::CENTER_BOTTOM,
            extension,
            regular((page.height() * 0.24).clamp(7.0, 11.0)),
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
    fn ids_are_collected_from_the_whole_text() {
        let text = "До ![a](/ajax/v2/attachments/7?inline=true) и \
                    :file[b](/ajax/v2/attachments/9?inline=true){type=\"text/plain\"} \
                    ещё раз ![a](/ajax/v2/attachments/7?inline=true)";
        assert_eq!(ids_in_text(text), vec![7, 9]);
        assert!(ids_in_text("без вложений").is_empty());
    }

    #[test]
    fn a_longer_id_does_not_produce_a_short_one() {
        assert_eq!(
            ids_in_text("![a](/ajax/v2/attachments/29370?inline=true)"),
            vec![29370]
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

    fn cell() -> Rect {
        Rect::from_min_size(egui::pos2(100.0, 100.0), Vec2::new(CELL_WIDTH, CELL_HEIGHT))
    }

    #[test]
    fn actions_stand_to_the_right_of_the_tile() {
        let tile = cell();
        let (download, remove) = action_rects(tile, 600.0);

        assert!(download.left() >= tile.right(), "кнопки сбоку от плитки");
        assert!((download.width() - ACTION).abs() < 0.01);
        assert_eq!(download.top(), tile.top());
        assert_eq!(remove.bottom(), tile.bottom());
        assert!((download.left() - remove.left()).abs() < 0.01);
    }

    #[test]
    fn actions_flip_to_the_left_at_the_panel_edge() {
        let tile = cell();
        let (download, _) = action_rects(tile, tile.right() + ACTION);

        assert!(
            download.right() <= tile.left(),
            "у правого края кнопки встают слева"
        );
    }

    #[test]
    fn hover_area_joins_the_tile_and_its_buttons() {
        let tile = cell();
        let area = action_area(tile, 600.0);

        assert!(area.contains(tile.center()));
        assert!(
            area.contains(egui::pos2(tile.right() + 1.0, tile.top() + 1.0)),
            "зазор до кнопок тоже считается наведением"
        );
        assert!(!area.contains(egui::pos2(
            tile.right() + ACTION_GAP + ACTION + 2.0,
            tile.top()
        )));
    }

    #[test]
    fn long_names_are_cut_for_the_label() {
        assert_eq!(truncate_name("short.pdf", NAME_CHARS), "short.pdf");

        let cut = truncate_name("126955_border.geojson", NAME_CHARS);
        assert_eq!(cut.chars().count(), NAME_CHARS);
        assert!(cut.ends_with('…'));
        assert!(cut.starts_with("126955_bord"));
    }

    #[test]
    fn cyrillic_names_are_cut_by_chars_not_bytes() {
        let cut = truncate_name("Схема_генерального_плана.pdf", NAME_CHARS);
        assert_eq!(cut.chars().count(), NAME_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn tile_reserves_room_for_the_name() {
        let attachment = Attachment {
            id: "7".to_owned(),
            name: "126955_blocks_upd.geojson".to_owned(),
            mime_type: "application/json".to_owned(),
            size: 2048,
            content_url: "https://example/attachments/7".to_owned(),
            thumbnail_url: None,
            width: None,
            height: None,
        };

        egui::__run_test_ui(|ui| {
            let (cell, clicked) = tile(ui, &attachment, None);

            assert_eq!(cell.width(), CELL_WIDTH);
            assert_eq!(cell.height(), CELL_HEIGHT);
            assert!(!clicked);
            assert!(
                cell.height() > IMAGE + LABEL_HEIGHT,
                "под подписью остаётся место"
            );
        });
    }
}
