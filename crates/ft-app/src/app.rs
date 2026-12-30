//! Окно приложения: отрисовка и связь модели с фоновым потоком.
//!
//! Здесь только egui: раскладка, виджеты, текстуры. Правила поведения живут
//! в [`BoardModel`] и проверяются тестами без окна.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, Align, Frame, Layout, Margin, RichText};
use ft_api::OrgKind;
use ft_core::{Attachment, IssueKey};
use ft_images::DecodedImage;

use crate::about;
use crate::board_view::{self, BoardAction, CardMenuAction};
use crate::build_info;
use crate::config::{self, Config, SavedOrganization, WindowGeometry};
use crate::diagnostics;
use crate::issue_panel::{self, PanelAction};
use crate::journal_window::{self, JournalAction, JournalUi};
use crate::login::{ClientId, LoginFlow, LoginTab};
use crate::mcp::UiMcp;
use crate::model::{BoardModel, Effect, Status, UpdateState};
use crate::notifications;
use crate::settings::{self, SettingsAction};
use crate::theme::*;
use crate::widgets::{
    account_menu, avatar, bell_button, brand, field, field_label, footnote, icon_button,
    mcp_button, menu_button, notice, primary_button, secondary_button, tab_button, Icon,
};
use crate::worker::{Command, Event, Worker};

/// Как часто перечитывать системные настройки Windows.
const SYSTEM_POLL: std::time::Duration = std::time::Duration::from_secs(2);

pub struct FastTrackerApp {
    model: BoardModel,
    config_path: Option<PathBuf>,
    worker: Option<Worker>,
    /// Текстуры обложек: принадлежат отрисовке, поэтому живут здесь, а не в
    /// модели.
    images: HashMap<String, egui::TextureHandle>,
    /// Высота самой длинной колонки: по ней выравниваются остальные.
    board_height: f32,
    /// Номер открытия панели задачи: с ним сбрасывается её ширина.
    panel_generation: u32,
    /// Была ли панель открыта на прошлом кадре.
    panel_was_open: bool,
    new_org_id: String,
    new_org_title: String,
    /// Идущий вход через Яндекс: пока он не закончился, окно показывает
    /// ожидание.
    login: Option<LoginFlow>,
    /// Чем закончился прошлый вход.
    login_error: Option<String>,
    /// Какая вкладка экрана входа открыта.
    login_tab: LoginTab,
    /// Идентификатор OAuth-приложения: поле на обеих вкладках входа.
    client_id: ClientId,
    /// Токен, вставленный со страницы Яндекса.
    token_draft: String,
    /// Когда последний раз правили строку поиска: ищем после паузы.
    search_edited_at: Option<std::time::Instant>,
    /// Текст, по которому уже искали.
    search_sent: String,
    /// Когда последний раз правили поиск в диалоге связи.
    link_search_at: Option<std::time::Instant>,
    /// Строка, по которой уже искали в диалоге связи.
    link_search_sent: String,
    /// Когда последний раз проверяли изменения в своих задачах.
    last_watch_at: Option<std::time::Instant>,
    /// Сколько уведомлений было в прошлом кадре: трей не дёргаем зря.
    last_unread: usize,
    /// Пользователь нажал «Выйти»: ждём подтверждения.
    logout_confirm: bool,
    /// Открыто окно добавления организации по идентификатору.
    organization_window_open: bool,
    /// Масштаб картинки в окне просмотра вложения.
    preview_zoom: f32,
    /// Какое вложение открыто: при смене масштаб сбрасывается.
    preview_shown: Option<String>,
    /// Значок в трее: пока он есть, закрытие окна сворачивает приложение.
    tray: Option<crate::tray::Tray>,
    /// Пользователь выбрал «Выход»: закрытию окна больше не мешаем.
    quitting: bool,
    /// MCP-сервер: значок в строке состояния и настройки.
    mcp: UiMcp,
    /// Токен Трекера в памяти: по нему MCP-сервер строит клиент API.
    tracker_token: Option<ft_api::Token>,
    /// Окно журнала: ошибки и сообщения, выгрузка в файл.
    journal: JournalUi,
    /// Открыто окно «О программе».
    about_open: bool,
    /// Открыто окно настроек.
    settings_open: bool,
    /// Почему не удалось изменить автозапуск: показывается в окне настроек.
    autostart_error: Option<String>,
    /// Последние прочитанные системные настройки Windows.
    system: crate::system::SystemSettings,
    /// Что уже применено к окну: чтобы не пересобирать стили каждый кадр.
    applied_appearance: Option<AppliedAppearance>,
    /// Какой системный масштаб текста уже применён.
    applied_text_scale: Option<u32>,
    /// Когда последний раз читали реестр Windows.
    last_system_poll: Option<std::time::Instant>,
    /// Положение и размер окна в этом кадре: сохраняются при выходе.
    window_geometry: Option<WindowGeometry>,
    /// Куда прокручена доска в этом кадре.
    board_scroll: egui::Vec2,
    /// Прокрутка из прошлого запуска: применяется в первом же кадре доски.
    board_scroll_restore: Option<egui::Vec2>,
    /// Задача, открытая в прошлый раз: открывается после загрузки доски.
    restore_issue: Option<IssueKey>,
}

/// Состояние оформления, уже применённое к egui.
#[derive(Clone, Copy, Debug, PartialEq)]
struct AppliedAppearance {
    theme: crate::config::SavedTheme,
    system_theme: Option<egui::Theme>,
    system: crate::system::SystemSettings,
}

