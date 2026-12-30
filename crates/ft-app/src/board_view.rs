//! Доска: колонки, карточки, обложки, перетаскивание и сворачивание колонок.
//!
//! Доска — одно полотно: и вертикальная, и горизонтальная прокрутка двигают
//! всё сразу, а не отдельные колонки. Поэтому колонки не имеют собственной
//! прокрутки и растут по высоте содержимого.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, style::ScrollAnimation, Align, Align2, CornerRadius, CursorIcon, Frame, Layout, Margin,
    Pos2, Rect, RichText, Sense, Stroke, Vec2,
};
use ft_core::{Board, BoardColumn, Issue, IssueKey, User};

use crate::theme::*;
use crate::widgets::{
    avatar, human_duration, icon_button, paint_icon, priority_color, status_color, Icon,
};

/// Ширина колонки: край больше не тянется, ширина одна для всех.
pub const COLUMN_WIDTH_DEFAULT: f32 = 300.0;

const COLUMN_GAP: f32 = 12.0;
const COLUMN_PADDING: f32 = 10.0;
const CARD_GAP: f32 = 8.0;
/// Пропорции обложки на карточке: кадр 3:1, как у Трекера. Картинка
/// заполняет его целиком, лишнее обрезается по центру.
const COVER_ASPECT: f32 = 3.0;
/// Ширина свёрнутой колонки: название, счётчик и кнопка «развернуть».
const COLLAPSED_WIDTH: f32 = 44.0;
/// Полоса у края доски, у которой перетаскиваемая карточка запускает
/// автопрокрутку. Дальше от края прокрутка не нужна.
const AUTO_SCROLL_EDGE: f32 = 48.0;
/// Скорость автопрокрутки у самого края и на границе полосы, точки в секунду.
const AUTO_SCROLL_MIN_SPEED: f32 = 90.0;
const AUTO_SCROLL_MAX_SPEED: f32 = 900.0;

/// Что тащат: только ключ задачи, остальное доска и так знает.
#[derive(Clone, Debug)]
struct CardDrag {
    key: IssueKey,
}

#[derive(Debug)]
pub enum BoardAction {
    Select(IssueKey),
    Move {
        key: IssueKey,
        status_key: String,
    },
    /// Клик мимо карточек: выделение и панель задачи закрываются.
    Deselect,
    /// Правая кнопка по карточке: выбрано действие из меню.
    CardMenu {
        key: IssueKey,
        action: CardMenuAction,
    },
    /// Колонку свернули или развернули: набор свёрнутых хранит модель,
    /// потому что он сохраняется в настройках.
    ToggleColumn {
        id: String,
        collapsed: bool,
    },
}

/// Действия в меню карточки.
///
/// Только то, что не требует открывать задачу: открыть, перейти в браузер,
/// скопировать адрес или ключ и назначить себя исполнителем.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardMenuAction {
    Open,
    OpenInBrowser,
    CopyLink,
    CopyKey,
    AssignToMe,
}

/// Что доска вернула за кадр.
#[derive(Debug, Default)]
pub struct BoardOutput {
    pub action: Option<BoardAction>,
    /// Куда прокручена доска: приложение сохраняет это между запусками.
    pub offset: Vec2,
}

