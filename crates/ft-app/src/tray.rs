//! Значок в области уведомлений (трее).
//!
//! Закрытие окна сворачивает приложение сюда, а не завершает работу: клиент
//! держит доску свежей и открывается мгновенно. Левый клик по значку
//! показывает окно, правый открывает меню с пунктами «Открыть FastTracker»
//! и «Выход». Полностью приложение закрывает только «Выход».

use std::sync::Mutex;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const OPEN_MENU_ID: &str = "open";
const JOURNAL_MENU_ID: &str = "journal";
const ABOUT_MENU_ID: &str = "about";
const SETTINGS_MENU_ID: &str = "settings";
const SETTINGS_FOLDER_MENU_ID: &str = "settings_folder";
const QUIT_MENU_ID: &str = "quit";
const TOOLTIP: &str = "FastTracker";

/// Постоянный идентификатор значка.
///
/// С ним Windows помнит место значка и не плодит дубликаты после перезапуска,
/// а системный API может найти значок на панели (`Shell_NotifyIconGetRect`).
const TRAY_GUID: u128 = 0xd4f5_c1a2_3b4c_4d5e_8f90_a1b2_c3d4_e5f6;
const TRAY_ICON: &[u8] = include_bytes!("../assets/tray.png");
const TRAY_ALERT_ICON: &[u8] = include_bytes!("../assets/tray_alert.png");
const APP_ICON: &[u8] = include_bytes!("../assets/icon.png");

/// Что пользователь просит через трей.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    /// Показать окно.
    Open,
    /// Открыть журнал: ошибки и сообщения.
    Journal,
    /// Открыть окно «О программе».
    About,
    /// Открыть окно настроек.
    Settings,
    /// Открыть каталог настроек в проводнике.
    SettingsFolder,
    /// Закрыть приложение полностью.
    Quit,
}

/// Накопленные просьбы.
///
/// Обработчики трея вызываются на его собственном потоке, поэтому事件
/// складываются в очередь, а разбирает их интерфейс на следующем кадре.
static REQUESTS: Mutex<Vec<TrayAction>> = Mutex::new(Vec::new());

/// Значок трея вместе с меню.
///
/// Пока структура жива, значок существует: удаляется вместе с ней.
pub struct Tray {
    icon: TrayIcon,
    /// Показан ли значок с точкой: переставляем только при изменении.
    alert: bool,
}

impl std::fmt::Debug for Tray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tray").finish_non_exhaustive()
    }
}

impl Tray {
    /// Ставит значок в трей. `None` — система не дала его поставить; тогда
    /// приложение работает как обычное окно.
    pub fn new(ctx: &egui::Context) -> Option<Self> {
        match Self::build(ctx) {
            Ok(tray) => Some(tray),
            Err(error) => {
                ft_log::warn("tray", format!("трей недоступен: {error}"));
                None
            }
        }
    }

    fn build(ctx: &egui::Context) -> Result<Self, String> {
        let menu = Menu::new();
        // Порядок как в привычных трей-меню: главное действие, затем
        // разделитель, настройки и только в конце выход.
        let open = MenuItem::with_id(OPEN_MENU_ID, "Открыть FastTracker", true, None);
        let first_separator = PredefinedMenuItem::separator();
        let journal = MenuItem::with_id(JOURNAL_MENU_ID, "Журнал", true, None);
        let about = MenuItem::with_id(ABOUT_MENU_ID, "О программе", true, None);
        let settings = MenuItem::with_id(SETTINGS_MENU_ID, "Настройки", true, None);
        let settings_folder = MenuItem::with_id(
            SETTINGS_FOLDER_MENU_ID,
            "Открыть папку настроек",
            true,
            None,
        );
        let second_separator = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id(QUIT_MENU_ID, "Выход", true, None);
        menu.append_items(&[
            &open,
            &first_separator,
            &journal,
            &about,
            &settings,
            &settings_folder,
            &second_separator,
            &quit,
        ])
        .map_err(|error| error.to_string())?;

        let icon = TrayIconBuilder::new()
            .with_guid(TRAY_GUID)
            .with_tooltip(TOOLTIP)
            .with_icon(icon_from_png(TRAY_ICON)?)
            .with_menu(Box::new(menu))
            // Левый клик открывает окно, меню — только по правому.
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .build()
            .map_err(|error| error.to_string())?;

        let click_context = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let Some(action) = action_for_event(&event) {
                remember(action);
                click_context.request_repaint();
            }
        }));

        let menu_context = ctx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
            if let Some(action) = action_for_menu(&event.id) {
                remember(action);
                menu_context.request_repaint();
            }
        })));

        // Меню переезжает в значок: он же отвечает за его показ.
        let _ = (
            open,
            first_separator,
            journal,
            about,
            settings,
            settings_folder,
            second_separator,
            quit,
        );

        Ok(Self { icon, alert: false })
    }

    /// Показывает непрочитанные уведомления: значок с точкой и счётчик
    /// в подсказке. Меняем только при изменении, чтобы не дёргать систему.
    pub fn show_unread(&mut self, unread: usize) {
        let alert = unread > 0;
        if alert != self.alert {
            self.alert = alert;
            let bytes = if alert { TRAY_ALERT_ICON } else { TRAY_ICON };
            if let Ok(icon) = icon_from_png(bytes) {
                let _ = self.icon.set_icon(Some(icon));
            }
        }

        let tooltip = if unread == 0 {
            TOOLTIP.to_owned()
        } else {
            format!("{TOOLTIP} · новых: {unread}")
        };
        let _ = self.icon.set_tooltip(Some(tooltip));
    }

    /// Забирает накопленные просьбы.
    #[must_use]
    pub fn poll() -> Vec<TrayAction> {
        let mut pending = REQUESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *pending)
    }
}