impl FastTrackerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config_path = Config::default_path();
        let config = config_path.as_deref().map(Config::load).unwrap_or_default();

        // Поле заполняется сохранённым идентификатором: его нужно видеть, чтобы
        // заменить или забыть.
        let client_id = ClientId::new(config.oauth_client_id.clone(), config::client_id_from_env());

        // Что вернуть на место после запуска: прокрутку доски и открытую
        // задачу. Геометрию окна применяет `main` ещё до создания окна.
        let restore_issue = config
            .open_issue
            .as_deref()
            .and_then(|key| IssueKey::parse(key).ok());
        let board_scroll_restore = config
            .board_scroll
            .map(|[x, y]| egui::Vec2::new(x, y))
            .filter(|offset| offset.is_finite());
        // Геометрию прошлого запуска помним с первого кадра: если приложение
        // закроют раньше, чем окно нарисуется, сохранять всё равно будет что.
        let window_geometry = config.window.filter(|window| window.is_usable());
        let autostart_error = sync_autostart(&config);

        let mut app = Self {
            model: BoardModel::new(config),
            config_path,
            worker: None,
            images: HashMap::new(),
            board_height: 0.0,
            panel_generation: 0,
            panel_was_open: false,
            new_org_id: String::new(),
            new_org_title: String::new(),
            login: None,
            login_error: None,
            login_tab: LoginTab::default(),
            client_id,
            token_draft: String::new(),
            search_edited_at: None,
            search_sent: String::new(),
            link_search_at: None,
            link_search_sent: String::new(),
            last_watch_at: None,
            last_unread: 0,
            logout_confirm: false,
            organization_window_open: false,
            preview_zoom: 1.0,
            preview_shown: None,
            tray: crate::tray::Tray::new(&cc.egui_ctx),
            quitting: false,
            mcp: UiMcp::new(&cc.egui_ctx),
            tracker_token: None,
            journal: JournalUi::default(),
            about_open: false,
            settings_open: false,
            autostart_error,
            system: crate::system::SystemSettings::default(),
            applied_appearance: None,
            applied_text_scale: None,
            last_system_poll: None,
            window_geometry,
            board_scroll: egui::Vec2::ZERO,
            board_scroll_restore,
            restore_issue,
        };

        // Прошлый запуск не завершился: сказать об этом сразу, а не только
        // в журнале, который пользователь ещё не открывал.
        if let Some(stale) = diagnostics::stale_run() {
            app.model.notice = Some(stale.message());
        }

        app.refresh_system(&cc.egui_ctx, true);
        app.sync_appearance(&cc.egui_ctx);
        app.start_worker(&cc.egui_ctx);
        app
    }

    fn start_worker(&mut self, ctx: &egui::Context) {
        let Some(token) = config::load_token() else {
            return;
        };

        let cache_dir = Config::cache_dir().unwrap_or_else(|| PathBuf::from("cache"));
        let worker = Worker::spawn(token.clone(), cache_dir, ctx.clone());

        self.tracker_token = Some(token);
        let effects = self.model.startup();
        self.worker = Some(worker);
        self.apply(effects);
        ft_log::info("app", "фоновая загрузка запущена");

        // Сервер мог быть выключен выходом из учётной записи: включаем снова,
        // если пользователь оставил его включённым в настройках.
        self.sync_mcp();
        self.start_mcp_if_enabled();
    }

    /// Выполняет эффекты модели: команды потоку и сохранение настроек.
    fn apply(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Worker(command) => {
                    if let Some(worker) = &self.worker {
                        worker.send(command);
                    }
                }
                Effect::Persist => self.persist(),
            }
        }
    }

    /// Перечитывает системные настройки Windows не чаще раза в две секунды.
    ///
    /// Размер текста и контрастная схема меняются из параметров Windows, без
    /// событий окну приложения: поэтому их приходится опрашивать самим.
    fn refresh_system(&mut self, ctx: &egui::Context, force: bool) {
        let now = std::time::Instant::now();
        let due = force
            || self
                .last_system_poll
                .is_none_or(|at| now.duration_since(at) >= SYSTEM_POLL);
        if !due {
            return;
        }
        self.last_system_poll = Some(now);

        let fresh = crate::system::read();
        if fresh != self.system {
            self.system = fresh;
            ft_log::debug(
                "theme",
                format!(
                    "системные настройки: текст {}%, контрастность {}",
                    self.system.text_scale_percent,
                    if self.system.high_contrast {
                        "включена"
                    } else {
                        "выключена"
                    }
                ),
            );
            self.sync_appearance(ctx);
        }
    }

    /// Применяет тему оформления и системный масштаб текста к egui.
    ///
    /// Смена темы пересобирает стили виджетов, поэтому делаем это только при
    /// изменении состояния, а не каждый кадр.
    fn sync_appearance(&mut self, ctx: &egui::Context) {
        let preference = self.model.config().theme;
        let system_theme = ctx.system_theme();
        let applied = AppliedAppearance {
            theme: preference,
            system_theme,
            system: self.system,
        };

        if self.applied_appearance != Some(applied) {
            crate::theme::apply(ctx, preference, system_theme, &self.system);
            self.applied_appearance = Some(applied);
            ctx.request_repaint();
        }

        let text_scale = self.system.text_scale_percent;
        if self.applied_text_scale != Some(text_scale) {
            // Масштаб интерфейса — не DPI экрана: Windows задаёт его отдельно,
            // а DPI по-прежнему умножается сверху самим egui.
            ctx.set_zoom_factor(self.system.scale_factor());
            self.applied_text_scale = Some(text_scale);
            ctx.request_repaint();
        }
    }

    fn persist(&mut self) {
        let Some(path) = &self.config_path else {
            ft_log::warn(
                "config",
                "каталог настроек недоступен: изменения не сохранены",
            );
            return;
        };

        match self.model.config().save(path) {
            Ok(()) => ft_log::debug("config", format!("настройки сохранены: {}", path.display())),
            Err(error) => ft_log::warn(
                "config",
                format!("настройки не сохранены ({}): {error}", path.display()),
            ),
        }
    }

    /// Запоминает положение и размер окна: применяется при следующем запуске.
    ///
    /// Развёрнутость сохраняется сразу, а не только при выходе: именно из-за
    /// неё окно и открывалось обычным. Обычные размеры при этом не затираются
    /// размерами экрана — иначе после разворота обратно окно осталось бы во
    /// весь экран.
    fn remember_geometry(&mut self, ctx: &egui::Context) {
        let info = ctx.input(|input| input.viewport().clone());
        let Some(geometry) = remembered_geometry(&info, self.window_geometry) else {
            return;
        };

        let was_maximized = self.window_geometry.is_some_and(|window| window.maximized);
        self.window_geometry = Some(geometry);

        if geometry.maximized != was_maximized {
            self.model.config_mut().window = Some(geometry);
            self.persist();
        }
    }

    /// Сохраняет состояние сеанса: окно, прокрутку доски, открытую задачу.
    ///
    /// Вызывается и при выходе, и при сворачивании в трей: если приложение
    /// просто закроют из трея, следующий запуск тоже должен всё помнить.
    fn save_session(&mut self) {
        if let Some(geometry) = self.window_geometry {
            self.model.config_mut().window = Some(geometry);
        }
        self.model.config_mut().board_scroll = Some([self.board_scroll.x, self.board_scroll.y]);
        self.persist();
    }

    /// Открывает задачу из прошлого запуска, когда доска уже загрузилась.
    fn restore_open_issue(&mut self) {
        let Some(key) = self.restore_issue.clone() else {
            return;
        };
        if self.model.board.is_none() || self.model.open.is_some() {
            return;
        }

        if self.model.issues.iter().any(|issue| issue.key == key) {
            self.restore_issue = None;
            ft_log::debug(
                "app",
                format!("открываю задачу из прошлого запуска: {}", key.as_str()),
            );
            let effects = self.model.open_issue(key);
            self.apply(effects);
        } else if self.model.status == Status::Ready && !self.model.has_more {
            // Задачу закрыли или она ушла на другую доску: панель не открываем.
            self.restore_issue = None;
            ft_log::debug("app", "задача из прошлого запуска на доске не найдена");
        }
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(worker) = &self.worker {
            while let Some(event) = worker.try_recv() {
                events.push(event);
            }
        }

        if events.is_empty() {
            return;
        }

        for event in events {
            // Картинки — забота отрисовки: модель о текстурах не знает.
            if let Event::Cover { key, image } = event {
                let texture =
                    ctx.load_texture(&key, to_color_image(&image), egui::TextureOptions::LINEAR);
                self.images.insert(key, texture);
                continue;
            }

            let effects = self.model.on_event(event);
            self.apply(effects);
        }

        // Ответ пришёл не по вводу: без этой просьбы окно показало бы его
        // только при следующем движении мыши (или через минуту), и ожидание
        // сохранения выглядело бы зависшим.
        ctx.request_repaint();
    }

    /// Передаёт MCP-серверу то, что он берёт из окна: доску и учётные данные.
    fn sync_mcp(&mut self) {
        self.mcp.sync_board(
            self.model.board.as_ref(),
            self.model.board_loaded(),
            self.model.has_more,
        );
        self.mcp.set_credentials(self.mcp_credentials());
    }

    /// Учётные данные для сервера: токен и выбранная организация.
    fn mcp_credentials(&self) -> Option<ft_api::Credentials> {
        let token = self.tracker_token.clone()?;
        let selected = self.model.organization()?;
        let organization = self
            .model
            .config()
            .organizations
            .iter()
            .find(|saved| saved.id == selected)
            .map(SavedOrganization::organization)?;
        Some(ft_api::Credentials::new(token, organization))
    }

    fn start_mcp_if_enabled(&mut self) {
        if self.model.config().mcp_enabled {
            self.start_mcp();
        }
    }

    fn start_mcp(&mut self) {
        let port = self.model.config().mcp_port();
        let read_only = self.model.config().mcp_read_only;
        self.mcp.start(port, read_only, crate::mcp::files_dir());

        match self.mcp.error() {
            Some(error) => ft_log::warn(
                "mcp",
                format!("сервер не запустился (порт {port}): {error}"),
            ),
            None => ft_log::info(
                "mcp",
                format!(
                    "сервер слушает порт {port}{}",
                    if read_only {
                        " (только чтение)"
                    } else {
                        ""
                    }
                ),
            ),
        }
    }

    /// Включает или выключает сервер по клику на значок.
    fn toggle_mcp(&mut self) {
        if self.mcp.running() {
            self.mcp.stop();
            ft_log::info("mcp", "сервер выключен пользователем");
            self.model.config_mut().mcp_enabled = false;
            self.model.notice = Some("MCP выключен".to_owned());
        } else {
            self.start_mcp();
            let running = self.mcp.running();
            self.model.config_mut().mcp_enabled = running;
            self.model.notice = Some(match (running, self.mcp.error()) {
                (true, _) => "MCP включён".to_owned(),
                (false, Some(error)) => format!("MCP не запустился: {error}"),
                (false, None) => "MCP не запустился".to_owned(),
            });
        }
        self.persist();
    }

    /// Перезапускает сервер после смены настроек: порт и режим чтения
    /// задаются при старте и на ходу не меняются.
    fn restart_mcp(&mut self) {
        let was_running = self.mcp.running();
        self.mcp.stop();
        if was_running {
            self.start_mcp();
        }
    }

    /// Изменения, которые агент сделал через MCP: окно их перечитывает.
    fn poll_mcp_events(&mut self, ctx: &egui::Context) {
        let events = self.mcp.take_events();
        if events.is_empty() {
            return;
        }

        for event in events {
            self.model.notice = Some(format!("MCP: {} — {}", event.key, event.action));
            if let Some(worker) = &self.worker {
                let open = self
                    .model
                    .open
                    .as_ref()
                    .is_some_and(|open| open.key == event.key);
                if open {
                    worker.send(Command::LoadIssue {
                        key: event.key.clone(),
                    });
                }
                // Карточку обновляем по самой задаче, а не полной перезагрузкой
                // доски: перезагрузка приходит раньше индекса Трекера и может
                // стереть только что созданную задачу.
                worker.send(Command::RefreshIssue {
                    key: event.key.clone(),
                    created: event.action == "создана",
                });
            }
        }
        ctx.request_repaint();
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar")
            .frame(
                Frame::NONE
                    .fill(PANEL())
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("FastTracker").font(bold(16.0)).color(TEXT()));

                    let organizations = self.model.config().organizations.clone();
                    let current = self.model.config().selected().map_or_else(
                        || "выберите организацию".to_owned(),
                        |org| org.title.clone(),
                    );

                    let mut chosen = None;
                    let mut cloud_search = false;
                    egui::ComboBox::from_id_salt("organization")
                        .selected_text(RichText::new(current).font(regular(12.5)))
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            for organization in &organizations {
                                let selected =
                                    self.model.organization() == Some(organization.id.as_str());
                                if ui.selectable_label(selected, &organization.title).clicked() {
                                    chosen = Some(organization.clone());
                                }
                            }

                            if let Some(error) = &self.model.organizations_error {
                                ui.separator();
                                ui.label(
                                    RichText::new("Список Яндекс 360 не получен")
                                        .font(regular(10.0))
                                        .color(MUTED()),
                                )
                                .on_hover_text(error);
                            }

                            ui.separator();
                            if self.model.cloud_searching {
                                ui.label(
                                    RichText::new("Ищу облачные организации…")
                                        .font(regular(11.5))
                                        .color(MUTED()),
                                )
                                .on_hover_text("Подтвердите вход в Yandex Cloud в браузере");
                            } else if ui
                                .selectable_label(false, "Найти облачные организации Yandex Cloud…")
                                .clicked()
                            {
                                cloud_search = true;
                                ui.close();
                            }

                            if let Some(error) = &self.model.cloud_error {
                                ui.label(
                                    RichText::new("Облачные организации не получены")
                                        .font(regular(10.0))
                                        .color(MUTED()),
                                )
                                .on_hover_text(error);
                            }

                            ui.separator();
                            if ui
                                .selectable_label(false, "+ добавить по идентификатору…")
                                .clicked()
                            {
                                self.organization_window_open = true;
                            }
                        });
                    if let Some(organization) = chosen {
                        let effects = self.model.switch_organization(organization);
                        self.images.clear();
                        self.apply(effects);
                    }
                    if cloud_search {
                        let effects = self.model.find_cloud_organizations();
                        self.apply(effects);
                    }

                    let boards = self.model.boards.clone();
                    let board_title = self
                        .model
                        .board
                        .as_ref()
                        .map_or_else(|| "доска".to_owned(), |board| board.name.clone());

                    let mut board_pick = None;
                    egui::ComboBox::from_id_salt("board")
                        .selected_text(RichText::new(board_title).font(regular(12.5)))
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for board in &boards {
                                let selected = self
                                    .model
                                    .board
                                    .as_ref()
                                    .is_some_and(|current| current.id == board.id);
                                if ui.selectable_label(selected, &board.name).clicked() {
                                    board_pick = Some((board.id, board.name.clone()));
                                }
                            }
                        });
                    if let Some((id, name)) = board_pick {
                        let effects = self.model.switch_board(id, name);
                        self.apply(effects);
                    }

                    // Перезагрузка рядом с названием доски: то же место, где
                    // браузер держит F5. Перечитывает доску целиком.
                    if icon_button(ui, Icon::Reload, "Перезагрузить доску (F5)") {
                        let effects = self.model.reload();
                        self.apply(effects);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Меню приложения: настройки, журнал, «О программе»,
                        // папки и выход. Крайний правый пункт шапки.
                        // Отдельным значком, а не строкой меню: шапка и без
                        // него занята организацией, доской и поиском.
                        menu_button(
                            ui,
                            "Меню: настройки, журнал, «О программе», выход",
                            |ui| {
                                if ui.button("Настройки").clicked() {
                                    self.open_settings(ui.ctx());
                                    ui.close();
                                }
                                if ui.button("Журнал · Ctrl+Shift+L").clicked() {
                                    self.open_journal(ui.ctx());
                                    ui.close();
                                }
                                if ui.button("О программе · F1").clicked() {
                                    self.open_about(ui.ctx());
                                    ui.close();
                                }
                                ui.separator();

                                // Обновления: пункт меняется по состоянию.
                                match self.model.update.clone() {
                                    UpdateState::Available(version) => {
                                        if ui
                                            .button(format!("Обновить до {version}"))
                                            .on_hover_text(
                                                "Скачать и установить: приложение перезапустится",
                                            )
                                            .clicked()
                                        {
                                            // Установка завершает процесс сразу:
                                            // сеанс сохраняем до неё, иначе окно
                                            // после перезапуска встанет по-старому.
                                            self.save_session();
                                            let effects = self.model.install_update();
                                            self.apply(effects);
                                            ui.close();
                                        }
                                    }
                                    UpdateState::Downloading(version) => {
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new(format!("Загрузка {version}…")),
                                        );
                                    }
                                    UpdateState::Unavailable(reason) => {
                                        ui.add_enabled(
                                            false,
                                            egui::Button::new("Обновления недоступны"),
                                        )
                                        .on_disabled_hover_text(reason);
                                    }
                                    _ => {
                                        if ui.button("Проверить обновления").clicked()
                                        {
                                            let effects = self.model.check_updates();
                                            self.apply(effects);
                                            ui.close();
                                        }
                                    }
                                }

                                ui.separator();
                                if ui.button("Открыть папку настроек").clicked()
                                {
                                    open_settings_folder();
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Закрыть FastTracker").clicked() {
                                    self.quit(ui.ctx());
                                    ui.close();
                                }
                            },
                        );

                        ui.add_space(12.0);

                        // Аккаунт и уведомления — один смысловой блок: кто я
                        // и что изменилось в моих задачах. Выход из аккаунта
                        // живёт в меню аккаунта, чтобы не стоять в одном клике
                        // от уведомлений.
                        let myself = self.model.myself.clone();
                        let texture = myself
                            .as_ref()
                            .and_then(|user| user.avatar_url.as_ref())
                            .and_then(|url| self.images.get(&crate::attachments::avatar_key(url)))
                            .cloned();

                        let mut logout = false;
                        account_menu(ui, myself.as_ref(), texture.as_ref(), |ui| {
                            if let Some(user) = &myself {
                                ui.horizontal(|ui| {
                                    avatar(ui, user, 32.0, texture.as_ref());
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(&user.display)
                                                .font(bold(12.5))
                                                .color(TEXT()),
                                        );
                                        if let Some(caption) =
                                            user.email.as_deref().or(user.login.as_deref())
                                        {
                                            ui.label(
                                                RichText::new(caption)
                                                    .font(regular(11.0))
                                                    .color(MUTED()),
                                            );
                                        }
                                    });
                                });
                            } else {
                                ui.label(RichText::new("Аккаунт").font(bold(12.5)).color(TEXT()));
                            }
                            ui.separator();
                            if ui
                                .button(RichText::new("Выйти из аккаунта…").font(regular(12.0)))
                                .on_hover_text("Забыть токен и вернуться к экрану входа")
                                .clicked()
                            {
                                logout = true;
                                ui.close();
                            }
                        });
                        if logout {
                            self.logout_confirm = true;
                        }

                        ui.add_space(6.0);

                        // Уведомления: что изменилось в моих задачах.
                        let unread = self.model.unread_notifications();
                        let tooltip = if unread == 0 {
                            "Уведомления".to_owned()
                        } else {
                            format!("Уведомления · {unread}")
                        };
                        if bell_button(ui, unread, &tooltip) {
                            self.model.notifications_open = true;
                            self.model.read_notifications();
                        }
                    });
                });

                ui.horizontal(|ui| {
                    // Простой поиск по доске: никакого языка запросов.
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.model.search_text)
                            .desired_width(420.0)
                            .hint_text("Поиск по доске: название, текст, комментарии, исполнитель")
                            .font(regular(12.5)),
                    );
                    if field.changed() {
                        self.search_edited_at = Some(std::time::Instant::now());
                    }

                    if self.model.is_searching()
                        && ui
                            .button(RichText::new("×").font(regular(13.0)))
                            .on_hover_text("Сбросить поиск")
                            .clicked()
                    {
                        self.model.search_text.clear();
                        self.search_edited_at = Some(std::time::Instant::now());
                        let effects = self.model.search("");
                        self.apply(effects);
                    }

                    if ui
                        .button(RichText::new("+ Задача").font(regular(12.5)))
                        .clicked()
                    {
                        self.model.open_new_issue();
                    }

                    // Сортировка доски: критерий и направление. Пока идёт
                    // поиск, порядок задан совпадением, и сортировка к нему
                    // не применяется — вместо кнопки говорим об этом прямо.
                    let sort = self.model.sort;
                    if self.model.is_searching() {
                        ui.label(
                            RichText::new("Порядок: по совпадению")
                                .font(regular(12.0))
                                .color(MUTED()),
                        )
                        .on_hover_text("Сортировка доски снова подействует после сброса поиска");
                    } else {
                        ui.menu_button(
                            RichText::new(format!("Сортировка: {}", sort.title()))
                                .font(regular(12.0)),
                            |ui| {
                                for key in [
                                    crate::model::SortKey::Created,
                                    crate::model::SortKey::Updated,
                                    crate::model::SortKey::Priority,
                                ] {
                                    let picked = sort.key == key;
                                    // Стрелка у выбранного пункта показывает
                                    // направление: повторный клик по нему
                                    // направление меняет.
                                    let label = if picked {
                                        format!(
                                            "{} {}",
                                            key.title(),
                                            if sort.descending { "↓" } else { "↑" }
                                        )
                                    } else {
                                        key.title().to_owned()
                                    };
                                    if ui
                                        .selectable_label(
                                            picked,
                                            RichText::new(label).font(regular(12.0)),
                                        )
                                        .clicked()
                                    {
                                        let effects = self.model.set_sort(key);
                                        self.apply(effects);
                                        ui.close();
                                    }
                                }

                                ui.separator();
                                let direction = if sort.descending {
                                    "Сортировать по возрастанию ↑"
                                } else {
                                    "Сортировать по убыванию ↓"
                                };
                                if ui
                                    .button(RichText::new(direction).font(regular(12.0)))
                                    .clicked()
                                {
                                    let effects = self.model.toggle_sort_direction();
                                    self.apply(effects);
                                    ui.close();
                                }
                            },
                        );
                    }
                });
            });
    }

    fn details_panel(&mut self, ui: &mut egui::Ui) {
        // Каждое открытие задачи начинается с половины ширины окна: ширину
        // запоминает сам egui, поэтому новое открытие получает новый номер.
        let is_open = self.model.open.is_some();
        if is_open && !self.panel_was_open {
            self.panel_generation = self.panel_generation.wrapping_add(1);
        }
        self.panel_was_open = is_open;

        if self.model.open.is_none() {
            return;
        }

        let half = (ui.ctx().content_rect().width() * 0.5).clamp(360.0, 980.0);

        // Поля берём по отдельности: панели нужен доступ и к открытой задаче,
        // и к текстурам картинок одновременно.
        let Self { model, images, .. } = self;
        let response = egui::Panel::right(("issue_panel", self.panel_generation))
            // Ширину можно менять, потянув за левый край.
            .resizable(true)
            .default_size(half)
            .size_range(340.0..=1200.0)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(PANEL()).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                let dictionaries = &model.dictionaries;
                let statuses = model.board_statuses();
                let active = model.active_users();
                let me = model.myself.clone();
                model.open.as_mut().and_then(|open| {
                    issue_panel::show(
                        ui,
                        open,
                        images,
                        dictionaries,
                        &statuses,
                        &active,
                        me.as_ref(),
                    )
                })
            });

        match response.inner {
            Some(PanelAction::Close) => {
                let effects = self.model.close_issue();
                self.apply(effects);
            }
            Some(PanelAction::SaveTitle(summary)) => {
                let effects = self.model.save_title(summary);
                self.apply(effects);
            }
            Some(PanelAction::StartEditTitle) => self.model.start_title_edit(),
            Some(PanelAction::CancelEditTitle) => self.model.cancel_title_edit(),
            Some(PanelAction::StartEditDescription) => self.model.start_description_edit(),
            Some(PanelAction::CancelEditDescription) => self.model.cancel_description_edit(),
            Some(PanelAction::SaveDescription) => {
                let effects = self.model.save_description();
                self.apply(effects);
            }
            Some(PanelAction::SubmitComment) => {
                let effects = self.model.submit_comment();
                self.apply(effects);
            }
            Some(PanelAction::SetStatus(status_key)) => {
                if let Some(key) = self.model.open.as_ref().map(|open| open.key.clone()) {
                    let effects = self.model.move_issue_to_status(&key, &status_key);
                    self.apply(effects);
                }
            }
            Some(PanelAction::SetAssignee(login)) => {
                let effects = self.model.set_assignee(login);
                self.apply(effects);
            }
            Some(PanelAction::SetPriority(key)) => {
                let effects = self.model.set_priority(key);
                self.apply(effects);
            }
            Some(PanelAction::SetIssueType(key)) => {
                let effects = self.model.set_issue_type(key);
                self.apply(effects);
            }
            Some(PanelAction::SetDeadline(text)) => {
                let effects = self.model.set_deadline(&text);
                self.apply(effects);
            }
            Some(PanelAction::OpenIssue(key)) => {
                let effects = self.model.open_issue(key);
                self.apply(effects);
            }
            Some(PanelAction::StartEditComment(comment_id, text)) => {
                self.model.start_comment_edit(&comment_id, &text);
            }
            Some(PanelAction::ReplyToComment(comment_id)) => {
                self.model.reply_to_comment(&comment_id);
            }
            Some(PanelAction::SaveCommentEdit) => {
                let effects = self.model.save_comment_edit();
                self.apply(effects);
            }
            Some(PanelAction::CancelCommentEdit) => self.model.cancel_comment_edit(),
            Some(PanelAction::Paste { target, at, paste }) => {
                let effects = self.model.paste_into(target, at, paste);
                self.apply(effects);
            }
            Some(PanelAction::OpenAttachment(attachment)) => {
                let effects = self.model.open_preview(&attachment);
                self.apply(effects);
            }
            Some(PanelAction::DownloadAttachment(attachment)) => {
                self.save_attachment(&attachment);
            }
            Some(PanelAction::RemoveAttachment(attachment)) => {
                self.model.ask_remove_attachment(&attachment);
            }
            Some(PanelAction::OpenLinkDialog) => self.model.open_link_dialog(),
            Some(PanelAction::ChangeLinkType {
                link_id,
                target,
                relationship,
            }) => {
                let link = self
                    .model
                    .open
                    .as_ref()
                    .and_then(|open| open.links.as_ref())
                    .and_then(|links| links.iter().find(|link| link.id == link_id))
                    .cloned();

                let effects = match link {
                    Some(link) => self.model.change_link_type(&link, &relationship),
                    None => Vec::new(),
                };
                let _ = target;
                self.apply(effects);
            }
            Some(PanelAction::RemoveLink(link_id)) => {
                let effects = self.model.remove_link(link_id);
                self.apply(effects);
            }
            Some(PanelAction::OpenInBrowser) => {
                if let Some(url) = self.model.open_issue_url() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
            Some(PanelAction::CopyLink) => {
                if let Some(url) = self.model.open_issue_url() {
                    ui.ctx().copy_text(url);
                    self.model.notice = Some("Ссылка скопирована".to_owned());
                }
            }
            None => {}
        }
    }

    /// Окно создания задачи.
    fn new_issue_window(&mut self, ctx: &egui::Context) {
        let effects = new_issue_dialog(ctx, &mut self.model);
        self.apply(effects);
    }

    /// Форма обязательных полей перехода между статусами.
    fn move_form_window(&mut self, ctx: &egui::Context) {
        if self.model.move_form.is_none() {
            return;
        }
        let users = self.model.dictionaries.users.clone();
        let action = self
            .model
            .move_form
            .as_mut()
            .and_then(|form| crate::move_form::show(ctx, form, &users));
        match action {
            Some(crate::move_form::MoveFormAction::Submit) => {
                let effects = self.model.submit_move_form();
                self.apply(effects);
            }
            Some(crate::move_form::MoveFormAction::Cancel) => self.model.cancel_move_form(),
            None => {}
        }
    }

    fn board_area(&mut self, ui: &mut egui::Ui) {
        if matches!(self.model.status, Status::Loading) && self.model.issues.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Загружаю доску…")
                        .font(regular(13.0))
                        .color(MUTED()),
                );
            });
            return;
        }

        let Some(board) = self.model.board.clone() else {
            match &self.model.status {
                // Без доски ошибка в нижней строке теряется, а пустой экран
                // выглядит как «досок нет». Показываем причину на месте доски.
                Status::Failed(message) => notice(ui, message, true),
                _ => {
                    ui.label(
                        RichText::new("Доска не выбрана")
                            .font(regular(13.0))
                            .color(MUTED()),
                    );
                }
            }
            return;
        };

        let organization = self.model.organization().unwrap_or_default().to_owned();
        // Задачи в выбранном порядке: колонки сохраняют его внутри себя.
        // Результаты поиска идут своим порядком — по важности совпадения.
        let issues = self.model.displayed_issues();
        // Прокрутку из прошлого запуска применяем один раз: дальше её ведёт
        // пользователь, а не сохранённое значение.
        let restore = self.board_scroll_restore.take();
        let output = board_view::show(
            ui,
            &board,
            &issues,
            &self.images,
            &organization,
            self.model.selected.as_ref(),
            self.model.myself.as_ref(),
            &self.model.collapsed,
            &mut self.board_height,
            restore,
        );
        self.board_scroll = output.offset;

        match output.action {
            Some(BoardAction::Select(key)) => {
                let effects = self.model.open_issue(key);
                self.apply(effects);
            }
            Some(BoardAction::Move { key, status_key }) => {
                let effects = self.model.move_issue_to_status(&key, &status_key);
                self.apply(effects);
            }
            Some(BoardAction::Deselect) => {
                let effects = self.model.close_issue();
                self.apply(effects);
            }
            Some(BoardAction::ToggleColumn { id, collapsed }) => {
                let effects = self.model.set_column_collapsed(&id, collapsed);
                self.apply(effects);
            }
            Some(BoardAction::CardMenu { key, action }) => self.card_menu(ui.ctx(), key, action),
            None => {}
        }
    }

    /// Действие из меню карточки: ссылки, ключ, назначение себя.
    fn card_menu(&mut self, ctx: &egui::Context, key: IssueKey, action: CardMenuAction) {
        match action {
            CardMenuAction::Open => {
                let effects = self.model.open_issue(key);
                self.apply(effects);
            }
            CardMenuAction::OpenInBrowser => {
                ctx.open_url(egui::OpenUrl::new_tab(ft_core::issue_url(key.as_str())));
            }
            CardMenuAction::CopyLink => {
                ctx.copy_text(ft_core::issue_url(key.as_str()));
                self.model.notice = Some(format!("Ссылка на {} скопирована", key.as_str()));
            }
            CardMenuAction::CopyKey => {
                ctx.copy_text(key.as_str().to_owned());
                self.model.notice = Some(format!("Ключ {} скопирован", key.as_str()));
            }
            CardMenuAction::AssignToMe => {
                let effects = self.model.assign_to_me(&key);
                self.apply(effects);
            }
        }
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("bottom_bar")
            .frame(
                Frame::NONE
                    .fill(BG())
                    .inner_margin(Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Текст строки собирает модель: в ней же проверяется,
                    // что ошибка важнее сообщения о прошлом действии.
                    let text = self.model.status_line();
                    ui.label(RichText::new(text).font(regular(11.5)).color(MUTED()));

                    if self.model.has_more
                        && ui
                            .add(egui::Button::new(
                                RichText::new("Показать ещё").font(regular(11.5)),
                            ))
                            .clicked()
                    {
                        let effects = self.model.load_more();
                        self.apply(effects);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Значок MCP — самый правый: там его ищут, как в IDE.
                        let status = self.mcp.status();
                        let response = mcp_button(ui, status);
                        if response.clicked() {
                            self.toggle_mcp();
                        }
                        if response.secondary_clicked() {
                            self.mcp.menu_open = true;
                        }
                        response.on_hover_text(self.mcp.tooltip());

                        if let Some(board) = &self.model.board {
                            ui.label(
                                RichText::new(format!("доска {}", board.id))
                                    .font(mono(10.5))
                                    .color(MUTED()),
                            );
                        }
                    });
                });
            });
    }

    /// Настройки MCP: адрес, токен, режим чтения и журнал вызовов.
    fn mcp_window(&mut self, ctx: &egui::Context) {
        if !self.mcp.menu_open {
            return;
        }

        let mut open = true;
        egui::Window::new("MCP")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(460.0)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-24.0, -56.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Сервер: {}", self.mcp.status().label()))
                            .font(bold(13.0))
                            .color(TEXT()),
                    );
                    if let Some(error) = self.mcp.error() {
                        ui.label(RichText::new(error).font(regular(11.0)).color(DANGER()));
                    }
                });
                ui.add_space(4.0);

                match self.mcp.endpoint() {
                    Some(endpoint) => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Адрес").font(regular(11.0)).color(MUTED()));
                            ui.monospace(&endpoint);
                            if ui.small_button("Скопировать").clicked() {
                                ctx.copy_text(endpoint.clone());
                            }
                        });
                    }
                    None => footnote(
                        ui,
                        "Сервер выключен. Левый клик по значку в строке состояния включает его.",
                    ),
                }

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Токен").font(regular(11.0)).color(MUTED()));
                    ui.monospace("••••••••");
                    if ui.small_button("Скопировать").clicked() {
                        ctx.copy_text(self.mcp.token().to_owned());
                    }
                });
                if let Some(error) = self.mcp.token_error() {
                    notice(ui, error, true);
                }

                ui.add_space(6.0);
                let mut read_only = self.model.config().mcp_read_only;
                if ui
                    .checkbox(
                        &mut read_only,
                        RichText::new("Только чтение: запретить правку задач").font(regular(12.0)),
                    )
                    .changed()
                {
                    self.model.config_mut().mcp_read_only = read_only;
                    self.persist();
                    self.restart_mcp();
                }

                ui.add_space(6.0);
                if ui.button("Скопировать конфиг для DSH").clicked() {
                    ctx.copy_text(self.mcp.config_snippet());
                    self.model.notice = Some("Конфиг MCP скопирован".to_owned());
                }
                if ui.button("Перевыпустить токен").clicked() {
                    match self.mcp.regenerate_token() {
                        Ok(()) => {
                            self.restart_mcp();
                            self.model.notice = Some("Токен MCP перевыпущен".to_owned());
                        }
                        Err(error) => {
                            self.model.notice =
                                Some(format!("Не удалось сохранить токен: {error}"));
                        }
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.label(
                    RichText::new("Последние вызовы")
                        .font(regular(11.5))
                        .color(MUTED()),
                );
                let records = self.mcp.records();
                if records.is_empty() {
                    footnote(ui, "Пока никто не вызывал инструменты.");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(170.0)
                        .show(ui, |ui| {
                            for record in &records {
                                let mark = if record.ok { "OK " } else { "ERR" };
                                ui.label(
                                    RichText::new(format!(
                                        "{} {} {:<12} {} {}",
                                        record.at.format("%H:%M:%S"),
                                        mark,
                                        record.tool,
                                        record.target,
                                        record.note
                                    ))
                                    .font(mono(10.5))
                                    .color(if record.ok {
                                        MUTED()
                                    } else {
                                        DANGER()
                                    }),
                                );
                            }
                        });
                }
            });

        if !open {
            self.mcp.menu_open = false;
        }
    }

    /// Повторный запуск просит показать окно: приложение могло быть в трее.
    fn pump_show_request(&mut self, ctx: &egui::Context) {
        if !crate::single::take_show_request() {
            return;
        }

        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Просьба закрыться от установщика.
    ///
    /// Перед заменой файлов и удалением экземпляр должен выйти: иначе папка
    /// установки занята, и установщик не сможет её обновить или снести.
    fn pump_quit_request(&mut self, ctx: &egui::Context) {
        if crate::single::take_quit_request() {
            ft_log::info("app", "закрытие по просьбе установщика");
            self.quit(ctx);
        }
    }

    /// Ищет после короткой паузы в наборе: на каждую букву запрос не шлём.
    fn poll_search(&mut self, ctx: &egui::Context) {
        let text = self.model.search_text.trim().to_owned();
        if text == self.search_sent {
            return;
        }

        let due = self
            .search_edited_at
            .is_some_and(|edited| edited.elapsed() >= std::time::Duration::from_millis(350));
        if !due {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
            return;
        }

        self.search_sent = text.clone();
        let effects = self.model.search(&text);
        self.apply(effects);
    }

    /// Раз в минуту проверяет, что изменилось в задачах, где я участвую.
    ///
    /// Проверка идёт и при свёрнутом окне: поток работает, пока живёт
    /// приложение.
    fn poll_watch(&mut self, ctx: &egui::Context) {
        if self.worker.is_none() {
            return;
        }

        let due = self
            .last_watch_at
            .is_none_or(|checked| checked.elapsed() >= std::time::Duration::from_secs(60));
        if due {
            self.last_watch_at = Some(std::time::Instant::now());
            let effects = self.model.check_watch();
            self.apply(effects);
        }

        let unread = self.model.unread_notifications();
        if unread != self.last_unread {
            self.last_unread = unread;
            if let Some(tray) = &mut self.tray {
                tray.show_unread(unread);
            }
            ctx.request_repaint();
        }
    }

    /// Окно просмотра вложения: картинку можно увеличивать, окно — двигать
    /// и растягивать. Для прочих форматов показывается заглушка.
    fn preview_window(&mut self, ctx: &egui::Context) {
        let Some(preview) = self.model.preview.clone() else {
            self.preview_shown = None;
            return;
        };

        let preview_id = format!("{}:{}", preview.issue, preview.attachment.id);
        if self.preview_shown.as_deref() != Some(preview_id.as_str()) {
            self.preview_shown = Some(preview_id);
            self.preview_zoom = 1.0;
        }

        let mut keep_open = true;
        let mut close = false;
        let mut download = false;
        let mut zoom = self.preview_zoom;
        let screen = ctx.content_rect();
        let default_size = egui::Vec2::new(
            (screen.width() * 0.8).min(900.0),
            (screen.height() * 0.78).min(560.0),
        );

        egui::Window::new(if preview.attachment.name.is_empty() {
            "Вложение".to_owned()
        } else {
            preview.attachment.name.clone()
        })
        // Постоянный id: заголовок меняется от вложения к вложению, а место
        // и размер окна должны запоминаться.
        .id(egui::Id::unique("attachment_preview"))
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(screen.center())
        .default_size(default_size)
        .min_size(egui::Vec2::new(420.0, 320.0))
        .collapsible(false)
        .resizable(true)
        .open(&mut keep_open)
        .show(ctx, |ui| {
            let image = preview.attachment.is_image();

            ui.horizontal(|ui| {
                // Кнопки в верхней строке: при большом изображении нижний
                // край окна уходит за экран, и до них было бы не добраться.
                if ui
                    .button(RichText::new("Скачать").font(regular(12.5)))
                    .clicked()
                {
                    download = true;
                }
                if ui
                    .button(RichText::new("Закрыть").font(regular(12.5)))
                    .clicked()
                {
                    close = true;
                }

                if image {
                    ui.separator();
                    if ui.small_button("−").on_hover_text("Уменьшить").clicked() {
                        zoom = (zoom / 1.25).clamp(0.1, 8.0);
                    }
                    if ui.small_button("+").on_hover_text("Увеличить").clicked() {
                        zoom = (zoom * 1.25).clamp(0.1, 8.0);
                    }
                    if ui
                        .small_button("1:1")
                        .on_hover_text("Масштаб 100%")
                        .clicked()
                    {
                        zoom = 1.0;
                    }
                    ui.label(
                        RichText::new(format!("{:.0}%", zoom * 100.0))
                            .font(regular(11.5))
                            .color(MUTED()),
                    );
                    ui.label(
                        RichText::new("Ctrl+колесо — масштаб")
                            .font(regular(10.5))
                            .color(MUTED()),
                    );
                }
            });
            ui.separator();

            if image {
                let full =
                    crate::attachments::full_image_key(&preview.issue, &preview.attachment.id);
                let thumb = crate::attachments::image_key(&preview.issue, &preview.attachment.id);
                let texture = self.images.get(&full).or_else(|| self.images.get(&thumb));

                match texture {
                    Some(texture) => {
                        let native = texture.resolution_vec2();

                        // Картинка живёт в прокручиваемой области: при
                        // увеличении её можно рассмотреть по частям, а не
                        // упираться в край окна. Высоту ограничиваем, чтобы
                        // окно не растягивалось на весь экран.
                        let viewport = (ui.available_height() - 16.0).clamp(160.0, 560.0);
                        egui::ScrollArea::both()
                            .auto_shrink([false, false])
                            .max_height(viewport)
                            .scroll_source(egui::scroll_area::ScrollSource {
                                drag: egui::scroll_area::DragScroll::Always,
                                ..Default::default()
                            })
                            .show(ui, |ui| {
                                let response = ui.add(
                                    egui::Image::new(texture).fit_to_exact_size(native * zoom),
                                );
                                if response.hovered() {
                                    let delta = ui.input(|input| input.zoom_delta());
                                    if delta != 1.0 {
                                        zoom = (zoom * delta).clamp(0.1, 8.0);
                                    }
                                }
                            });
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(
                                RichText::new("Загружаю картинку…")
                                    .font(regular(12.5))
                                    .color(MUTED()),
                            );
                        });
                    }
                }
            } else {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("Превью этого формата пока не поддерживается")
                            .font(regular(13.0))
                            .color(MUTED()),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{} · {}",
                            preview.attachment.name,
                            crate::attachments::human_size(preview.attachment.size)
                        ))
                        .font(regular(12.0))
                        .color(TEXT()),
                    );
                });
                ui.add_space(24.0);
            }
        });

        self.preview_zoom = zoom;

        if download {
            self.save_attachment(&preview.attachment);
        }

        if close || !keep_open {
            self.model.close_preview();
            self.preview_shown = None;
            self.preview_zoom = 1.0;
        }
    }

    /// Подтверждение удаления вложения: файл пропадёт из задачи.
    fn remove_attachment_window(&mut self, ctx: &egui::Context) {
        let Some(attachment) = self.model.confirm_remove.clone() else {
            return;
        };

        let mut keep_open = true;
        let mut confirmed = false;
        let mut cancelled = false;

        egui::Window::new("Удалить вложение?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new(format!(
                        "Файл «{}» будет удалён из задачи. Вернуть его не получится.",
                        attachment.name
                    ))
                    .font(regular(12.5))
                    .color(TEXT()),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let remove = egui::Button::new(
                        RichText::new("Удалить")
                            .font(regular(12.5))
                            .color(ON_DANGER()),
                    )
                    .fill(DANGER());
                    if ui.add(remove).clicked() {
                        confirmed = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancelled = true;
                    }
                });
            });

        if confirmed {
            let effects = self.model.remove_attachment();
            self.apply(effects);
        } else if cancelled || !keep_open {
            self.model.confirm_remove = None;
        }
    }

    /// Спрашивает, куда сохранить вложение, и отдаёт загрузку воркеру.
    fn save_attachment(&mut self, attachment: &Attachment) {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(&attachment.name)
            .save_file()
        else {
            return;
        };

        let effects = self.model.download_attachment(attachment, path);
        self.apply(effects);
    }

    /// Подтверждение выхода: токен забывается, вход придётся пройти заново.
    fn logout_window(&mut self, ctx: &egui::Context) {
        if !self.logout_confirm {
            return;
        }

        let mut keep_open = true;
        let mut confirmed = false;
        let mut cancelled = false;

        egui::Window::new("Выйти из учётной записи?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new(
                        "Токен будет забыт, доски закроются. Чтобы вернуться, \
                         придётся войти заново.",
                    )
                    .font(regular(12.5))
                    .color(TEXT()),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let leave = egui::Button::new(
                        RichText::new("Выйти")
                            .font(regular(12.5))
                            .color(ON_DANGER()),
                    )
                    .fill(DANGER());
                    if ui.add(leave).clicked() {
                        confirmed = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancelled = true;
                    }
                });
            });

        if confirmed {
            self.logout_confirm = false;
            self.logout(ctx);
        } else if cancelled || !keep_open {
            self.logout_confirm = false;
        }
    }

    /// Список уведомлений: что изменилось в моих задачах.
    fn notifications_window(&mut self, ctx: &egui::Context) {
        if !self.model.notifications_open {
            return;
        }

        // Окно само решает, как его показать; модель получает только выбор:
        // какую задачу открыть и закрыли ли список.
        let picked = notifications::window(
            ctx,
            &mut self.model.notifications_open,
            &self.model.notifications,
        );

        if let Some(index) = picked.open {
            let effects = self.model.open_notification(index);
            self.apply(effects);
        }

        if picked.clear {
            self.model.clear_notifications();
            // Счётчик непрочитанных изменился внутри кадра: трей обновится
            // в следующем `logic`, но просим перерисовку явно, чтобы метка
            // исчезла сразу, а не после следующего события.
            self.last_unread = 0;
            if let Some(tray) = &mut self.tray {
                tray.show_unread(0);
            }
            ctx.request_repaint();
        }

        if picked.closed {
            self.model.read_notifications();
        }
    }

    /// Ищет задачу для связи после паузы в наборе.
    fn poll_link_search(&mut self, ctx: &egui::Context) {
        if !self.model.link_dialog.visible {
            // Диалог закрылся не только по «Отмене» (например, связь уже
            // добавлена): состояние поиска иначе переживёт его открытие.
            self.link_search_sent.clear();
            self.link_search_at = None;
            return;
        }

        let text = self.model.link_dialog.query.trim().to_owned();
        if text == self.link_search_sent {
            return;
        }

        let due = self
            .link_search_at
            .is_some_and(|edited| edited.elapsed() >= std::time::Duration::from_millis(300));
        if !due {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
            return;
        }

        self.link_search_sent = text.clone();
        let effects = self.model.search_for_link(&text);
        self.apply(effects);
    }

    /// Диалог добавления связи: две вкладки, как в веб-клиенте.
    fn link_window(&mut self, ctx: &egui::Context) {
        if !self.model.link_dialog.visible {
            return;
        }

        let mut keep_open = true;
        let mut close = false;

        egui::Window::new("Добавить связь")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.set_width(460.0);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Тип связи")
                            .font(regular(12.0))
                            .color(MUTED()),
                    );
                    let selected =
                        crate::issue_panel::link_type_title(&self.model.link_dialog.relationship);
                    egui::ComboBox::from_id_salt("dialog_link_type")
                        .selected_text(RichText::new(selected).font(regular(12.0)))
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for (key, title) in crate::issue_panel::LINK_TYPES {
                                let picked = self.model.link_dialog.relationship == key;
                                if ui.selectable_label(picked, title).clicked() {
                                    self.model.link_dialog.relationship = key.to_owned();
                                }
                            }
                        });
                });
                match self.model.link_dialog.relationship.as_str() {
                    "is subtask for" => {
                        ui.label(
                            RichText::new("Выбранная задача станет родительской для открытой")
                                .font(regular(11.0))
                                .color(MUTED()),
                        );
                    }
                    "is parent task for" => {
                        ui.label(
                            RichText::new("Выбранная задача станет подзадачей открытой")
                                .font(regular(11.0))
                                .color(MUTED()),
                        );
                    }
                    _ => {}
                }
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    let find = self.model.link_dialog.tab == crate::model::LinkTab::Find;
                    if ui.selectable_label(find, "Найти задачу").clicked() {
                        self.model.link_dialog.tab = crate::model::LinkTab::Find;
                    }
                    let create = self.model.link_dialog.tab == crate::model::LinkTab::Create;
                    if ui.selectable_label(create, "Создать задачу").clicked() {
                        self.model.link_dialog.tab = crate::model::LinkTab::Create;
                    }
                });
                ui.separator();

                match self.model.link_dialog.tab {
                    crate::model::LinkTab::Find => {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut self.model.link_dialog.query)
                                .desired_width(ui.available_width())
                                .hint_text("Ключ или часть названия"),
                        );
                        if field.changed() {
                            self.link_search_at = Some(std::time::Instant::now());
                        }
                        ui.add_space(6.0);

                        let results = self.model.link_dialog.results.clone();
                        match &results {
                            None => {
                                ui.label(
                                    RichText::new("Начните вводить: найдём по ключу и названию")
                                        .font(regular(11.5))
                                        .color(MUTED()),
                                );
                            }
                            Some(found) if found.is_empty() => {
                                ui.label(
                                    RichText::new("Ничего не найдено")
                                        .font(regular(12.0))
                                        .color(MUTED()),
                                );
                            }
                            Some(found) => {
                                egui::ScrollArea::vertical()
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                        for issue in found.clone() {
                                            let picked = self.model.link_dialog.selected.as_ref()
                                                == Some(&issue.key);
                                            let title =
                                                format!("{} · {}", issue.key, issue.summary);
                                            if ui.selectable_label(picked, title).clicked() {
                                                self.model.pick_link_issue(&issue.key);
                                            }
                                        }
                                    });
                            }
                        }

                        ui.add_space(8.0);
                        if let Some(error) = &self.model.link_dialog.error {
                            ui.label(RichText::new(error).font(regular(11.5)).color(DANGER()));
                            ui.add_space(6.0);
                        }
                        ui.horizontal(|ui| {
                            let busy = self.model.link_dialog.busy;
                            let ready = !busy && self.model.link_dialog.selected.is_some();
                            let label = if busy {
                                "Связываю…"
                            } else {
                                "Связать"
                            };
                            if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                                let effects = self.model.submit_link_find();
                                self.apply(effects);
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    }
                    crate::model::LinkTab::Create => {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Очередь").font(regular(12.0)).color(MUTED()));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.model.link_dialog.queue)
                                    .desired_width(140.0),
                            );
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Заголовок")
                                .font(regular(12.0))
                                .color(MUTED()),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut self.model.link_dialog.summary)
                                .desired_width(ui.available_width())
                                .hint_text("Название новой задачи"),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Задача создастся с пустым описанием и сразу свяжется с этой.",
                            )
                            .font(regular(11.0))
                            .color(MUTED()),
                        );
                        ui.add_space(8.0);
                        if let Some(error) = &self.model.link_dialog.error {
                            ui.label(RichText::new(error).font(regular(11.5)).color(DANGER()));
                            ui.add_space(6.0);
                        }
                        ui.horizontal(|ui| {
                            let busy = self.model.link_dialog.busy;
                            let ready = !busy
                                && !self.model.link_dialog.summary.trim().is_empty()
                                && !self.model.link_dialog.queue.trim().is_empty();
                            let label = if busy {
                                "Создаю…"
                            } else {
                                "Создать и связать"
                            };
                            if ui.add_enabled(ready, egui::Button::new(label)).clicked() {
                                let effects = self.model.submit_link_create();
                                self.apply(effects);
                            }
                            if ui.button("Отмена").clicked() {
                                close = true;
                            }
                        });
                    }
                }
            });

        if !keep_open || close {
            self.model.close_link_dialog();
            self.link_search_sent.clear();
            self.link_search_at = None;
        }
    }

    /// Что просит пользователь через трей.
    fn pump_tray(&mut self, ctx: &egui::Context) {
        if self.tray.is_none() {
            return;
        }

        for action in crate::tray::Tray::poll() {
            match action {
                crate::tray::TrayAction::Open => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                crate::tray::TrayAction::Journal => {
                    self.open_journal(ctx);
                }
                crate::tray::TrayAction::About => {
                    self.open_about(ctx);
                }
                crate::tray::TrayAction::Settings => {
                    self.open_settings(ctx);
                }
                crate::tray::TrayAction::SettingsFolder => open_settings_folder(),
                crate::tray::TrayAction::Quit => {
                    self.quit(ctx);
                }
            }
        }
    }

    /// Показывает окно журнала: команду могут дать трей, меню и клавиши.
    fn open_journal(&mut self, ctx: &egui::Context) {
        self.journal.open = true;
        ft_log::debug("app", "журнал открыт");
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// Показывает окно «О программе».
    fn open_about(&mut self, ctx: &egui::Context) {
        self.about_open = true;
        ft_log::debug("app", "открыто окно «О программе»");
        ctx.request_repaint();
    }

    /// Показывает окно настроек: команду могут дать меню и трей.
    fn open_settings(&mut self, ctx: &egui::Context) {
        self.settings_open = true;
        ft_log::debug("app", "открыто окно настроек");
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// Окно настроек: тема, автозапуск и сведения о системе.
    fn settings_window(&mut self, ctx: &egui::Context) {
        let before = self.model.config().theme;
        let mut theme = before;
        let autostart = self.model.config().autostart;
        let actions = settings::window(
            ctx,
            &mut self.settings_open,
            &mut theme,
            autostart,
            self.autostart_error.as_deref(),
            &self.system,
        );

        if theme != before {
            self.model.config_mut().theme = theme;
            self.persist();
            ft_log::debug("app", format!("выбрана тема: {theme:?}"));
            self.applied_appearance = None;
            self.sync_appearance(ctx);
            ctx.request_repaint();
        }

        for action in actions {
            match action {
                SettingsAction::OpenFolder => open_settings_folder(),
                SettingsAction::SetAutostart(enabled) => {
                    match crate::autostart::set_enabled(enabled) {
                        Ok(()) => {
                            self.model.config_mut().autostart = enabled;
                            self.autostart_error = None;
                            self.persist();
                            ft_log::info(
                                "autostart",
                                if enabled {
                                    "автозапуск при входе в Windows включён"
                                } else {
                                    "автозапуск при входе в Windows выключен"
                                },
                            );
                        }
                        Err(error) => {
                            ft_log::warn("autostart", format!("автозапуск не изменён: {error}"));
                            self.autostart_error = Some(error);
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Завершает приложение: то же, что «Выход» в меню значка.
    fn quit(&mut self, ctx: &egui::Context) {
        ft_log::info("app", "выход по команде пользователя");
        self.quitting = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Горячие клавиши окна: F1 — «О программе», Ctrl+Shift+L — журнал.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = take_shortcuts(ctx);

        if pressed.journal {
            self.open_journal(ctx);
        }
        if pressed.about {
            self.open_about(ctx);
        }
    }

    /// Окно журнала: записи из фоновых потоков и действия с ними.
    fn journal_window(&mut self, ctx: &egui::Context) {
        if self.journal.open {
            self.journal.refresh();
        }

        let log_path = ft_log::file_path();
        let actions = journal_window::window(ctx, &mut self.journal, log_path.as_deref());

        for action in actions {
            match action {
                JournalAction::Copy(text) => {
                    ctx.copy_text(text);
                    ft_log::debug("journal", "записи скопированы в буфер обмена");
                }
                JournalAction::Export => self.export_journal(),
                JournalAction::OpenFolder(path) => open_folder(&path),
                JournalAction::Clear => {
                    self.journal.clear();
                    ft_log::info("journal", "журнал очищен");
                }
            }
        }
    }

    /// Сохраняет журнал в текстовый файл: его пересылают при сообщении об
    /// ошибке, поэтому сверху — сведения о сборке.
    fn export_journal(&mut self) {
        let name = format!(
            "fasttracker-log-{}.txt",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(name)
            .add_filter("Текстовый файл", &["txt"])
            .save_file()
        else {
            return;
        };

        let mut text = build_info::title_line();
        text.push_str("\r\n");
        text.push_str(&format!("система: {}", build_info::system_line()));
        text.push_str("\r\n\r\n");
        text.push_str(&ft_log::export(&ft_log::all()));

        match std::fs::write(&path, text) {
            Ok(()) => {
                ft_log::info("journal", format!("журнал сохранён: {}", path.display()));
                self.model.notice = Some(format!("Журнал сохранён: {}", path.display()));
            }
            Err(error) => {
                ft_log::warn(
                    "journal",
                    format!("журнал не сохранён ({}): {error}", path.display()),
                );
                self.model.notice = Some(format!("Журнал не сохранён: {error}"));
            }
        }
    }

    /// Окно «О программе»: версия, сборка и папки.
    fn about_window(&mut self, ctx: &egui::Context) {
        let actions = about::window(ctx, &mut self.about_open);

        for action in actions {
            match action {
                about::AboutAction::OpenFolder(path) => open_folder(&path),
                about::AboutAction::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            }
        }
    }

    /// Закрытие окна сворачивает приложение в трей, а не завершает работу.
    ///
    /// Если трея нет, закрытие работает как обычно: иначе окно нельзя было бы
    /// закрыть вовсе. После «Выхода» закрытию тоже не мешаем.
    fn keep_in_tray(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|input| input.viewport().close_requested());
        if close_action(closing, self.quitting, self.tray.is_some()) == CloseAction::Hide {
            self.save_session();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    /// Проверяет, чем закончился вход через Яндекс.
    fn poll_login(&mut self, ctx: &egui::Context) {
        let Some(flow) = &self.login else {
            return;
        };

        match flow.poll() {
            // Пока ждём браузер, окно должно перерисовываться: иначе
            // результат появится только по движению мыши.
            None => ctx.request_repaint_after(std::time::Duration::from_millis(120)),
            Some(Ok(token)) => {
                self.login = None;
                match config::save_token(&token) {
                    Ok(()) => {
                        self.login_error = None;
                        self.start_worker(ctx);
                    }
                    Err(error) => {
                        ft_log::warn("login", format!("токен не сохранён: {error}"));
                        self.login_error =
                            Some(format!("Вход выполнен, но токен не сохранён: {error}"));
                    }
                }
                ctx.request_repaint();
            }
            Some(Err(message)) => {
                ft_log::warn("login", format!("вход не выполнен: {message}"));
                self.login = None;
                self.login_error = Some(message);
                ctx.request_repaint();
            }
        }
    }

    /// Экран входа и выбора организации: карточка по центру окна.
    fn no_credentials_screen(&mut self, ui: &mut egui::Ui) {
        const CARD_WIDTH: f32 = 420.0;

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG()))
            .show(ui, |ui| {
                // Окно может быть низким: карточка должна оставаться
                // доступной, поэтому прокручиваем, а не обрезаем.
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space((ui.available_height() * 0.10).clamp(8.0, 90.0));

                        ui.vertical_centered(|ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(CARD_WIDTH, 0.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    Frame::NONE
                                        .fill(PANEL())
                                        .corner_radius(egui::CornerRadius::same(16))
                                        .stroke(egui::Stroke::new(1.0, BORDER()))
                                        .shadow(egui::epaint::Shadow {
                                            offset: [0, 6],
                                            blur: 24,
                                            spread: 0,
                                            color: egui::Color32::from_black_alpha(28),
                                        })
                                        .inner_margin(Margin::symmetric(28, 26))
                                        .show(ui, |ui| {
                                            ui.set_width(CARD_WIDTH - 56.0);

                                            if config::load_token().is_some() {
                                                self.organization_card(ui);
                                            } else {
                                                self.login_card(ui);
                                            }
                                        });
                                },
                            );
                        });

                        ui.add_space(24.0);
                    });
            });
    }

    /// Содержимое карточки входа: две вкладки — токен и браузер.
    fn login_card(&mut self, ui: &mut egui::Ui) {
        brand(ui);
        ui.add_space(18.0);

        if let Some(error) = &self.login_error {
            notice(ui, error, true);
            ui.add_space(14.0);
        }

        if self.login.is_some() {
            self.waiting_block(ui);
            return;
        }

        self.login_tabs(ui);
        ui.add_space(16.0);

        match self.login_tab {
            LoginTab::Token => self.token_login(ui),
            LoginTab::Browser => self.browser_login(ui),
        }
    }

    /// Две вкладки способа входа: по токену и через браузер.
    fn login_tabs(&mut self, ui: &mut egui::Ui) {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;

        ui.horizontal(|ui| {
            for tab in LoginTab::ALL {
                if tab_button(ui, self.login_tab == tab, tab.title(), width) {
                    self.login_tab = tab;
                    self.login_error = None;
                }
            }
        });
    }

    /// Поле ClientID: одно и то же на обеих вкладках.
    ///
    /// Поле показывается всегда, даже когда идентификатор уже сохранён:
    /// иначе старый ClientID не заменить.
    fn client_id_block(&mut self, ui: &mut egui::Ui) {
        let mut forget = false;

        ui.horizontal(|ui| {
            field_label(ui, "ClientID приложения");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_forget = self.client_id.is_saved() || self.client_id.value().is_some();
                if can_forget
                    && ui
                        .small_button(RichText::new("забыть").font(regular(11.0)))
                        .on_hover_text("Очистить поле и удалить сохранённый идентификатор")
                        .clicked()
                {
                    forget = true;
                }
            });
        });
        ui.add_space(4.0);

        let response = field(
            ui,
            &mut self.client_id.draft,
            "например, 1a2b3c4d5e6f7g8h9i0jkl",
            false,
        );
        if response.lost_focus() {
            self.save_client_id();
        }

        ui.add_space(6.0);
        footnote(
            ui,
            "По умолчанию подставлен ClientID приложения автора FastTracker. \
             Если не доверяете ему, создайте своё приложение на oauth.yandex.ru \
             и вставьте его ClientID.",
        );
        ui.add_space(8.0);
        login_permissions(ui);

        if self.client_id.is_from_env() {
            footnote(
                ui,
                "Значение задано переменной окружения FASTTRACKER_OAUTH_CLIENT_ID: \
                 правка в поле действует до перезапуска.",
            );
        }

        if forget {
            self.client_id.forget();
            self.save_client_id();
        }
    }

    /// Вкладка входа через браузер.
    fn browser_login(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Приложение откроет браузер и получит доступ к Трекеру после \
                 подтверждения. Пароль никуда не передаётся.",
            )
            .font(regular(13.0))
            .color(TEXT()),
        );
        ui.add_space(16.0);

        self.client_id_block(ui);
        ui.add_space(12.0);

        let ready = self.client_id.value().is_some();
        let start = ui
            .add_enabled_ui(ready, |ui| primary_button(ui, "Войти через Яндекс"))
            .inner;
        ui.add_space(10.0);
        self.redirect_hint(ui);

        if start {
            self.start_browser_login(ui.ctx());
        }
    }

    /// Вкладка входа готовым токеном.
    fn token_login(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Скопируйте токен со страницы Яндекса и вставьте его сюда. \
                 Этот путь нужен, если браузер не открывается.",
            )
            .font(regular(13.0))
            .color(TEXT()),
        );
        ui.add_space(14.0);

        self.client_id_block(ui);
        ui.add_space(12.0);

        // Страница с токеном — ссылкой рядом с подписью поля: кнопка во всю
        // ширину делала карточку выше окна.
        let mut open_page = false;
        ui.horizontal(|ui| {
            field_label(ui, "Токен");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = self.client_id.value().is_some();
                open_page = ui
                    .add_enabled_ui(ready, |ui| {
                        ui.link(RichText::new("открыть страницу с токеном").font(regular(11.0)))
                    })
                    .inner
                    .clicked();
            });
        });
        ui.add_space(4.0);

        let response = field(ui, &mut self.token_draft, "вставьте токен", true);
        let ready = !self.token_draft.trim().is_empty();
        let by_enter =
            response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        ui.add_space(10.0);

        let submit = ui
            .add_enabled_ui(ready, |ui| primary_button(ui, "Войти"))
            .inner;

        if open_page {
            if let Some(client_id) = self.client_id.value() {
                self.save_client_id();
                let url = ft_api::auth::token_page_url(&client_id);
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }

        if ready && (submit || by_enter) {
            self.accept_token(ui.ctx());
        }
    }

    /// Начинает вход через браузер с ClientID из поля.
    fn start_browser_login(&mut self, ctx: &egui::Context) {
        let Some(client_id) = self.client_id.value() else {
            return;
        };

        self.save_client_id();
        self.login_error = None;

        let context = ctx.clone();
        let redirect = self.model.config().oauth_redirect();
        self.login = Some(LoginFlow::start(client_id, redirect, move |url: &str| {
            context.open_url(egui::OpenUrl::new_tab(url.to_owned()));
        }));
        ctx.request_repaint();
    }

    /// Запоминает ClientID из поля в настройках.
    fn save_client_id(&mut self) {
        if !self.client_id.is_dirty() {
            return;
        }

        self.model.config_mut().oauth_client_id = self.client_id.value();
        self.client_id.remember();
        self.persist();
    }

    /// Ожидание возврата браузера.
    fn waiting_block(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.add_space(4.0);
            ui.label(
                RichText::new("Ждём подтверждения в браузере…")
                    .font(regular(13.5))
                    .color(TEXT()),
            );
        });
        ui.add_space(8.0);
        footnote(
            ui,
            "Открылась страница Яндекса. Разрешите доступ — окно обновится само. \
             Если браузер не открылся, нажмите «Отмена» и попробуйте снова.",
        );
        ui.add_space(14.0);
        if secondary_button(ui, "Отмена") {
            if let Some(flow) = &self.login {
                flow.cancel();
            }
            self.login = None;
        }
    }

    /// Строка с адресом возврата и копированием.
    fn redirect_hint(&mut self, ui: &mut egui::Ui) {
        let redirect = self
            .model
            .config()
            .oauth_redirect()
            .unwrap_or_else(|| config::DEFAULT_REDIRECT.to_owned());

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Адрес возврата:")
                    .font(regular(11.5))
                    .color(MUTED()),
            );
            if ui
                .small_button(RichText::new("копировать").font(regular(11.0)))
                .on_hover_text("Вставьте его в настройки OAuth-приложения")
                .clicked()
            {
                ui.ctx().copy_text(redirect.clone());
            }
        });
        ui.label(RichText::new(&redirect).font(mono(11.0)).color(TEXT()));
    }

    /// Карточка добавления организации: токен уже есть, доски ещё нет.
    fn organization_card(&mut self, ui: &mut egui::Ui) {
        brand(ui);
        ui.add_space(18.0);

        ui.label(
            RichText::new("Добавьте организацию")
                .font(bold(16.0))
                .color(TEXT()),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Идентификатор вида bpf… у организации Yandex Cloud, число — \
                 у Яндекс 360. Вид определяется по форме идентификатора.",
            )
            .font(regular(12.5))
            .color(MUTED()),
        );
        ui.add_space(14.0);

        field_label(ui, "Идентификатор");
        ui.add_space(4.0);
        field(ui, &mut self.new_org_id, "7730273 или bpf…", false);
        ui.add_space(10.0);

        field_label(ui, "Название в списке");
        ui.add_space(4.0);
        field(
            ui,
            &mut self.new_org_title,
            "как показывать в списке",
            false,
        );
        ui.add_space(16.0);

        let ready = !self.new_org_id.trim().is_empty();
        if ui
            .add_enabled_ui(ready, |ui| primary_button(ui, "Сохранить и открыть"))
            .inner
        {
            self.save_new_organization(ui.ctx());
        }

        ui.add_space(14.0);
        footnote(
            ui,
            "Идентификатор организации — часть адреса её страницы в Трекере.",
        );
    }

    /// Окно добавления организации по идентификатору.
    ///
    /// Список Яндекс 360 приложение получает само; здесь вводят организации,
    /// которых в нём нет, — в первую очередь Yandex Cloud (`bpf…`).
    fn organization_window(&mut self, ctx: &egui::Context) {
        if !self.organization_window_open {
            return;
        }

        let mut keep_open = true;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new("Добавить организацию")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.set_width(420.0);

                ui.label(
                    RichText::new(
                        "Организации Яндекс 360 находятся сами, если у приложения есть \
                         доступ directory:read_organization. Облачные организации \
                         Yandex Cloud (bpf…) находятся пунктом «Найти облачные \
                         организации Yandex Cloud…» в списке организаций. Здесь \
                         идентификатор вводят вручную.",
                    )
                    .font(regular(12.0))
                    .color(MUTED()),
                );
                ui.add_space(12.0);

                field_label(ui, "Идентификатор");
                ui.add_space(4.0);
                field(ui, &mut self.new_org_id, "7730273 или bpf…", false);
                ui.add_space(8.0);

                field_label(ui, "Название в списке");
                ui.add_space(4.0);
                field(
                    ui,
                    &mut self.new_org_title,
                    "как показывать в списке",
                    false,
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    let ready = !self.new_org_id.trim().is_empty();
                    if ui
                        .add_enabled(ready, egui::Button::new("Добавить"))
                        .clicked()
                    {
                        submit = true;
                    }
                    if ui.button("Отмена").clicked() {
                        cancel = true;
                    }
                });
            });

        if submit {
            self.save_new_organization(ctx);
        } else if cancel || !keep_open {
            self.organization_window_open = false;
            self.new_org_id.clear();
            self.new_org_title.clear();
        }
    }

    /// Забывает токен и возвращает экран входа.
    fn logout(&mut self, ctx: &egui::Context) {
        let _ = config::clear_token();
        crate::secret::clear_cloud_token();
        self.worker = None;
        self.images.clear();
        self.model = BoardModel::new(self.model.config().clone());
        self.login_error = None;
        // Без токена MCP-серверу нечего показывать: выключаем его совсем.
        self.mcp.stop();
        self.mcp.set_credentials(None);
        self.mcp.sync_board(None, 0, false);
        self.tracker_token = None;
        ctx.request_repaint();
    }

    /// Принимает токен, вставленный вручную, и запускает работу.
    fn accept_token(&mut self, ctx: &egui::Context) {
        let value = self.token_draft.trim().to_owned();
        if value.is_empty() {
            return;
        }

        let token = ft_api::Token::new(value);
        if let Err(error) = config::save_token(&token) {
            self.login_error = Some(format!("Не удалось сохранить токен: {error}"));
            return;
        }

        self.token_draft.clear();
        self.login_error = None;
        self.start_worker(ctx);
        ctx.request_repaint();
    }

    fn save_new_organization(&mut self, ctx: &egui::Context) {
        let id = self.new_org_id.trim().to_owned();
        let title = match self.new_org_title.trim() {
            "" => id.clone(),
            value => value.to_owned(),
        };
        let kind = if id.starts_with("bpf") {
            OrgKind::Cloud
        } else {
            OrgKind::Yandex360
        };

        let organization = SavedOrganization::new(id, kind, title);
        let effects = self.model.add_organization(organization.clone());
        self.apply(effects);

        self.new_org_id.clear();
        self.new_org_title.clear();
        self.organization_window_open = false;

        if self.worker.is_none() {
            // Экран входа: работника ещё нет, он сам подхватит организацию.
            self.start_worker(ctx);
        } else {
            // Приложение уже работает: переключаемся на новую организацию.
            let effects = self.model.switch_organization(organization);
            self.images.clear();
            self.apply(effects);
        }
        ctx.request_repaint();
    }
}