/// Рисует доску и возвращает действие пользователя, если оно было.
///
/// `collapsed` — свёрнутые колонки из модели: доска их только читает, а
/// решение о сворачивании возвращает действием `BoardAction::ToggleColumn`.
/// `restore_offset` — прокрутка из прошлого запуска: применяется один раз,
/// в первом кадре после запуска.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    board: &Board,
    issues: &[Issue],
    images: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    me: Option<&User>,
    collapsed: &HashSet<String>,
    height_hint: &mut f32,
    restore_offset: Option<Vec2>,
) -> BoardOutput {
    let mut action = None;
    // Колонки одинаковой высоты: фон самой длинной задаёт высоту всей доски.
    // Высоту узнаём по прошлому кадру — за кадр это незаметно.
    let viewport = ui.available_height();
    let min_height = height_hint.max(viewport).max(240.0);
    let mut tallest: f32 = 0.0;

    // Средняя кнопка мыши тянет доску, как полотно в графическом редакторе:
    // курсор становится «во все стороны», а полотно едет за ним.
    let panning = pan_with_middle_button(ui);

    // Карточку, подтаскиваемую к левому или правому краю, доска прокручивает
    // сама: иначе колонки, не помещающиеся на экран, недостижимы.
    auto_scroll_while_dragging(ui, ui.max_rect());

    let mut scroll = egui::ScrollArea::both()
        .auto_shrink([false, false])
        // Иначе перетаскивание карточки или края колонки прокручивает доску.
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        });
    if let Some(offset) = restore_offset {
        scroll = scroll
            .horizontal_scroll_offset(offset.x)
            .vertical_scroll_offset(offset.y);
    }

    let area = scroll.show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            for column in &board.columns {
                let in_column: Vec<&Issue> = issues
                    .iter()
                    .filter(|issue| {
                        column
                            .statuses
                            .iter()
                            .any(|status| status.key == issue.status.key)
                    })
                    .collect();

                let (column_action, rendered) = column_view(
                    ui,
                    column,
                    &in_column,
                    images,
                    organization,
                    selected,
                    me,
                    collapsed,
                    min_height,
                );
                if let Some(next) = column_action {
                    action = Some(next);
                }
                tallest = tallest.max(rendered);

                ui.add_space(COLUMN_GAP);
            }
        });
    });

    // Высоту самой длинной колонки применяем на следующем кадре. Без просьбы
    // перерисовать этот кадр может не наступить: окно рисуется только на
    // события мыши и клавиатуры.
    let previous = *height_hint;
    let measured = tallest.max(viewport);
    if (measured - previous).abs() > 1.0 {
        ui.ctx().request_repaint();
    }
    *height_hint = measured;

    drag_ghost(ui);

    // Курсор ставим последним: иначе карточка или край колонки перебьют его
    // своим «рука»/«изменить ширину» уже после нас.
    if panning {
        ui.ctx().set_cursor_icon(CursorIcon::AllScroll);
    }

    // Клик по пустому месту доски закрывает панель задачи. Проверяем после
    // отрисовки: если ни карточка, ни зона приёма клик не забрали — значит он
    // пришёлся на фон. Только левая кнопка: правая открывает меню карточки
    // и не должна закрывать открытую задачу.
    //
    // Доска должна быть верхним слоем под указателем: окно диалога или
    // выпадающий список поверх неё перекрывают её. Иначе клик по кнопке
    // «Добавить связь» сначала закрывал бы панель задачи, и обработчик кнопки
    // уже не находил, что с чем связывать.
    if action.is_none() {
        let clicked = ui.input(|input| input.pointer.primary_clicked());
        let over_board = ui.ctx().rect_contains_pointer(ui.layer_id(), ui.max_rect());
        if deselects_board(clicked, over_board) {
            action = Some(BoardAction::Deselect);
        }
    }

    BoardOutput {
        action,
        offset: area.state.clamped_offset(),
    }
}

/// Закрывает ли клик панель задачи.
///
/// `over_board` ложно, когда под указателем другое окно: диалог, меню или
/// подсказка. Такой клик принадлежит им, а не доске.
fn deselects_board(clicked: bool, over_board: bool) -> bool {
    clicked && over_board
}

/// Тянет доску средней кнопкой мыши. `true` — кнопка зажата над доской.
///
/// Курсор становится «во все стороны»: видно, что тянется полотно, а не
/// карточка. Смещение уходит в ближайшую полосу прокрутки — доску.
fn pan_with_middle_button(ui: &egui::Ui) -> bool {
    let (middle, delta, pointer) = ui.input(|input| {
        (
            input.pointer.middle_down(),
            input.pointer.delta(),
            input.pointer.interact_pos(),
        )
    });

    if !middle || !pointer.is_some_and(|position| ui.max_rect().contains(position)) {
        return false;
    }

    if delta != Vec2::ZERO {
        // Полотно едет за курсором: полосе прокрутки нужно обратное смещение.
        ui.scroll_with_delta(delta);
    }

    true
}

/// Прокручивает доску, пока карточку держат у левого или правого края окна.
///
/// Смещение уходит в ту же полосу прокрутки, что и у средней кнопки: полоса
/// читает его в конце кадра. Пока карточка у края, просим перерисовку —
/// иначе без движения мыши кадров больше не будет и прокрутка остановится.
fn auto_scroll_while_dragging(ui: &egui::Ui, viewport: Rect) {
    if !egui::DragAndDrop::has_payload_of_type::<CardDrag>(ui.ctx()) {
        return;
    }
    let Some(pointer) = ui.ctx().pointer_interact_pos() else {
        return;
    };
    let dt = ui.input(|input| input.stable_dt);
    let delta = auto_scroll_delta(viewport, pointer, dt);
    if delta == Vec2::ZERO {
        return;
    }

    // `scroll_with_delta` передаёт смещение как есть, а полоса прокрутки
    // инвертирует его сама: чтобы содержимое уехало вправо, передаём минус.
    ui.scroll_with_delta_animation(-delta, ScrollAnimation::none());
    ui.ctx().request_repaint();
}

