//! Мелкие переиспользуемые элементы интерфейса.

use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2};

use ft_core::User;

use crate::theme::{
    ACCENT, ACCENT_HOVER, ACCENT_SOFT, BG, BORDER, DANGER, DANGER_BG, GHOST, MUTED, ON_ACCENT,
    PANEL, SUCCESS, TEXT, WARNING,
};

/// Заголовок приложения на экране входа.
pub fn brand(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(10), ACCENT());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            "FT",
            FontId::proportional(15.0),
            ON_ACCENT(),
        );

        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new("FastTracker")
                    .font(egui::FontId::proportional(20.0))
                    .strong()
                    .color(TEXT()),
            );
            ui.label(
                egui::RichText::new("Клиент Яндекс Трекера")
                    .font(egui::FontId::proportional(12.0))
                    .color(MUTED()),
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
    // ComboBox строит id кнопки из IdSalt и scope_id. Держим поиск при той
    // же кнопке, чтобы у каждого списка исполнителей было своё состояние.
    let button_id = ui.make_persistent_id(egui::IdSalt::new(id));
    let search_id = button_id.with("assignee_query");
    // Каждое открытие начинается с полного списка: иначе после выбора
    // сотрудника в другой задаче оставался бы прошлый запрос.
    if !egui::ComboBox::is_open(ui.ctx(), button_id) {
        ui.data_mut(|data| data.remove::<String>(search_id));
    }

    egui::ComboBox::from_id_salt(id)
        .selected_text(egui::RichText::new(current).font(crate::theme::regular(12.5)))
        .width(240.0)
        // Обычный ComboBox закрывается от клика в любом месте, в том числе
        // внутри своего списка. Поле поиска тогда не получает фокус, и
        // набрать запрос нельзя. Закрываем список только по клику снаружи
        // или после выбора строки.
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let mut query = ui
                .data(|data| data.get_temp::<String>(search_id))
                .unwrap_or_default();

            ui.add(
                egui::TextEdit::singleline(&mut query)
                    .id(search_id)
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
                            .color(crate::theme::MUTED()),
                    );
                }
                if !here && !shown_others {
                    shown_others = true;
                    ui.label(
                        egui::RichText::new("Остальные сотрудники")
                            .font(crate::theme::regular(10.5))
                            .color(crate::theme::MUTED()),
                    );
                }

                let picked = selected_login == login;
                if ui.selectable_label(picked, &user.display).clicked() {
                    choice = Some(Some(login));
                }
            }

            if shown_active || shown_others {
                if choice.is_some() {
                    ui.close();
                }
                return;
            }

            ui.label(
                egui::RichText::new("Никого не нашли")
                    .font(crate::theme::regular(11.5))
                    .color(crate::theme::MUTED()),
            );
            if choice.is_some() {
                ui.close();
            }
        });

    choice
}

/// Значок вложения: плитка с картинкой или файлом, имя — в подсказке.
///
/// Вложения показываются строкой мелких плиток: столбец с именами занимал
/// пол-экрана и сдвигал комментарии вниз.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> bool {
    let width = ui.available_width();
    let enabled = ui.is_enabled();
    let (fill, hover, color) = if enabled {
        (ACCENT(), ACCENT_HOVER(), ON_ACCENT())
    } else {
        // egui гасит недоступные виджеты наполовину: сероватая подпись на
        // светлой подложке пропадала бы совсем, поэтому берём цвет текста.
        (GHOST(), GHOST(), TEXT())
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
            .color(TEXT()),
    )
    .fill(GHOST())
    .stroke(egui::Stroke::new(1.0, BORDER()))
    .corner_radius(egui::CornerRadius::same(8))
    .min_size(Vec2::new(width, 34.0));

    ui.add(button).clicked()
}

/// Кнопка вкладки: выбранная залита акцентом, остальные — светлые.
///
/// Фон рисуем сами: у кнопки egui он берётся из состояния виджета, и
/// выбранная вкладка теряла бы цвет при наведении.
pub fn tab_button(ui: &mut egui::Ui, selected: bool, text: &str, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let hovered = response.hovered();

    let (fill, color, stroke) = match (selected, hovered) {
        (true, true) => (ACCENT_HOVER(), ON_ACCENT(), egui::Stroke::NONE),
        (true, false) => (ACCENT(), ON_ACCENT(), egui::Stroke::NONE),
        (false, true) => (ACCENT_SOFT(), ACCENT(), egui::Stroke::new(1.0, ACCENT())),
        (false, false) => (GHOST(), MUTED(), egui::Stroke::new(1.0, BORDER())),
    };

    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    ui.painter().rect(
        rect,
        egui::CornerRadius::same(8),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        crate::theme::regular(13.0),
        color,
    );

    response.clicked()
}