/// Права, которые нужны приложению на oauth.yandex.ru.
///
/// Без `tracker:read` Трекер отвечает 403 и доски не приходят; без
/// `tracker:write` не работают правка и комментарии. Список организаций
/// Яндекс 360 — необязательное удобство: без него остаются сохранённые
/// организации и ручной ввод.
fn login_permissions(ui: &mut egui::Ui) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            RichText::new("Права приложения на oauth.yandex.ru:")
                .font(regular(11.0))
                .color(MUTED()),
        );
        permission_row(ui, "tracker:read", "читать доски и задачи (обязательно)");
        permission_row(
            ui,
            "tracker:write",
            "создавать и править задачи, комментарии (обязательно)",
        );
        permission_row(
            ui,
            "directory:read_organization",
            "список организаций Яндекс 360 (по желанию)",
        );
    });
}

/// Одна строка списка прав: ключ доступа и что он разрешает.
fn permission_row(ui: &mut egui::Ui, scope: &str, what: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(scope).font(mono(10.5)).color(TEXT()));
        ui.label(
            RichText::new(format!("— {what}"))
                .font(regular(10.5))
                .color(MUTED()),
        );
    });
}

/// Что делать с просьбой закрыть окно.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseAction {
    /// Закрыть окно и завершить приложение.
    Allow,
    /// Спрятать окно в трей: приложение продолжает работать.
    Hide,
}