/// Насколько сдвинуть полосу прокрутки за кадр при перетаскивании.
///
/// Возвращает изменение смещения: положительное — вправо (содержимое едет
/// влево), отрицательное — влево. Скорость растёт по мере приближения к краю.
fn auto_scroll_delta(viewport: Rect, pointer: Pos2, dt: f32) -> Vec2 {
    if viewport.width() <= 0.0 || !viewport.y_range().contains(pointer.y) {
        return Vec2::ZERO;
    }

    let edge = AUTO_SCROLL_EDGE.min(viewport.width() / 2.0);
    if edge <= 0.0 {
        return Vec2::ZERO;
    }

    let from_left = pointer.x - viewport.left();
    let from_right = viewport.right() - pointer.x;
    let (distance, direction) = if from_left < edge {
        (from_left, -1.0)
    } else if from_right < edge {
        (from_right, 1.0)
    } else {
        return Vec2::ZERO;
    };

    let closeness = (1.0 - distance / edge).clamp(0.0, 1.0);
    let speed = AUTO_SCROLL_MIN_SPEED + (AUTO_SCROLL_MAX_SPEED - AUTO_SCROLL_MIN_SPEED) * closeness;
    let dt = dt.clamp(0.0, 0.1);
    Vec2::new(speed * dt * direction, 0.0)
}

/// Зона приёма карточек для одного статуса.///
/// `dnd_drop_zone` из egui здесь не подходит: он закрашивает область фоном
/// виджета, и пустые колонки выглядят как белые прямоугольники. Поэтому зону
/// делаем сами — подсветка появляется только пока тащат карточку.
fn drop_zone(
    ui: &mut egui::Ui,
    status_key: &str,
    filled: bool,
    contents: impl FnOnce(&mut egui::Ui) -> Option<IssueKey>,
) -> (Option<IssueKey>, Option<std::sync::Arc<CardDrag>>) {
    let inner = ui.scope(|ui| {
        ui.set_width(ui.available_width());
        if !filled {
            // Пустая зона должна оставаться видимой целью перетаскивания.
            ui.set_min_height(28.0);
        }
        contents(ui)
    });

    let rect = inner.response.rect;
    let response = ui.interact(
        rect,
        ui.scope_id().with(("drop_zone", status_key)),
        Sense::hover(),
    );

    let dragging = egui::DragAndDrop::has_payload_of_type::<CardDrag>(ui.ctx());
    if dragging && response.contains_pointer() {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.5, ACCENT()),
            egui::StrokeKind::Inside,
        );
    }

    (inner.inner, response.dnd_release_payload::<CardDrag>())
}

