//! Окно уведомлений: что изменилось в задачах, где я исполнитель или наблюдатель.
//!
//! Сами уведомления ставит модель: она сравнивает задачи с прошлой проверкой
//! (`BoardModel::apply_watch`). Окно только показывает список и говорит, какую
//! задачу открыть. Его можно перетащить за заголовок и растянуть: уведомления
//! читают, а не пробегают глазами, и длинный список удобнее видеть целиком.

use eframe::egui::{self, RichText};

use crate::model::Notification;
use crate::theme::*;

/// Что случилось в окне за кадр.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// Номер уведомления, по которому щёлкнули.
    pub open: Option<usize>,
    /// Попросили очистить весь список.
    pub clear: bool,
    /// Окно закрыли: всё в нём можно считать прочитанным.
    pub closed: bool,
}

/// Рисует окно уведомлений. `open` сбрасывается, когда окно закрыли.
pub fn window(ctx: &egui::Context, open: &mut bool, items: &[Notification]) -> Picked {
    let mut picked = Picked::default();
    let mut visible = *open;

    // Размер по умолчанию знаем, поэтому окно ставится по центру явным
    // смещением: `pivot` менял бы место и при растягивании.
    let default_size = egui::vec2(460.0, 360.0);

    egui::Window::new("Уведомления")
        // Постоянный id: окно запоминает место и размер, которые ему дали.
        .id(egui::Id::unique("notifications_window"))
        .collapsible(false)
        .resizable(true)
        .default_size(default_size)
        .min_size([340.0, 200.0])
        // По центру окно стоит только при первом показе, дальше его двигают
        // за заголовок: `anchor` запрещал бы перетаскивание.
        .default_pos(ctx.content_rect().center() - default_size * 0.5)
        .open(&mut visible)
        .show(ctx, |ui| {
            // Кнопка занимает своё место снизу, список — остаток. Иначе окно
            // росло бы само: при авторасширении egui умеет только увеличивать.
            egui::Panel::bottom("notifications_actions")
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show(ui, |ui| {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !items.is_empty(),
                                egui::Button::new(
                                    RichText::new("Очистить уведомления").font(regular(11.5)),
                                ),
                            )
                            .clicked()
                        {
                            picked.clear = true;
                        }
                        if ui
                            .button(RichText::new("Закрыть").font(regular(11.5)))
                            .clicked()
                        {
                            picked.closed = true;
                        }
                    });
                });

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("notifications_list")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if items.is_empty() {
                                ui.label(
                                    RichText::new("Пока ничего нового")
                                        .font(regular(12.5))
                                        .color(MUTED()),
                                );
                                return;
                            }

                            let width = ui.available_width();
                            for (index, item) in items.iter().enumerate() {
                                let text = format!("{}\n{} · {}", item.text, item.key, item.title);
                                let response = ui.add(
                                    egui::Button::new(RichText::new(text).font(regular(12.0)))
                                        .wrap()
                                        .min_size(egui::vec2(width, 0.0))
                                        .fill(if item.unread { GHOST() } else { PANEL() }),
                                );
                                if response.on_hover_text("Открыть задачу").clicked() {
                                    picked.open = Some(index);
                                }
                                ui.add_space(4.0);
                            }
                        });
                });
        });

    // Крестик закрывает окно сам, кнопка «Закрыть» — через `picked`.
    if picked.closed || !visible {
        *open = false;
        picked.closed = true;
    }

    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_core::IssueKey;

    fn item(text: &str) -> Notification {
        Notification {
            key: IssueKey::parse("A-1").expect("ключ корректен"),
            title: "Проверка уведомлений".to_owned(),
            text: text.to_owned(),
            unread: true,
        }
    }

    fn sample() -> Vec<Notification> {
        vec![
            item("Статус: Открыт → В работе"),
            item("Новый комментарий"),
            item("Вам назначили задачу"),
        ]
    }

    /// Кадр окна с указанными событиями ввода.
    fn run_pass(
        ctx: &egui::Context,
        open: &mut bool,
        items: &[Notification],
        events: Vec<egui::Event>,
    ) -> Picked {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };

        let mut picked = Picked::default();
        let mut output = ctx.run_pass(input, |ctx| {
            picked = window(ctx, open, items);
        });
        // Текстуры — забота настоящего окна: в тесте их некому применить.
        output.textures_delta.clear();

        picked
    }

    fn window_rect(ctx: &egui::Context) -> egui::Rect {
        ctx.memory(|memory| memory.area_rect(egui::Id::unique("notifications_window")))
            .expect("окно нарисовано")
    }

    fn pressed(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// Тянет указатель из одной точки в другую: нажатие и движение — разными
    /// кадрами, иначе egui не считает это перетаскиванием.
    fn drag(
        ctx: &egui::Context,
        open: &mut bool,
        items: &[Notification],
        from: egui::Pos2,
        to: egui::Pos2,
    ) {
        run_pass(ctx, open, items, vec![egui::Event::PointerMoved(from)]);
        run_pass(ctx, open, items, vec![pressed(from, true)]);
        for pos in [from.lerp(to, 0.5), to] {
            run_pass(ctx, open, items, vec![egui::Event::PointerMoved(pos)]);
        }
        run_pass(ctx, open, items, vec![pressed(to, false)]);
        run_pass(ctx, open, items, Vec::new());
    }

    #[test]
    fn window_renders_its_items() {
        let ctx = egui::Context::default();
        let mut open = true;

        let picked = run_pass(&ctx, &mut open, &sample(), Vec::new());

        assert!(open, "окно остаётся открытым");
        assert!(picked.open.is_none(), "без нажатий ничего не открывается");
        assert!(!picked.closed);
        assert!(window_rect(&ctx).width() >= 340.0);
    }

    /// Окно перетаскивается за заголовок. С `anchor(...)` оно стояло бы на
    /// месте, и уведомления нельзя было бы отодвинуть от доски.
    #[test]
    fn window_moves_when_dragged_by_title() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut open = true;
        let items = sample();

        run_pass(&ctx, &mut open, &items, Vec::new());
        let before = window_rect(&ctx);
        let grip = egui::pos2(before.center().x, before.top() + 10.0);

        drag(&ctx, &mut open, &items, grip, grip + egui::vec2(60.0, 40.0));

        let after = window_rect(&ctx);
        assert!(
            (after.left() - before.left() - 60.0).abs() < 6.0
                && (after.top() - before.top() - 40.0).abs() < 6.0,
            "окно не перетащилось: было {before:?}, стало {after:?}"
        );
    }

    /// Размер окна меняется: у длинного списка его растягивают, чтобы видеть
    /// больше уведомлений сразу.
    #[test]
    fn window_resizes_from_the_corner() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut open = true;
        let items = sample();

        run_pass(&ctx, &mut open, &items, Vec::new());
        let before = window_rect(&ctx);
        // За уголок берёмся у нижнего правого края: там у окна ручка размера.
        let grip = before.right_bottom() - egui::vec2(2.0, 2.0);

        drag(&ctx, &mut open, &items, grip, grip + egui::vec2(80.0, 60.0));

        let after = window_rect(&ctx);
        assert!(
            after.width() > before.width() + 20.0 && after.height() > before.height() + 20.0,
            "окно не растянулось: было {before:?}, стало {after:?}"
        );
    }

    /// Окно не растёт само по себе: список получает остаток высоты, а не
    /// складывается с ней.
    #[test]
    fn window_does_not_grow_on_its_own() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        ctx.set_pixels_per_point(1.25);
        let mut open = true;

        let mut heights = Vec::new();
        for _ in 0..8 {
            run_pass(&ctx, &mut open, &sample(), Vec::new());
            heights.push(window_rect(&ctx).height());
        }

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
}