/// Решение по закрытию окна.
///
/// Без значка в трее прятать окно нельзя: пользователь не смог бы его вернуть.
fn close_action(closing: bool, quitting: bool, has_tray: bool) -> CloseAction {
    if closing && has_tray && !quitting {
        CloseAction::Hide
    } else {
        CloseAction::Allow
    }
}

/// Обычная геометрия окна по сведениям о видовом экране.
///
/// `None` — окно свёрнуто, развёрнуто или размеры ещё не известны: такой
/// прямоугольник нельзя считать обычным местом окна.
fn geometry_of(info: &egui::ViewportInfo) -> Option<WindowGeometry> {
    if info.maximized == Some(true) || info.minimized == Some(true) {
        return None;
    }

    rect_of(info)
}

/// Место и размер окна из сведений о видовом экране, без учёта состояния.
fn rect_of(info: &egui::ViewportInfo) -> Option<WindowGeometry> {
    let (outer, inner) = (info.outer_rect?, info.inner_rect?);
    if outer.width() < 200.0 || outer.height() < 200.0 {
        return None;
    }

    Some(WindowGeometry {
        x: outer.min.x,
        y: outer.min.y,
        width: inner.width(),
        height: inner.height(),
        maximized: false,
    })
}

/// Что запомнить о геометрии окна: `None` — оставить прежнее.
///
/// Развёрнутое окно отдаёт размеры экрана, а не своё обычное место: записать
/// их как обычные значило бы открыть следующий запуск большим окном без
/// разворота. Поэтому при развороте меняется только признак, а место и размер
/// остаются от последнего обычного состояния.
fn remembered_geometry(
    info: &egui::ViewportInfo,
    previous: Option<WindowGeometry>,
) -> Option<WindowGeometry> {
    if info.minimized == Some(true) {
        return None;
    }

    match info.maximized {
        Some(true) => {
            let base = previous
                .filter(|window| window.is_usable())
                .or_else(|| rect_of(info))?;
            Some(WindowGeometry {
                maximized: true,
                ..base
            })
        }
        // Пока состояние окна неизвестно, обычную геометрию не пишем: иначе
        // сохранённый признак разворота мог бы стереться в первом кадре.
        None => None,
        Some(false) => geometry_of(info),
    }
}