#[allow(clippy::too_many_arguments)]
fn column_view(
    ui: &mut egui::Ui,
    column: &BoardColumn,
    issues: &[&Issue],
    images: &HashMap<String, egui::TextureHandle>,
    organization: &str,
    selected: Option<&IssueKey>,
    me: Option<&User>,
    collapsed: &HashSet<String>,
    min_height: f32,
) -> (Option<BoardAction>, f32) {
    // Свёрнутая колонка — узкая полоса: задачи в ней не показываются.
    if collapsed.contains(&column.id) {
        let (expand, height) = collapsed_column(ui, column, issues.len(), min_height);
        let action = expand.then(|| BoardAction::ToggleColumn {
            id: column.id.clone(),
            collapsed: false,
        });
        return (action, height);
    }

    let mut action = None;
    // Колонка может объединять несколько статусов: тогда у каждого своя зона
    // перетаскивания, и статус берётся от той зоны, куда отпустили карточку.
    let multiple = column.statuses.len() > 1;

    // Высоту не задаём: колонка должна уметь вырасти по содержимому —
    // иначе не измерить самую длинную.
    let inner = ui.vertical(|ui| {
        ui.set_width(COLUMN_WIDTH_DEFAULT);
        Frame::NONE
            .fill(COLUMN())
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::same(COLUMN_PADDING as i8))
            .show(ui, |ui| {
                ui.set_width(COLUMN_WIDTH_DEFAULT - 2.0 * COLUMN_PADDING);
                // Колонка растёт по содержимому: прокручивается вся доска.
                ui.set_min_height(min_height - 2.0 * COLUMN_PADDING);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(&column.name).font(bold(14.0)).color(TEXT()));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(issues.len().to_string())
                            .font(mono(11.0))
                            .color(MUTED()),
                    );

                    ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                        if icon_button(ui, Icon::Collapse, "Свернуть колонку") {
                            action = Some(BoardAction::ToggleColumn {
                                id: column.id.clone(),
                                collapsed: true,
                            });
                        }
                    });
                });
                ui.add_space(6.0);

                for status in &column.statuses {
                    let in_status: Vec<&Issue> = issues
                        .iter()
                        .copied()
                        .filter(|issue| issue.status.key == status.key)
                        .collect();

                    if multiple {
                        ui.label(
                            RichText::new(&status.display)
                                .font(regular(11.0))
                                .color(MUTED()),
                        );
                    }

                    let mut card_menu = None;
                    let (clicked, dropped) =
                        drop_zone(ui, &status.key, !in_status.is_empty(), |ui| {
                            let mut clicked = None;
                            for issue in &in_status {
                                let cover = issue
                                    .cover
                                    .as_ref()
                                    .and_then(|cover| images.get(&cover.cache_key(organization)));
                                let is_selected = selected.is_some_and(|key| key == &issue.key);
                                let avatar = issue
                                    .assignee
                                    .as_ref()
                                    .and_then(|assignee| {
                                        assignee.avatar_url.as_ref().or_else(|| {
                                            me.filter(|me| me.id == assignee.id)
                                                .and_then(|me| me.avatar_url.as_ref())
                                        })
                                    })
                                    .and_then(|url| {
                                        images.get(&crate::attachments::avatar_key(url))
                                    });
                                let (opened, menu) =
                                    card(ui, issue, cover, avatar, is_selected, me);
                                if let Some(key) = opened {
                                    clicked = Some(key);
                                }
                                if let Some(menu) = menu {
                                    card_menu = Some((issue.key.clone(), menu));
                                }
                            }
                            clicked
                        });

                    // Меню карточки важнее клика: правая кнопка не открывает задачу.
                    if let Some((key, menu)) = card_menu {
                        action = Some(BoardAction::CardMenu { key, action: menu });
                    }

                    if let Some(payload) = dropped {
                        action = Some(BoardAction::Move {
                            key: payload.key.clone(),
                            status_key: status.key.clone(),
                        });
                    } else if let Some(key) = clicked {
                        action = Some(BoardAction::Select(key));
                    }

                    if multiple {
                        ui.add_space(6.0);
                    }
                }
            });
    });

    (action, inner.response.rect.height())
}

/// Свёрнутая колонка: узкая полоса с названием и счётчиком.
///
/// Возвращает `true`, если пользователь попросил развернуть, и высоту полосы.
fn collapsed_column(
    ui: &mut egui::Ui,
    column: &BoardColumn,
    count: usize,
    min_height: f32,
) -> (bool, f32) {
    let height = min_height.max(240.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(COLLAPSED_WIDTH, height), Sense::click());
    // Клик по всей полосе разворачивает: в кнопку 24 пикселя мышью не попасть.
    let hovered = response.hovered();

    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(14), COLUMN());

    // Кнопка «развернуть» — стрелки наружу, как на заголовке колонки.
    let button = Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 18.0),
        Vec2::splat(24.0),
    );
    if hovered {
        painter.rect_filled(button, CornerRadius::same(6), BG());
    }
    paint_icon(
        painter,
        Icon::Expand,
        button,
        if hovered { ACCENT() } else { MUTED() },
    );

    // Счётчик под кнопкой: полоса высотой во всю доску, и низ у неё далеко
    // внизу — там число никто не увидит.
    ui.painter().text(
        egui::pos2(rect.center().x, rect.top() + 44.0),
        Align2::CENTER_CENTER,
        count.to_string(),
        mono(11.0),
        MUTED(),
    );

    // Название — от верха полосы вниз: полоса растёт вместе с самой длинной
    // колонкой, и по центру текст уехал бы за пределы экрана.
    let text_rect = Rect::from_min_max(
        egui::pos2(rect.left(), rect.top() + 58.0),
        egui::pos2(rect.right(), rect.bottom() - 10.0),
    );
    paint_vertical_text(ui, text_rect, &column.name);

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let clicked = response.clicked();
    let _ = response.on_hover_text("Развернуть колонку");

    (clicked, height)
}