/// Значок окна: тот же, что в трее, но крупнее.
pub fn window_icon() -> Option<egui::IconData> {
    let image = ft_images::decode_bytes(APP_ICON).ok()?;
    Some(egui::IconData {
        rgba: image.rgba,
        width: image.width,
        height: image.height,
    })
}

fn icon_from_png(bytes: &[u8]) -> Result<Icon, String> {
    let image = ft_images::decode_bytes(bytes).map_err(|error| error.to_string())?;
    Icon::from_rgba(image.rgba, image.width, image.height).map_err(|error| error.to_string())
}

/// Какому действию соответствует событие значка.
///
/// Открываем по отпусканию левой кнопки: иначе окно показывалось бы ещё и на
/// нажатии, до того как система решит, что это простой клик.
fn action_for_event(event: &TrayIconEvent) -> Option<TrayAction> {
    match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => Some(TrayAction::Open),
        // Двойной клик тоже открывает окно: привычка из других приложений.
        TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => Some(TrayAction::Open),
        _ => None,
    }
}
/// Какому действию соответствует пункт меню.
fn action_for_menu(id: &MenuId) -> Option<TrayAction> {
    match id.0.as_str() {
        OPEN_MENU_ID => Some(TrayAction::Open),
        JOURNAL_MENU_ID => Some(TrayAction::Journal),
        ABOUT_MENU_ID => Some(TrayAction::About),
        SETTINGS_MENU_ID => Some(TrayAction::Settings),
        SETTINGS_FOLDER_MENU_ID => Some(TrayAction::SettingsFolder),
        QUIT_MENU_ID => Some(TrayAction::Quit),
        _ => None,
    }
}

fn remember(action: TrayAction) {
    let mut pending = REQUESTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    pending.push(action);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tray_icon::TrayIconId;

    #[test]
    fn menu_items_map_to_actions() {
        assert_eq!(
            action_for_menu(&MenuId(OPEN_MENU_ID.to_owned())),
            Some(TrayAction::Open)
        );
        assert_eq!(
            action_for_menu(&MenuId(JOURNAL_MENU_ID.to_owned())),
            Some(TrayAction::Journal)
        );
        assert_eq!(
            action_for_menu(&MenuId(ABOUT_MENU_ID.to_owned())),
            Some(TrayAction::About)
        );
        assert_eq!(
            action_for_menu(&MenuId(SETTINGS_MENU_ID.to_owned())),
            Some(TrayAction::Settings)
        );
        assert_eq!(
            action_for_menu(&MenuId(SETTINGS_FOLDER_MENU_ID.to_owned())),
            Some(TrayAction::SettingsFolder)
        );
        assert_eq!(
            action_for_menu(&MenuId(QUIT_MENU_ID.to_owned())),
            Some(TrayAction::Quit)
        );
        assert_eq!(action_for_menu(&MenuId("чужой".to_owned())), None);
    }

    #[test]
    fn left_release_opens_and_other_clicks_do_nothing() {
        let icon = TrayIconId::new("fasttracker");
        let rect = tray_icon::Rect {
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            size: tray_icon::dpi::PhysicalSize::new(16, 16),
        };
        let click = |button, button_state| TrayIconEvent::Click {
            id: icon.clone(),
            position: tray_icon::dpi::PhysicalPosition::new(0.0, 0.0),
            rect,
            button,
            button_state,
        };

        assert_eq!(
            action_for_event(&click(MouseButton::Left, MouseButtonState::Up)),
            Some(TrayAction::Open)
        );
        assert_eq!(
            action_for_event(&click(MouseButton::Left, MouseButtonState::Down)),
            None,
            "нажатие ещё не клик"
        );
        assert_eq!(
            action_for_event(&click(MouseButton::Right, MouseButtonState::Up)),
            None,
            "правая кнопка показывает меню, окно не трогаем"
        );
    }
    #[test]
    fn requests_are_drained_once() {
        remember(TrayAction::Open);
        remember(TrayAction::Quit);

        let first = Tray::poll();
        assert_eq!(first, vec![TrayAction::Open, TrayAction::Quit]);
        assert!(Tray::poll().is_empty(), "повторно просьбы не отдаются");
    }

    #[test]
    fn icons_decode() {
        assert!(icon_from_png(TRAY_ICON).is_ok());
        let window = window_icon().expect("значок окна");
        assert_eq!(window.width, 256);
        assert_eq!(window.rgba.len(), 256 * 256 * 4);
    }
}