/// Открывает каталог в проводнике.
///
/// `ctx.open_url` для папки на Windows ненадёжен, а `cmd /C start` режет путь
/// по `&`; explorer принимает путь отдельным аргументом, поэтому здесь он.
fn open_folder(path: &std::path::Path) {
    if let Err(error) = std::process::Command::new("explorer").arg(path).spawn() {
        ft_log::warn(
            "app",
            format!("папка не открыта ({}): {error}", path.display()),
        );
    }
}

/// Какие окна просят открыть горячие клавиши.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shortcuts {
    journal: bool,
    about: bool,
}

/// Читает и потребляет горячие клавиши окна.
///
/// Вынесено из [`FastTrackerApp`]: так правила проверяются на настоящем
/// вводе egui, без окна и без приложения.
fn take_shortcuts(ctx: &egui::Context) -> Shortcuts {
    let journal = ctx.input_mut(|input| {
        input.consume_shortcut(&egui::KeyboardShortcut::new(
            egui::Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
            egui::Key::L,
        ))
    });
    let about = ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F1));

    Shortcuts { journal, about }
}

/// Приводит запись автозапуска в реестре к сохранённой настройке.
///
/// Включённый автозапуск обновляет путь к исполняемому файлу после переноса
/// или обновления приложения; выключенный убирает нашу запись. Ошибку не
/// роняем в журнал молча: окно настроек покажет её рядом с переключателем.
fn sync_autostart(config: &Config) -> Option<String> {
    match crate::autostart::set_enabled(config.autostart) {
        Ok(()) => {
            ft_log::debug(
                "autostart",
                if config.autostart {
                    "автозапуск при входе в Windows включён"
                } else {
                    "автозапуск при входе в Windows выключен"
                },
            );
            None
        }
        Err(error) => {
            ft_log::warn(
                "autostart",
                format!("автозапуск не приведён к настройке: {error}"),
            );
            Some(error)
        }
    }
}