/// Название свёрнутой колонки: поворот на 90°, текст читается сверху вниз.
fn paint_vertical_text(ui: &egui::Ui, rect: Rect, text: &str) {
    if text.is_empty() || rect.height() < 24.0 {
        return;
    }

    let font = bold(13.0);
    let available = rect.height() - 4.0;
    let mut galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), TEXT());

    if galley.size().x > available {
        // Длинное название обрезаем по буквам: многоточие лучше обрыва.
        let mut shortened = String::new();
        for character in text.chars() {
            let mut candidate = shortened.clone();
            candidate.push(character);
            candidate.push('…');
            let measured = ui
                .painter()
                .layout_no_wrap(candidate.clone(), font.clone(), TEXT());
            if measured.size().x > available {
                break;
            }
            shortened.push(character);
        }
        shortened.push('…');
        galley = ui.painter().layout_no_wrap(shortened, font, TEXT());
    }

    let size = galley.size();
    // Поворот по часовой: первая буква сверху, текст идёт вниз. Верх текста
    // прижимаем к верху полосы — она высотой во всю доску.
    let angle = std::f32::consts::FRAC_PI_2;
    let position = egui::pos2(rect.center().x + size.y / 2.0, rect.top());
    ui.painter()
        .add(egui::epaint::TextShape::new(position, galley, TEXT()).with_angle(angle));
}

/// Карточка на доске.
///
/// Возвращает задачу, которую открыли кликом (саму карточку или её родителя),
/// и выбранное действие меню, если было правое нажатие.
fn card(
    ui: &mut egui::Ui,
    issue: &Issue,
    cover: Option<&egui::TextureHandle>,
    avatar_texture: Option<&egui::TextureHandle>,
    selected: bool,
    me: Option<&User>,
) -> (Option<IssueKey>, Option<CardMenuAction>) {
    let mut header = Rect::NOTHING;
    let mut full_rect = Rect::NOTHING;
    let mut parent_strip = Rect::NOTHING;

    ui.scope(|ui| {
        // Полоса родителя и карточка — одно целое, без зазора между ними.
        ui.spacing_mut().item_spacing.y = 0.0;

        let parent = parent_caption(issue);
        if let Some(caption) = parent {
            let parent_key = issue
                .parent
                .as_ref()
                .map_or("", |parent| parent.key.as_str());
            let strip = Frame::NONE
                .fill(PARENT())
                .corner_radius(CornerRadius {
                    nw: 10,
                    ne: 10,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(RichText::new(caption).font(regular(11.5)).color(MUTED()))
                            .truncate(),
                    )
                    .on_hover_text(format!("Родительская задача: {parent_key}"));
                });
            parent_strip = strip.response.rect;
            full_rect = strip.response.rect;
        }

        // Верхние углы скруглены только у полосы родителя: карточка под ней
        // выглядит приклеенной к ней.
        let radius = if parent.is_some() {
            CornerRadius {
                nw: 0,
                ne: 0,
                sw: 10,
                se: 10,
            }
        } else {
            CornerRadius::same(10)
        };

        let frame = Frame::NONE
            .fill(if selected { CARD_DRAGGED() } else { CARD() })
            .corner_radius(radius)
            .stroke(Stroke::new(
                if selected { 1.5 } else { 1.0 },
                if selected { ACCENT() } else { BORDER() },
            ))
            .inner_margin(Margin::same(0));

        let inner = frame.show(ui, |ui| {
            // Карточка занимает всю ширину колонки, текст переносится по ней.
            ui.set_width(ui.available_width());

            if let Some(texture) = cover {
                let width = ui.available_width();
                let height = width / COVER_ASPECT;
                let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());

                // Кадр обложки всегда 3:1. Картинка заполняет его целиком:
                // что не совпало по пропорциям, обрезается по центру.
                let uv = cover_uv(texture.resolution_vec2(), COVER_ASPECT);
                egui::Image::new(texture)
                    .uv(uv)
                    .corner_radius(CornerRadius {
                        nw: radius.nw,
                        ne: radius.ne,
                        sw: 0,
                        se: 0,
                    })
                    .paint_at(ui, rect);
            }

            Frame::NONE
                .inner_margin(Margin::same(12))
                .show(ui, |ui| card_body(ui, issue, avatar_texture))
                .inner
        });

        header = inner.inner;
        full_rect = if parent.is_some() {
            full_rect.union(inner.response.rect)
        } else {
            inner.response.rect
        };
    });

    // Вся карточка — клик: курсор-рука, как у ссылки.
    let body = ui.interact(
        full_rect,
        ui.make_persistent_id(("card", issue.key.as_str())),
        Sense::click(),
    );

    // Перетаскивание — только за заголовок: там же значок с полосками.
    let grip = ui.interact(
        header,
        ui.make_persistent_id(("card_head", issue.key.as_str())),
        Sense::click_and_drag(),
    );
    grip.dnd_set_drag_payload(CardDrag {
        key: issue.key.clone(),
    });

    // Полоса родителя тоже ручка перетаскивания: клик открывает родителя,
    // а потянутая карточка едет так же, как за собственный заголовок.
    let parent_handle = issue.parent.as_ref().map(|parent| {
        let response = ui.interact(
            parent_strip,
            ui.make_persistent_id(("card_parent", issue.key.as_str())),
            Sense::click_and_drag(),
        );
        response.dnd_set_drag_payload(CardDrag {
            key: issue.key.clone(),
        });
        let target = response
            .clicked()
            .then(|| IssueKey::parse(parent.key.as_str()).ok())
            .flatten();
        (response, target)
    });
    let parent_open = parent_handle
        .as_ref()
        .and_then(|(_, target)| target.clone());

    // Клик и контекстное меню должны работать по всей карточке, включая
    // верхнюю строку и полосу родителя. Эти участки заняты ручками
    // перетаскивания, поэтому отдельный `body` под ними кликов уже не видит;
    // объединяем ответы, иначе клик по ключу/приоритету и правый клик по
    // заголовку пропадали бы.
    let mut card_response = body.union(grip.clone());
    if let Some((response, _)) = &parent_handle {
        card_response = card_response.union(response.clone());
    }

    if grip.dragged()
        || parent_handle
            .as_ref()
            .is_some_and(|(response, _)| response.dragged())
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if grip.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    } else if parent_handle
        .as_ref()
        .is_some_and(|(response, _)| response.hovered())
        || body.hovered()
    {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    // Правая кнопка открывает меню карточки. Действие возвращаем наверх:
    // окно само решит, что делать с ссылкой или назначением.
    let mut menu = None;
    let _ = egui::Popup::context_menu(&card_response).show(|ui| {
        ui.set_min_width(220.0);

        if ui.button("Открыть").clicked() {
            menu = Some(CardMenuAction::Open);
            ui.close();
        }
        if ui.button("Открыть в браузере").clicked() {
            menu = Some(CardMenuAction::OpenInBrowser);
            ui.close();
        }

        ui.separator();
        if ui.button("Скопировать ссылку").clicked() {
            menu = Some(CardMenuAction::CopyLink);
            ui.close();
        }
        if ui.button("Скопировать ключ").clicked() {
            menu = Some(CardMenuAction::CopyKey);
            ui.close();
        }

        // Назначить себя имеет смысл, только если я известен и ещё не исполнитель.
        let me_login = me.and_then(|user| user.login.as_deref());
        let assigned_to_me = me_login.is_some()
            && issue
                .assignee
                .as_ref()
                .and_then(|user| user.login.as_deref())
                == me_login;
        if me_login.is_some() && !assigned_to_me {
            ui.separator();
            if ui.button("Назначить на меня").clicked() {
                menu = Some(CardMenuAction::AssignToMe);
                ui.close();
            }
        }
    });

    ui.add_space(CARD_GAP);
    let open = parent_open.or_else(|| card_response.clicked().then(|| issue.key.clone()));
    (open, menu)
}