/// Подпись над полем ввода.
pub fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(egui::FontId::proportional(12.0))
            .color(MUTED()),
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

/// Плашка с сообщением: ошибка или пояснение.
pub fn notice(ui: &mut egui::Ui, text: &str, danger: bool) {
    let (fill, color) = if danger {
        (DANGER_BG(), DANGER())
    } else {
        (GHOST(), MUTED())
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
            .color(MUTED()),
    );
}

/// Устойчивый цвет по имени: один и тот же человек всегда одного цвета.
fn color_for(name: &str) -> Color32 {
    // Цвета подобраны так, чтобы инициалы читались: на светлой теме они
    // белые, на тёмной — тёмные, а в контрастной схеме берётся акцент.
    const LIGHT: [Color32; 6] = [
        Color32::from_rgb(0x2F, 0x6F, 0xED),
        Color32::from_rgb(0x18, 0x7A, 0x50),
        Color32::from_rgb(0x9A, 0x5A, 0x00),
        Color32::from_rgb(0x6D, 0x46, 0xD9),
        Color32::from_rgb(0xC0, 0x39, 0x39),
        Color32::from_rgb(0x0B, 0x7A, 0x86),
    ];
    const DARK: [Color32; 6] = [
        Color32::from_rgb(0x79, 0xA6, 0xFF),
        Color32::from_rgb(0x4C, 0xC3, 0x8A),
        Color32::from_rgb(0xE0, 0xA3, 0x3A),
        Color32::from_rgb(0xB7, 0x9C, 0xFF),
        Color32::from_rgb(0xF0, 0x71, 0x71),
        Color32::from_rgb(0x4C, 0xC9, 0xD4),
    ];
    if crate::theme::is_high_contrast() {
        return ACCENT();
    }
    let palette = if crate::theme::is_dark() {
        &DARK
    } else {
        &LIGHT
    };
    let sum: u32 = name.bytes().map(u32::from).sum();
    palette[(sum as usize) % palette.len()]
}

/// Кружок с аватаркой, а без неё — с инициалами.
///
/// `texture` приходит из кеша картинок; пока её нет, показываем инициалы,
/// чтобы карточка не ждала загрузку.
pub fn avatar(ui: &mut egui::Ui, user: &User, size: f32, texture: Option<&egui::TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_avatar(ui, rect, user, texture);
}

/// Рисует аватар в заданном прямоугольнике.
///
/// Отдельно от [`avatar`], чтобы кнопка аккаунта сама распоряжалась
/// раскладкой и могла поставить круг в нужное место кнопки.
pub fn paint_avatar(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    user: &User,
    texture: Option<&egui::TextureHandle>,
) {
    let size = rect.width().min(rect.height());

    if let Some(texture) = texture {
        let image =
            egui::Image::from_texture(egui::load::SizedTexture::new(texture.id(), rect.size()))
                .corner_radius(egui::CornerRadius::same((size / 2.0).round() as u8))
                .fit_to_exact_size(rect.size());
        image.paint_at(ui, rect);
        return;
    }

    ui.painter()
        .circle_filled(rect.center(), size / 2.0, color_for(&user.display));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        user.initials(),
        FontId::proportional(size * 0.42),
        ON_ACCENT(),
    );
}

/// Заглушка аватарки, пока `myself` не загружен: силуэт человека.
fn paint_account_placeholder(painter: &egui::Painter, rect: egui::Rect) {
    let color = MUTED();
    let center = rect.center();
    painter.circle_filled(
        egui::pos2(center.x, center.y - rect.height() * 0.12),
        rect.width() * 0.15,
        color,
    );
    let shoulders = egui::Rect::from_center_size(
        egui::pos2(center.x, center.y + rect.height() * 0.17),
        Vec2::new(rect.width() * 0.5, rect.height() * 0.22),
    );
    painter.rect_filled(shoulders, egui::CornerRadius::same(4), color);
}