/// Открывает каталог настроек: там config.json и запасной файл токена, если
/// хранилище учётных данных недоступно.
fn open_settings_folder() {
    let Some(path) = Config::default_path() else {
        ft_log::warn("app", "каталог настроек неизвестен");
        return;
    };

    match path.parent() {
        Some(dir) => open_folder(dir),
        None => open_folder(&path),
    }
}

impl eframe::App for FastTrackerApp {
    /// Возвращает Ctrl+C/X/V в приложение: см. `clipboard::translate`.
    ///
    /// Штатный перехват eframe выключен (`clipboard_shortcuts`), иначе Ctrl+V
    /// с файлами не порождает никакого события, и вставить их нельзя.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::clipboard::translate(raw_input);
    }

    /// Логика, которая работает и при спрятанном окне.
    ///
    /// eframe не рисует скрытое окно и не зовёт `ui`, но `logic` зовёт всегда,
    /// когда попросили перерисовку. Именно здесь обрабатываются просьбы трея
    /// («Открыть FastTracker») и второго экземпляра — иначе окно из трея было
    /// бы не вернуть, — а также обновляются уведомления и MCP.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.refresh_system(ctx, false);
        self.sync_appearance(ctx);

        self.pump_tray(ctx);
        self.pump_show_request(ctx);
        self.pump_quit_request(ctx);
        self.keep_in_tray(ctx);

        if self.worker.is_none() {
            // Размер текста Windows меняется без событий приложению, поэтому
            // даже на экране входа периодически просыпаемся для проверки.
            ctx.request_repaint_after(SYSTEM_POLL);
            return;
        }

        self.poll_events(ctx);
        self.restore_open_issue();
        self.sync_mcp();
        self.poll_mcp_events(ctx);
        self.poll_watch(ctx);

        // Уведомления и фоновая проверка доски работают и в трее; заодно
        // проверяем системный размер текста и контрастную схему.
        ctx.request_repaint_after(SYSTEM_POLL);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.remember_geometry(ui.ctx());
        self.refresh_system(ui.ctx(), false);
        self.sync_appearance(ui.ctx());
        self.handle_shortcuts(ui.ctx());

        // На экране входа доска недоступна, но журнал и «О программе» нужны:
        // именно там пользователь ищет, куда делся вход.
        if self.worker.is_none() {
            self.poll_login(ui.ctx());
            self.no_credentials_screen(ui);
            self.journal_window(ui.ctx());
            self.about_window(ui.ctx());
            self.settings_window(ui.ctx());
            return;
        }

        self.poll_search(ui.ctx());
        self.poll_link_search(ui.ctx());

        // F5 — как в браузере: перечитываем всё, что сейчас на экране.
        if ui.ctx().input(|input| input.key_pressed(egui::Key::F5)) {
            let effects = self.model.reload();
            self.apply(effects);
        }

        self.top_bar(ui);
        self.details_panel(ui);
        self.bottom_bar(ui);

        egui::CentralPanel::default()
            .frame(
                Frame::NONE
                    .fill(BG())
                    .inner_margin(Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| self.board_area(ui));

        // Окна рисуем после панелей: иначе они могут оказаться под доской.
        self.new_issue_window(ui.ctx());
        self.link_window(ui.ctx());
        self.notifications_window(ui.ctx());
        self.preview_window(ui.ctx());
        self.remove_attachment_window(ui.ctx());
        self.logout_window(ui.ctx());
        self.organization_window(ui.ctx());
        self.mcp_window(ui.ctx());
        self.journal_window(ui.ctx());
        self.about_window(ui.ctx());
        self.settings_window(ui.ctx());
        self.move_form_window(ui.ctx());
    }

    /// Штатное закрытие: сохраняем сеанс и снимаем отметку о запуске, иначе
    /// следующий старт примет этот запуск за аварийный.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session();
        diagnostics::finish_run();
    }
}