/// Видимая часть картинки в кадре обложки.
///
/// Картинка масштабируется так, чтобы заполнить кадр целиком, а излишек
/// обрезается поровну с обеих сторон. Поэтому обложка не растягивается:
/// у квадратной картинки видна средняя треть по высоте, у слишком широкой —
/// середина по ширине.
fn cover_uv(native: Vec2, frame_aspect: f32) -> Rect {
    let native_aspect = native.x / native.y;
    if !native_aspect.is_finite() || native_aspect <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }

    let (fraction, horizontal) = if native_aspect > frame_aspect {
        // Картинка шире кадра: лишнее по бокам.
        (frame_aspect / native_aspect, true)
    } else {
        // Картинка выше кадра: лишнее сверху и снизу.
        (native_aspect / frame_aspect, false)
    };
    let margin = (1.0 - fraction) / 2.0;
    if horizontal {
        Rect::from_min_max(egui::pos2(margin, 0.0), egui::pos2(1.0 - margin, 1.0))
    } else {
        Rect::from_min_max(egui::pos2(0.0, margin), egui::pos2(1.0, 1.0 - margin))
    }
}

/// Что написать на полосе родителя: его название, иначе ключ.
fn parent_caption(issue: &Issue) -> Option<&str> {
    let parent = issue.parent.as_ref()?;
    let display = parent.display.trim();
    Some(if display.is_empty() {
        parent.key.as_str()
    } else {
        display
    })
}