/// Кнопка аккаунта в шапке: аватар, имя и шеврон.
///
/// Ответ нужен, чтобы привязать кнопке всплывающее меню (см. [`account_menu`]).
/// Имя обрезается по ширине: длинная подпись не должна растягивать шапку.
pub fn account_button(
    ui: &mut egui::Ui,
    user: Option<&User>,
    texture: Option<&egui::TextureHandle>,
) -> egui::Response {
    const AVATAR: f32 = 24.0;
    const MAX_NAME: f32 = 150.0;

    let name = user.map_or("Аккаунт", |user| user.display.as_str());
    let font = crate::theme::regular(12.5);
    let mut galley = ui
        .painter()
        .layout_no_wrap(name.to_owned(), font.clone(), TEXT());
    if galley.size().x > MAX_NAME {
        // Длинное имя обрезаем по буквам: многоточие лучше обрыва.
        let mut shortened = String::new();
        for character in name.chars() {
            let mut candidate = shortened.clone();
            candidate.push(character);
            candidate.push('…');
            let measured = ui.painter().layout_no_wrap(candidate, font.clone(), TEXT());
            if measured.size().x > MAX_NAME {
                break;
            }
            shortened.push(character);
        }
        shortened.push('…');
        galley = ui.painter().layout_no_wrap(shortened, font, TEXT());
    }

    let padding = 6.0;
    let gap = 6.0;
    let chevron = 8.0;
    let width = padding + AVATAR + gap + galley.size().x + 6.0 + chevron + padding;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 30.0), Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(8), BG());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let avatar_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + padding, rect.center().y - AVATAR / 2.0),
        Vec2::splat(AVATAR),
    );
    match user {
        Some(user) => paint_avatar(ui, avatar_rect, user, texture),
        None => paint_account_placeholder(ui.painter(), avatar_rect),
    }

    ui.painter().galley(
        egui::pos2(
            avatar_rect.right() + gap,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        TEXT(),
    );

    // Шеврон рисуем линиями: символа стрелки может не быть в шрифте.
    let chevron_center = egui::pos2(rect.right() - padding - chevron / 2.0, rect.center().y);
    let stroke = egui::Stroke::new(1.2, MUTED());
    ui.painter().line_segment(
        [
            egui::pos2(chevron_center.x - 3.0, chevron_center.y - 1.5),
            egui::pos2(chevron_center.x, chevron_center.y + 1.5),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(chevron_center.x, chevron_center.y + 1.5),
            egui::pos2(chevron_center.x + 3.0, chevron_center.y - 1.5),
        ],
        stroke,
    );

    response
}

/// Кнопка аккаунта с всплывающим меню.
pub fn account_menu(
    ui: &mut egui::Ui,
    user: Option<&User>,
    texture: Option<&egui::TextureHandle>,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let response = account_button(ui, user, texture).on_hover_text("Меню аккаунта");
    let _ = egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(230.0);
        add_contents(ui);
    });
}

/// Цвет приоритета по ключу Трекера.
///
/// Ключи задаёт сам Трекер: blocker, critical, important, normal, minor,
/// minimal, trivial.
pub fn priority_color(key: &str) -> Color32 {
    match key {
        "blocker" | "critical" => DANGER(),
        "important" => WARNING(),
        "normal" => ACCENT(),
        _ => MUTED(),
    }
}

/// Значок на кнопке. Рисуем сами: подходящих символов в шрифтах может не быть.
#[derive(Clone, Copy, Debug)]
pub enum Icon {
    /// Открыть в браузере: квадрат со стрелкой наружу.
    ExternalLink,
    /// Скопировать: два наложенных прямоугольника.
    Copy,
    /// Перечитать данные: круговая стрелка.
    Reload,
    /// Меню приложения: три горизонтальные полосы.
    Menu,
    /// Уведомления: колокольчик.
    Bell,
    /// Меню строки: три точки.
    Dots,
    /// Свернуть колонку: две стрелки внутрь.
    Collapse,
    /// Развернуть колонку: две стрелки наружу.
    Expand,
}

/// Кнопка-значок размером со строку текста.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tooltip: &str) -> bool {
    icon_response(ui, icon).on_hover_text(tooltip).clicked()
}

/// Надпись на бейдже уведомлений: больше 99 показываем «99+», чтобы бейдж
/// не растягивался.
fn unread_badge(unread: usize) -> String {
    if unread > 99 {
        "99+".to_owned()
    } else {
        unread.to_string()
    }
}