/// Окно создания задачи. Возвращает эффекты формы, которые нужно применить.
///
/// Окно перетаскивается за заголовок и растягивается: длинное описание
/// удобнее набирать в большом поле. Поле описания занимает оставшуюся высоту,
/// поэтому растёт вместе с окном. Кнопки вынесены в нижнюю панель, как в окне
/// уведомлений: иначе при растягивании окно само увеличивалось бы каждым
/// кадром вслед за содержимым.
fn new_issue_dialog(ctx: &egui::Context, model: &mut BoardModel) -> Vec<Effect> {
    if !model.form.visible {
        return Vec::new();
    }

    let mut keep_open = true;
    let mut submit = false;
    let mut cancel = false;
    let default_size = egui::vec2(620.0, 600.0);

    egui::Window::new("Новая задача")
        // Постоянный id: размер и место запоминаются между открытиями.
        .id(egui::Id::unique("new_issue_window"))
        .collapsible(false)
        .resizable(true)
        .default_size(default_size)
        .min_size([480.0, 460.0])
        // Якорь запрещал бы перетаскивание: по центру окно стоит только при
        // первом показе, дальше его двигают за заголовок.
        .default_pos(ctx.content_rect().center() - default_size * 0.5)
        .open(&mut keep_open)
        .show(ctx, |ui| {
            egui::Panel::bottom("new_issue_actions")
                .frame(egui::Frame::NONE)
                .show_separator_line(false)
                .show(ui, |ui| {
                    ui.separator();
                    ui.horizontal(|ui| {
                        let ready = !model.form.summary.trim().is_empty();
                        if ui
                            .add_enabled(ready, egui::Button::new("Создать"))
                            .clicked()
                        {
                            submit = true;
                        }
                        if ui.button("Отмена").clicked() {
                            cancel = true;
                        }
                    });
                });

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    let dictionaries = model.dictionaries.clone();

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Очередь").font(regular(12.0)).color(MUTED()));
                        let queue = ui.add(
                            egui::TextEdit::singleline(&mut model.form.queue)
                                .desired_width(140.0)
                                .hint_text("ARCHGAN"),
                        );
                        if queue.changed() {
                            // Тип от прежней очереди мог стать недоступным.
                            model.clear_unavailable_form_type();
                        }

                        ui.add_space(12.0);
                        ui.label(RichText::new("Тип").font(regular(12.0)).color(MUTED()));
                        let issue_types = dictionaries.issue_types_for_queue(&model.form.queue);
                        let selected = issue_types
                            .iter()
                            .find(|kind| kind.key == model.form.issue_type)
                            .map_or("по умолчанию".to_owned(), |kind| {
                                kind.display.clone()
                            });
                        egui::ComboBox::from_id_salt("new_type")
                            .selected_text(RichText::new(selected).font(regular(12.0)))
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        model.form.issue_type.is_empty(),
                                        "по умолчанию",
                                    )
                                    .clicked()
                                {
                                    model.form.issue_type.clear();
                                }
                                for kind in issue_types {
                                    let picked = model.form.issue_type == kind.key;
                                    if ui.selectable_label(picked, &kind.display).clicked() {
                                        model.form.issue_type = kind.key.clone();
                                    }
                                }
                            });
                    });
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Приоритет")
                                .font(regular(12.0))
                                .color(MUTED()),
                        );
                        let selected = dictionaries
                            .priorities
                            .iter()
                            .find(|priority| priority.key == model.form.priority)
                            .map_or("обычный".to_owned(), |priority| {
                                priority.display.clone()
                            });
                        egui::ComboBox::from_id_salt("new_priority")
                            .selected_text(RichText::new(selected).font(regular(12.0)))
                            .width(160.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(model.form.priority.is_empty(), "обычный")
                                    .clicked()
                                {
                                    model.form.priority.clear();
                                }
                                for priority in &dictionaries.priorities {
                                    let picked = model.form.priority == priority.key;
                                    if ui.selectable_label(picked, &priority.display).clicked() {
                                        model.form.priority = priority.key.clone();
                                    }
                                }
                            });

                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("Исполнитель")
                                .font(regular(12.0))
                                .color(MUTED()),
                        );
                        let selected = dictionaries
                            .users
                            .iter()
                            .find(|user| {
                                model.form.assignee == user.login.clone().unwrap_or_default()
                            })
                            .map_or("не назначен".to_owned(), |user| {
                                user.display.clone()
                            });
                        let active = model.active_users();
                        if let Some(choice) = crate::widgets::assignee_combo(
                            ui,
                            "new_assignee",
                            &selected,
                            &model.form.assignee,
                            &dictionaries.users,
                            &active,
                        ) {
                            model.form.assignee = choice.unwrap_or_default();
                        }
                    });
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Срок").font(regular(12.0)).color(MUTED()));
                        ui.add(
                            egui::TextEdit::singleline(&mut model.form.deadline)
                                .desired_width(140.0)
                                .hint_text("ГГГГ-ММ-ДД"),
                        );
                        ui.label(
                            RichText::new("можно оставить пустым")
                                .font(regular(11.0))
                                .color(MUTED()),
                        );
                    });
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new("Заголовок")
                            .font(regular(12.0))
                            .color(MUTED()),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut model.form.summary)
                            .desired_width(ui.available_width())
                            .hint_text("Коротко о задаче"),
                    );
                    ui.add_space(6.0);

                    ui.label(RichText::new("Описание").font(regular(12.0)).color(MUTED()));
                    let width = ui.available_width();
                    let height = ui.available_height().max(120.0);
                    ui.add_sized(
                        [width, height],
                        egui::TextEdit::multiline(&mut model.form.description)
                            .desired_rows(8)
                            .hint_text("Разметка Markdown, как в веб-клиенте"),
                    );
                });
        });

    if !keep_open || cancel {
        model.close_new_issue();
        return Vec::new();
    }
    if submit {
        return model.submit_new_issue();
    }
    Vec::new()
}