fn card_body(
    ui: &mut egui::Ui,
    issue: &Issue,
    avatar_texture: Option<&egui::TextureHandle>,
) -> Rect {
    let header = ui
        .horizontal(|ui| {
            ui.label(
                RichText::new(issue.key.as_str())
                    .font(mono(11.0))
                    .color(MUTED()),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                drag_grip(ui);
                // Приоритет не должен липнуть к значку перетаскивания.
                ui.add_space(5.0);
                if let Some(priority) = &issue.priority {
                    ui.label(
                        RichText::new(&priority.display)
                            .font(regular(10.5))
                            .color(priority_color(&priority.key)),
                    );
                }
            });
        })
        .response
        .rect;

    ui.add_space(4.0);
    // Закрытую задачу перечёркиваем: на доске видно, что работа по ней
    // закончена, не читая статус.
    let mut summary = RichText::new(&issue.summary)
        .font(regular(14.0))
        .color(TEXT());
    if issue.is_closed() {
        summary = summary.strikethrough();
    }
    ui.label(summary);
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        // Статус цветом и время в нём — как на карточке веб-клиента.
        let color = status_color(issue.status_category.as_deref());
        let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.5, color);
        ui.add_space(5.0);
        ui.label(
            RichText::new(&issue.status.display)
                .font(regular(10.5))
                .color(color),
        );

        if let Some(start) = issue.status_start {
            let seconds = chrono::Utc::now()
                .signed_duration_since(start)
                .num_seconds();
            ui.add_space(4.0);
            ui.label(
                RichText::new(human_duration(seconds))
                    .font(regular(10.5))
                    .color(MUTED()),
            );
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(assignee) = &issue.assignee {
                avatar(ui, assignee, 22.0, avatar_texture);
            }
            if issue.comments_count > 0 {
                ui.label(
                    RichText::new(format!("{} комм.", issue.comments_count))
                        .font(regular(11.0))
                        .color(MUTED()),
                );
            }
        });
    });

    header
}

/// Значок с полосками: за него карточку удобно тянуть.
fn drag_grip(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
    let color = if response.hovered() { TEXT() } else { MUTED() };

    for index in 0..3 {
        let y = rect.center().y - 3.0 + index as f32 * 3.0;
        ui.painter().line_segment(
            [
                egui::pos2(rect.center().x - 4.0, y),
                egui::pos2(rect.center().x + 4.0, y),
            ],
            Stroke::new(1.4, color),
        );
    }
}

/// Подсказка под курсором: какую задачу тащат.
fn drag_ghost(ui: &egui::Ui) {
    let Some(payload) = egui::DragAndDrop::payload::<CardDrag>(ui.ctx()) else {
        return;
    };
    let Some(position) = ui.ctx().pointer_interact_pos() else {
        return;
    };

    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::unique("drag_ghost"),
    ));
    let rect = Rect::from_min_size(position + Vec2::new(14.0, 10.0), Vec2::new(200.0, 32.0));

    painter.rect_filled(rect, CornerRadius::same(8), CARD());
    painter.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0, ACCENT()),
        egui::StrokeKind::Outside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        payload.key.as_str(),
        mono(12.0),
        TEXT(),
    );
}

#[cfg(test)]
mod tests {
    use ft_core::EntityRef;

    use super::*;

    #[test]
    fn click_over_a_window_does_not_close_the_panel() {
        assert!(deselects_board(true, true), "клик по фону доски закрывает");
        assert!(
            !deselects_board(true, false),
            "клик по диалогу поверх доски не должен закрывать панель"
        );
        assert!(!deselects_board(false, true), "без клика закрывать нечего");
    }

    fn issue_with_parent(parent: Option<EntityRef>) -> Issue {
        Issue {
            key: IssueKey::parse("A-1").unwrap(),
            summary: "Задача".to_owned(),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыт"),
            priority: None,
            issue_type: None,
            queue: None,
            assignee: None,
            parent,
            created_at: None,
            updated_at: None,
            board_ids: Vec::new(),
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            cover: None,
        }
    }

    /// Автопрокрутка идёт только у краёв и быстрее у самого края.
    #[test]
    fn auto_scroll_delta_only_near_edges() {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let dt = 1.0 / 60.0;

        assert_eq!(
            auto_scroll_delta(viewport, Pos2::new(500.0, 300.0), dt),
            Vec2::ZERO,
            "в середине доска стоит"
        );
        assert_eq!(
            auto_scroll_delta(viewport, Pos2::new(500.0, 900.0), dt),
            Vec2::ZERO,
            "карточка вне доски по высоте не прокручивает"
        );

        let left = auto_scroll_delta(viewport, Pos2::new(10.0, 300.0), dt);
        let right = auto_scroll_delta(viewport, Pos2::new(990.0, 300.0), dt);
        assert!(left.x < 0.0, "у левого края содержимое едет влево");
        assert!(right.x > 0.0, "у правого края содержимое едет вправо");
        assert_eq!(left.y, 0.0);
        assert_eq!(right.y, 0.0);

        let at_border = auto_scroll_delta(viewport, Pos2::new(47.0, 300.0), dt);
        let at_edge = auto_scroll_delta(viewport, Pos2::new(0.0, 300.0), dt);
        assert!(
            at_edge.x < at_border.x,
            "чем ближе к краю, тем быстрее прокрутка"
        );
    }