/// Кнопка уведомлений: колокольчик со счётчиком непрочитанных.
///
/// Счётчик — акцентный бейдж в правом верхнем углу; при нуле его нет.
pub fn bell_button(ui: &mut egui::Ui, unread: usize, tooltip: &str) -> bool {
    let response = icon_response(ui, Icon::Bell);
    if unread > 0 {
        let galley = ui.painter().layout_no_wrap(
            unread_badge(unread),
            FontId::proportional(9.5),
            ON_ACCENT(),
        );
        let size = egui::vec2((galley.size().x + 6.0).max(14.0), 14.0);
        let center = egui::pos2(response.rect.right() - 5.0, response.rect.top() + 5.0);
        let badge = egui::Rect::from_center_size(center, size);
        ui.painter()
            .rect_filled(badge, egui::CornerRadius::same(7), ACCENT());
        ui.painter()
            .galley(badge.center() - galley.size() / 2.0, galley, ON_ACCENT());
    }
    response.on_hover_text(tooltip).clicked()
}

/// Кнопка с меню: значок рисуем сами, меню — стандартное всплывающее.
///
/// `Ui::menu_button` принимает только текст, а символа `⋯` может не быть в
/// шрифтах: он и показывался квадратиком.
pub fn menu_button(ui: &mut egui::Ui, tooltip: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    menu_with_icon(ui, Icon::Menu, tooltip, 260.0, add_contents);
}

/// Меню строки связи: та же всплывающая панель, но с тремя точками.
pub fn dots_menu_button(
    ui: &mut egui::Ui,
    tooltip: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    menu_with_icon(ui, Icon::Dots, tooltip, 200.0, add_contents);
}

fn menu_with_icon(
    ui: &mut egui::Ui,
    icon: Icon,
    tooltip: &str,
    min_width: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let response = icon_response(ui, icon).on_hover_text(tooltip);

    let _ = egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(min_width);
        add_contents(ui);
    });
}

/// Значок GitHub: в шрифтах такого символа нет, поэтому картинка встроена.
///
/// Путь взят из simple-icons (CC0) и растрирован в `assets/github.png`:
/// белый силуэт с прозрачным котом, цвет задаёт тонирование.
const GITHUB_MARK: &[u8] = include_bytes!("../assets/github.png");

/// Текстура значка GitHub: создаётся один раз на контекст.
fn github_texture(ctx: &egui::Context) -> egui::TextureHandle {
    let id = egui::Id::unique("github-mark");
    if let Some(texture) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(id)) {
        return texture;
    }

    let image = ft_images::decode_bytes(GITHUB_MARK).expect("значок GitHub встроен в сборку");
    let texture = ctx.load_texture(
        "github-mark",
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba,
        ),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));

    texture
}

/// Кнопка со значком GitHub: картинка тонируется цветом текста.
pub fn github_button(ui: &mut egui::Ui, label: &str) -> bool {
    let texture = github_texture(ui.ctx());
    let image = egui::Image::new(egui::load::SizedTexture::new(
        texture.id(),
        Vec2::splat(18.0),
    ))
    .tint(TEXT());

    ui.add(egui::Button::image_and_text(
        image,
        egui::RichText::new(label).font(crate::theme::regular(11.5)),
    ))
    .clicked()
}

/// Значок с наведением: общая часть для кнопок-значков и меню.
fn icon_response(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let hovered = response.hovered();

    if hovered {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), BG());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let color = if hovered { ACCENT() } else { MUTED() };
    paint_icon(ui.painter(), icon, rect, color);

    response
}