fn to_color_image(image: &DecodedImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [image.width as usize, image.height as usize],
        &image.rgba,
    )
}
#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::{
        close_action, geometry_of, new_issue_dialog, remembered_geometry, take_shortcuts,
        CloseAction, Shortcuts,
    };
    use crate::config::{Config, WindowGeometry};
    use crate::model::BoardModel;

    #[test]
    fn closing_hides_to_tray_unless_quitting() {
        assert_eq!(close_action(true, false, true), CloseAction::Hide);
        assert_eq!(
            close_action(true, true, true),
            CloseAction::Allow,
            "после «Выхода» окно закрывается по-настоящему"
        );
        assert_eq!(
            close_action(true, false, false),
            CloseAction::Allow,
            "без трея окно прятать некуда: пользователь не смог бы его вернуть"
        );
        assert_eq!(close_action(false, false, true), CloseAction::Allow);
    }

    /// Контекст с одним нажатием клавиши — как от настоящей клавиатуры.
    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Context {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };

        let mut output = ctx.run_pass(input, |_| {});
        output.textures_delta.clear();
        ctx
    }

    #[test]
    fn f1_opens_about_and_ctrl_shift_l_opens_journal() {
        let about = take_shortcuts(&key_press(egui::Key::F1, egui::Modifiers::NONE));
        assert_eq!(
            about,
            Shortcuts {
                about: true,
                ..Shortcuts::default()
            }
        );

        let journal = take_shortcuts(&key_press(
            egui::Key::L,
            egui::Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        ));
        assert_eq!(
            journal,
            Shortcuts {
                journal: true,
                ..Shortcuts::default()
            }
        );
    }

    #[test]
    fn plain_key_opens_nothing() {
        assert_eq!(
            take_shortcuts(&key_press(egui::Key::L, egui::Modifiers::NONE)),
            Shortcuts::default()
        );
    }

    #[test]
    fn shortcut_is_consumed_once() {
        let ctx = key_press(egui::Key::F1, egui::Modifiers::NONE);
        assert!(take_shortcuts(&ctx).about);
        assert!(
            !take_shortcuts(&ctx).about,
            "следующий кадр не открывает окно повторно"
        );
    }

    #[test]
    fn geometry_keeps_outer_position_and_inner_size() {
        let info = egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(120.0, 64.0),
                egui::vec2(1300.0, 840.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(128.0, 95.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        assert_eq!(
            geometry_of(&info),
            Some(crate::config::WindowGeometry {
                x: 120.0,
                y: 64.0,
                width: 1280.0,
                height: 800.0,
                maximized: false,
            })
        );
    }

    /// Окно было обычным: запоминается место, размер и что разворота нет.
    fn normal_window() -> WindowGeometry {
        WindowGeometry {
            x: 120.0,
            y: 64.0,
            width: 1280.0,
            height: 800.0,
            maximized: false,
        }
    }

    /// Сведения о развёрнутом окне: система отдаёт в них размеры экрана.
    fn maximized_info() -> egui::ViewportInfo {
        egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1920.0, 1080.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(8.0, 31.0),
                egui::vec2(1904.0, 1041.0),
            )),
            maximized: Some(true),
            ..Default::default()
        }
    }

    #[test]
    fn maximized_window_keeps_its_normal_place_and_size() {
        let geometry = remembered_geometry(&maximized_info(), Some(normal_window()))
            .expect("развёрнутое окно тоже запоминаем");

        assert!(geometry.maximized, "признак разворота сохраняется");
        assert_eq!(
            (geometry.x, geometry.y, geometry.width, geometry.height),
            (120.0, 64.0, 1280.0, 800.0),
            "размеры экрана не подменяют обычные: иначе разворот обратно оставил бы окно во весь экран"
        );
    }

    #[test]
    fn maximized_window_without_normal_geometry_uses_its_own_rect() {
        let geometry = remembered_geometry(&maximized_info(), None)
            .expect("развёрнутое окно без прошлого вида всё равно запоминается");

        assert!(geometry.maximized);
        assert_eq!((geometry.width, geometry.height), (1904.0, 1041.0));
    }

    #[test]
    fn unmaximized_window_clears_the_flag() {
        let previous = WindowGeometry {
            maximized: true,
            ..normal_window()
        };
        let info = egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(40.0, 30.0),
                egui::vec2(1000.0, 700.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(48.0, 61.0),
                egui::vec2(984.0, 660.0),
            )),
            maximized: Some(false),
            ..Default::default()
        };

        let geometry = remembered_geometry(&info, Some(previous)).expect("обычное окно");
        assert!(!geometry.maximized);
        assert_eq!((geometry.x, geometry.y), (40.0, 30.0));
        assert_eq!((geometry.width, geometry.height), (984.0, 660.0));
    }

    #[test]
    fn unknown_or_minimized_state_keeps_previous_geometry() {
        let unknown = egui::ViewportInfo {
            maximized: None,
            ..maximized_info()
        };
        assert_eq!(
            remembered_geometry(&unknown, Some(normal_window())),
            None,
            "пока состояние неизвестно, сохранённое не трогаем"
        );

        let minimized = egui::ViewportInfo {
            minimized: Some(true),
            ..maximized_info()
        };
        assert_eq!(
            remembered_geometry(&minimized, Some(normal_window())),
            None,
            "свёрнутое окно не запоминаем"
        );
    }

    /// Кадр окна новой задачи с указанными событиями ввода.
    fn run_new_issue_pass(
        ctx: &egui::Context,
        model: &mut BoardModel,
        events: Vec<egui::Event>,
    ) -> Vec<crate::model::Effect> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1280.0, 800.0),
            )),
            events,
            ..Default::default()
        };

        let mut effects = Vec::new();
        let mut output = ctx.run_pass(input, |ctx| {
            effects = new_issue_dialog(ctx, model);
        });
        output.textures_delta.clear();
        effects
    }

    fn new_issue_window_rect(ctx: &egui::Context) -> egui::Rect {
        ctx.memory(|memory| memory.area_rect(egui::Id::unique("new_issue_window")))
            .expect("окно новой задачи нарисовано")
    }

    fn new_issue_model() -> BoardModel {
        let mut model = BoardModel::new(Config::default());
        model.open_new_issue();
        model
    }

    fn pointer_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// Тянет указатель: нажатие и движение — разными кадрами.
    fn drag_new_issue(
        ctx: &egui::Context,
        model: &mut BoardModel,
        from: egui::Pos2,
        to: egui::Pos2,
    ) {
        run_new_issue_pass(ctx, model, vec![egui::Event::PointerMoved(from)]);
        run_new_issue_pass(ctx, model, vec![pointer_button(from, true)]);
        for pos in [from.lerp(to, 0.5), to] {
            run_new_issue_pass(ctx, model, vec![egui::Event::PointerMoved(pos)]);
        }
        run_new_issue_pass(ctx, model, vec![pointer_button(to, false)]);
        run_new_issue_pass(ctx, model, Vec::new());
    }

    /// Окно создания новой задачи перетаскивается за заголовок. С `anchor`
    /// оно стояло бы на месте, и длинную задачу нельзя было бы отодвинуть.
    #[test]
    fn new_issue_window_moves_when_dragged_by_title() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut model = new_issue_model();

        run_new_issue_pass(&ctx, &mut model, Vec::new());
        let before = new_issue_window_rect(&ctx);
        let grip = egui::pos2(before.center().x, before.top() + 10.0);

        drag_new_issue(&ctx, &mut model, grip, grip + egui::vec2(55.0, 35.0));

        let after = new_issue_window_rect(&ctx);
        assert!(
            (after.left() - before.left() - 55.0).abs() < 6.0
                && (after.top() - before.top() - 35.0).abs() < 6.0,
            "окно не перетащилось: было {before:?}, стало {after:?}"
        );
    }

    /// Окно растягивают за угол, чтобы влезло длинное описание.
    #[test]
    fn new_issue_window_resizes_from_the_corner() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut model = new_issue_model();

        run_new_issue_pass(&ctx, &mut model, Vec::new());
        let before = new_issue_window_rect(&ctx);
        let grip = before.right_bottom() - egui::vec2(2.0, 2.0);

        drag_new_issue(&ctx, &mut model, grip, grip + egui::vec2(90.0, 70.0));

        let after = new_issue_window_rect(&ctx);
        assert!(
            after.width() > before.width() + 20.0 && after.height() > before.height() + 20.0,
            "окно не растянулось: было {before:?}, стало {after:?}"
        );
    }

    #[test]
    fn maximized_and_tiny_windows_are_not_saved() {
        let full = egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1920.0, 1080.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(8.0, 31.0),
                egui::vec2(1904.0, 1041.0),
            )),
            maximized: Some(true),
            ..Default::default()
        };
        assert_eq!(geometry_of(&full), None, "развёрнутое окно не запоминаем");

        let tiny = egui::ViewportInfo {
            outer_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(120.0, 90.0),
            )),
            inner_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(112.0, 60.0),
            )),
            ..Default::default()
        };
        assert_eq!(geometry_of(&tiny), None, "свёрнутое окно не запоминаем");

        let unknown = egui::ViewportInfo::default();
        assert_eq!(geometry_of(&unknown), None);
    }
}