    #[test]
    fn parent_strip_shows_summary() {
        let issue = issue_with_parent(Some(EntityRef::new("10", "A-2", "Генерация озеленения")));
        assert_eq!(parent_caption(&issue), Some("Генерация озеленения"));
    }

    #[test]
    fn parent_strip_falls_back_to_key() {
        let issue = issue_with_parent(Some(EntityRef::new("10", "A-2", "  ")));
        assert_eq!(parent_caption(&issue), Some("A-2"));
    }

    #[test]
    fn card_without_parent_has_no_strip() {
        assert_eq!(parent_caption(&issue_with_parent(None)), None);
    }

    fn card_frame(
        ctx: &egui::Context,
        issue: &Issue,
        events: Vec<egui::Event>,
    ) -> (Option<IssueKey>, Rect) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 500.0))),
            events,
            ..Default::default()
        };
        let mut opened = None;
        let mut header = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(280.0);
            opened = card(ui, issue, None, None, false, None).0;
            header = ui
                .ctx()
                .read_response(ui.make_persistent_id(("card_head", issue.key.as_str())))
                .map_or(Rect::NOTHING, |response| response.rect);
        });
        output.textures_delta.clear();
        (opened, header)
    }

    fn click_card_header(
        ctx: &egui::Context,
        issue: &Issue,
        button: egui::PointerButton,
    ) -> Option<IssueKey> {
        let (_, header) = card_frame(ctx, issue, Vec::new());
        let pos = header.center();
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        card_frame(ctx, issue, vec![egui::Event::PointerMoved(pos)]);
        card_frame(ctx, issue, vec![event(true)]);
        let (opened, _) = card_frame(ctx, issue, vec![event(false)]);
        card_frame(ctx, issue, Vec::new());
        opened
    }

    #[test]
    fn click_on_card_header_opens_the_issue() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let issue = issue_with_parent(None);

        let (_, header) = card_frame(&ctx, &issue, Vec::new());
        assert!(header.is_positive(), "верхняя строка карточки нарисована");
        let opened = click_card_header(&ctx, &issue, egui::PointerButton::Primary);

        assert_eq!(
            opened,
            Some(issue.key.clone()),
            "заголовок — часть карточки, а не только ручка перетаскивания"
        );
    }

    #[test]
    fn context_menu_opens_on_card_header() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let issue = issue_with_parent(None);

        click_card_header(&ctx, &issue, egui::PointerButton::Secondary);
        card_frame(&ctx, &issue, Vec::new());

        assert!(
            egui::Popup::is_any_open(&ctx),
            "правая кнопка по заголовку должна открывать меню карточки"
        );
    }

    #[test]
    fn square_cover_shows_middle_third() {
        let uv = cover_uv(Vec2::new(140.0, 140.0), COVER_ASPECT);

        assert!((uv.width() - 1.0).abs() < 1e-6, "по ширине видно всё");
        assert!(
            (uv.height() - 1.0 / 3.0).abs() < 1e-6,
            "в кадре 3:1 от квадрата видна треть по высоте"
        );
        assert!((uv.center().y - 0.5).abs() < 1e-6, "обрезаем по центру");
    }

    #[test]
    fn wide_cover_is_cropped_at_the_sides() {
        let uv = cover_uv(Vec2::new(400.0, 100.0), COVER_ASPECT);

        assert!((uv.height() - 1.0).abs() < 1e-6, "по высоте видно всё");
        assert!(
            (uv.width() - 3.0 / 4.0).abs() < 1e-6,
            "от картинки 4:1 в кадре 3:1 остаются три четверти ширины"
        );
        assert!((uv.center().x - 0.5).abs() < 1e-6, "обрезаем по центру");
    }

    #[test]
    fn cover_with_native_three_to_one_is_not_cropped() {
        let uv = cover_uv(Vec2::new(600.0, 200.0), COVER_ASPECT);

        assert!((uv.width() - 1.0).abs() < 1e-6);
        assert!((uv.height() - 1.0).abs() < 1e-6);
    }
}