/// Рисует значок в прямоугольнике кнопки.
///
/// Отдельно от кнопки: свёрнутая колонка рисует стрелки «развернуть» на своём
/// прямоугольнике, а не выделяет целый виджет.
pub fn paint_icon(painter: &egui::Painter, icon: Icon, rect: egui::Rect, color: Color32) {
    let stroke = egui::Stroke::new(1.2, color);
    let inner = rect.shrink(5.0);

    match icon {
        Icon::Menu => {
            // Три полосы: нажатие открывает меню приложения.
            for step in 0..3 {
                let y = inner.top() + 2.0 + step as f32 * 4.0;
                painter.line_segment(
                    [egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)],
                    egui::Stroke::new(1.6, color),
                );
            }
        }
        Icon::Bell => {
            // Купол — верхняя половина окружности, бока опущены к основанию,
            // снизу язычок. Совсем без заливки: на 12 пикселях контур читается
            // лучше силуэта.
            let center = inner.center();
            let radius = inner.width() * 0.28;
            let dome = egui::pos2(center.x, inner.top() + 1.5 + radius);
            let base = inner.bottom() - 1.5;

            let steps = 16;
            let mut points: Vec<egui::Pos2> = (0..=steps)
                .map(|step| {
                    let angle =
                        std::f32::consts::PI + std::f32::consts::PI * step as f32 / steps as f32;
                    dome + egui::vec2(angle.cos() * radius, angle.sin() * radius)
                })
                .collect();
            points.push(egui::pos2(dome.x + radius, base));
            points.push(egui::pos2(dome.x - radius, base));
            painter.add(egui::Shape::closed_line(points, stroke));

            // Основание с небольшим выступом и язычок снизу.
            let lip = egui::Rect::from_min_max(
                egui::pos2(center.x - radius - 1.5, base - 1.0),
                egui::pos2(center.x + radius + 1.5, base + 0.6),
            );
            painter.rect_filled(lip, egui::CornerRadius::same(1), color);
            painter.circle_filled(egui::pos2(center.x, base + 2.6), 1.4, color);
        }
        Icon::Dots => {
            for step in -1..=1 {
                painter.circle_filled(
                    egui::pos2(inner.center().x + step as f32 * 4.5, inner.center().y),
                    1.6,
                    color,
                );
            }
        }
        Icon::Collapse => paint_chevrons(painter, inner, color, true),
        Icon::Expand => paint_chevrons(painter, inner, color, false),
        Icon::ExternalLink => {
            // Рамка «окна» с вырезанным верхним правым углом и стрелка наружу.
            let window =
                egui::Rect::from_min_max(inner.min, egui::pos2(inner.max.x - 5.0, inner.max.y));
            painter.rect_stroke(
                window,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );

            let tail = egui::pos2(inner.max.x, inner.min.y);
            let head = egui::pos2(inner.min.x + 3.0, inner.max.y - 3.0);
            painter.line_segment([head, tail], stroke);
            painter.line_segment([tail, egui::pos2(tail.x - 4.0, tail.y)], stroke);
            painter.line_segment([tail, egui::pos2(tail.x, tail.y + 4.0)], stroke);
        }
        Icon::Copy => {
            let back = egui::Rect::from_min_size(
                egui::pos2(inner.min.x + 3.5, inner.min.y),
                inner.size() - Vec2::splat(3.5),
            );
            painter.rect_stroke(
                back,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );

            let front = egui::Rect::from_min_size(inner.min, inner.size() - Vec2::splat(3.5));
            painter.rect_filled(front, egui::CornerRadius::same(2), PANEL());
            painter.rect_stroke(
                front,
                egui::CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Reload => {
            // Круг с разрывом сверху и треугольным наконечником: символ
            // стрелки есть не в любом шрифте, а рисование одинаково везде.
            let center = inner.center();
            let radius = inner.width().min(inner.height()) * 0.46;
            let start = -0.55_f32;
            let sweep = 5.1_f32;
            let steps = 24;

            let points: Vec<egui::Pos2> = (0..=steps)
                .map(|step| {
                    let angle = start + sweep * step as f32 / steps as f32;
                    center + Vec2::new(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));

            // Наконечник в начале дуги: направление движения по часовой.
            // Заливка читается лучше двух штрихов на плитке 22 пикселя.
            let tip = center + Vec2::new(start.cos(), start.sin()) * (radius + 0.8);
            let direction = Vec2::new(-start.sin(), start.cos());
            let back = tip - direction * 4.4;
            let side = Vec2::new(-direction.y, direction.x) * 2.2;
            painter.add(egui::Shape::convex_polygon(
                vec![tip, back + side, back - side],
                color,
                egui::Stroke::NONE,
            ));
        }
    }
}

/// Две стрелки «свернуть» (навстречу) или «развернуть» (врозь).
///
/// Между остриями оставляем зазор: без него две стрелки на 12 пикселях
/// сливаются в крестик.
fn paint_chevrons(painter: &egui::Painter, inner: egui::Rect, color: Color32, inward: bool) {
    let stroke = egui::Stroke::new(1.5, color);
    let center = inner.center();
    let arm = 3.5;
    // Острия не доходят до центра на два пикселя — получается «> <».
    let near = 2.0;
    let far = 5.0;

    let (left_from, left_to) = if inward {
        (center.x - far, center.x - near)
    } else {
        (center.x - near, center.x - far)
    };
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(left_from, center.y - arm),
            egui::pos2(left_to, center.y),
            egui::pos2(left_from, center.y + arm),
        ],
        stroke,
    ));

    let (right_from, right_to) = if inward {
        (center.x + far, center.x + near)
    } else {
        (center.x + near, center.x + far)
    };
    painter.add(egui::Shape::line(
        vec![
            egui::pos2(right_from, center.y - arm),
            egui::pos2(right_to, center.y),
            egui::pos2(right_from, center.y + arm),
        ],
        stroke,
    ));
}

/// Размер файла по-человечески: «509 КБ», «2,2 МБ».
/// Цвет статуса по его категории.
///
/// Категории задаёт Трекер: `new`, `paused`, `inProgress`, `done`, `cancelled`.
/// `paused` — это ожидание («требуется информация», «ожидает деплоя»),
/// в веб-клиенте такие статусы жёлтые.
/// Значок MCP в строке состояния: разъём с точкой состояния.
///
/// Точка зелёная, когда сервер слушает, красная — когда выключен, жёлтая —
/// когда включён, но не поднялся. Цвет важнее формы: состояние видно боковым
/// зрением, как значок в IDE.
pub fn mcp_button(ui: &mut egui::Ui, status: crate::mcp::McpStatus) -> egui::Response {
    use crate::mcp::McpStatus;

    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let hovered = response.hovered();
    let painter = ui.painter();

    if hovered {
        painter.rect_filled(rect, egui::CornerRadius::same(6), BG());
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    let color = if hovered { ACCENT() } else { MUTED() };
    let stroke = egui::Stroke::new(1.2, color);

    // Корпус разъёма и два контакта сверху.
    let body =
        egui::Rect::from_center_size(rect.center() + egui::vec2(0.0, -1.5), egui::vec2(11.0, 8.0));
    painter.rect_stroke(
        body,
        egui::CornerRadius::same(3),
        stroke,
        egui::StrokeKind::Inside,
    );
    for offset in [-3.0, 3.0] {
        painter.line_segment(
            [
                egui::pos2(body.center().x + offset, body.min.y - 3.0),
                egui::pos2(body.center().x + offset, body.min.y),
            ],
            stroke,
        );
    }

    let dot_color = match status {
        McpStatus::Off => DANGER(),
        McpStatus::Running => SUCCESS(),
        McpStatus::Failed => WARNING(),
    };
    let dot = egui::pos2(rect.max.x - 4.0, rect.max.y - 4.0);
    painter.circle_filled(dot, 3.6, BG());
    painter.circle_filled(dot, 2.8, dot_color);

    response
}

pub fn status_color(category: Option<&str>) -> Color32 {
    match category {
        Some("inProgress") => ACCENT(),
        Some("paused") => WARNING(),
        Some("done") => SUCCESS(),
        Some("cancelled") => DANGER(),
        Some("new") | None => MUTED(),
        Some(_) => MUTED(),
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
    use std::collections::HashSet;

    fn assignee_users() -> Vec<User> {
        vec![
            User {
                login: Some("ivan.petrov".to_owned()),
                ..User::new("1", "Иван Петров")
            },
            User {
                login: Some("petr.sidorov".to_owned()),
                ..User::new("2", "Пётр Сидоров")
            },
        ]
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// Кадр выбора исполнителя: выбор, кнопка раскрытия списка и rect
    /// строки поиска, если список сейчас раскрыт.
    fn assignee_frame(
        ctx: &egui::Context,
        users: &[User],
        active: &HashSet<String>,
        events: Vec<egui::Event>,
    ) -> (
        Option<Option<String>>,
        egui::Id,
        egui::Rect,
        Option<egui::Rect>,
    ) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(900.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let mut choice = None;
        let mut button_id = None;
        let mut combo_rect = egui::Rect::NOTHING;
        let mut search_rect = None;
        let mut output = ctx.run_ui(input, |ui| {
            choice = assignee_combo(ui, "assignee_combo", "не назначен", "", users, active);
            let id = ui.make_persistent_id(egui::IdSalt::new("assignee_combo"));
            button_id = Some(id);
            combo_rect = ui
                .ctx()
                .read_response(id)
                .expect("кнопка выбора исполнителя")
                .rect;
            search_rect = ui
                .ctx()
                .read_response(id.with("assignee_query"))
                .map(|response| response.rect);
        });
        // Текстуры — забота настоящего окна: в тесте их некому применить.
        output.textures_delta.clear();
        (
            choice,
            button_id.expect("поле нарисовано"),
            combo_rect,
            search_rect,
        )
    }

    fn click_assignee(
        ctx: &egui::Context,
        users: &[User],
        active: &HashSet<String>,
        pos: egui::Pos2,
    ) -> Option<Option<String>> {
        let frames = [
            vec![egui::Event::PointerMoved(pos)],
            vec![pointer_button(pos, true)],
            vec![pointer_button(pos, false)],
            Vec::new(),
        ];
        let mut picked = None;
        for events in frames {
            let (choice, ..) = assignee_frame(ctx, users, active, events);
            if choice.is_some() {
                picked = choice;
            }
        }
        picked
    }

    /// Клик по строке поиска не закрывает список, а набранный запрос
    /// остаётся в поле и фильтрует сотрудников.
    #[test]
    fn assignee_search_field_keeps_the_list_open_and_takes_text() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let users = assignee_users();
        let active = HashSet::new();

        let (_, button_id, combo_rect, search_rect) =
            assignee_frame(&ctx, &users, &active, Vec::new());
        assert!(search_rect.is_none(), "пока список закрыт, поиска нет");
        assert!(!egui::ComboBox::is_open(&ctx, button_id));

        assert_eq!(
            click_assignee(&ctx, &users, &active, combo_rect.center()),
            None,
            "раскрытие списка ещё ничего не назначает"
        );
        assert!(
            egui::ComboBox::is_open(&ctx, button_id),
            "клик по кнопке раскрывает список исполнителей"
        );

        let search_id = button_id.with("assignee_query");
        let (_, _, _, search_rect) = assignee_frame(&ctx, &users, &active, Vec::new());
        let search_rect = search_rect.expect("строка поиска в раскрытом списке");
        assert_eq!(
            click_assignee(&ctx, &users, &active, search_rect.center()),
            None
        );
        assert!(
            egui::ComboBox::is_open(&ctx, button_id),
            "клик по строке поиска не должен закрывать список"
        );

        assignee_frame(
            &ctx,
            &users,
            &active,
            vec![egui::Event::Text("ivan".to_owned())],
        );
        let query = ctx
            .data(|data| data.get_temp::<String>(search_id))
            .unwrap_or_default();
        assert_eq!(query, "ivan", "строка поиска должна принимать ввод");
        assert!(
            egui::ComboBox::is_open(&ctx, button_id),
            "ввод запроса не должен закрывать список"
        );

        let rows: Vec<egui::Rect> = ctx
            .interactive_rects_last_pass()
            .into_iter()
            .filter(|rect| {
                rect.center().y > search_rect.bottom() && (20.0..40.0).contains(&rect.height())
            })
            .collect();
        assert_eq!(
            rows.len(),
            2,
            "после запроса остаются «не назначен» и один подходящий сотрудник"
        );
        let picked = click_assignee(&ctx, &users, &active, rows[1].center());
        assert_eq!(picked, Some(Some("ivan.petrov".to_owned())));
        assert!(
            !egui::ComboBox::is_open(&ctx, button_id),
            "после выбора сотрудника список закрывается"
        );

        assert_eq!(
            click_assignee(&ctx, &users, &active, combo_rect.center()),
            None
        );
        assert!(egui::ComboBox::is_open(&ctx, button_id));
        let query = ctx
            .data(|data| data.get_temp::<String>(search_id))
            .unwrap_or_default();
        assert!(
            query.is_empty(),
            "новое открытие списка начинается с пустого поиска"
        );
    }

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
        assert_eq!(status_color(Some("странное")), MUTED());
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
    fn priority_colors_differ() {
        assert_ne!(priority_color("critical"), priority_color("normal"));
    }

    #[test]
    fn unread_badge_caps_at_99() {
        assert_eq!(unread_badge(1), "1");
        assert_eq!(unread_badge(99), "99");
        assert_eq!(unread_badge(100), "99+");
    }
}
