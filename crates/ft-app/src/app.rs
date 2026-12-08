//! Окно приложения: отрисовка и связь модели с фоновым потоком.
//!
//! Здесь только egui: раскладка, виджеты, текстуры. Правила поведения живут
//! в [`BoardModel`] и проверяются тестами без окна.

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, Align, Frame, Layout, Margin, RichText};
use ft_api::OrgKind;
use ft_images::DecodedImage;

use crate::board_view::{self, BoardAction};
use crate::config::{self, Config, SavedOrganization};
use crate::issue_panel::{self, PanelAction};
use crate::login::LoginFlow;
use crate::model::{BoardModel, Effect, Status};
use crate::theme::*;
use crate::widgets::avatar;
use crate::worker::{Event, Worker};

pub struct FastTrackerApp {
    model: BoardModel,
    config_path: Option<PathBuf>,
    worker: Option<Worker>,
    /// Текстуры обложек: принадлежат отрисовке, поэтому живут здесь, а не в
    /// модели.
    images: HashMap<String, egui::TextureHandle>,
    /// Ширина колонок, изменённая пользователем.
    widths: HashMap<String, f32>,
    /// Высота самой длинной колонки: по ней выравниваются остальные.
    board_height: f32,
    new_org_id: String,
    new_org_title: String,
    /// Идущий вход через Яндекс: пока он не закончился, окно показывает
    /// ожидание.
    login: Option<LoginFlow>,
    /// Чем закончился прошлый вход.
    login_error: Option<String>,
    /// Идентификатор OAuth-приложения, если он ещё не сохранён.
    client_id_draft: String,
    /// Токен, вставленный со страницы Яндекса.
    token_draft: String,
}

impl FastTrackerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config_path = Config::default_path();
        let config = config_path.as_deref().map(Config::load).unwrap_or_default();

        let mut app = Self {
            model: BoardModel::new(config),
            config_path,
            worker: None,
            images: HashMap::new(),
            widths: HashMap::new(),
            board_height: 0.0,
            new_org_id: String::new(),
            new_org_title: String::new(),
            login: None,
            login_error: None,
            client_id_draft: String::new(),
            token_draft: String::new(),
        };

        app.start_worker(&cc.egui_ctx);
        app
    }

    fn start_worker(&mut self, ctx: &egui::Context) {
        let Some(token) = config::load_token() else {
            return;
        };

        let cache_dir = Config::cache_dir().unwrap_or_else(|| PathBuf::from("cache"));
        let worker = Worker::spawn(
            token,
            self.model.config().write_queues.clone(),
            cache_dir,
            ctx.clone(),
        );

        let effects = self.model.startup();
        self.worker = Some(worker);
        self.apply(effects);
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

    fn persist(&mut self) {
        let Some(path) = &self.config_path else {
            return;
        };
        let _ = self.model.config().save(path);
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(worker) = &self.worker {
            while let Some(event) = worker.try_recv() {
                events.push(event);
            }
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
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("top_bar")
            .frame(
                Frame::NONE
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("FastTracker").font(bold(16.0)).color(TEXT));

                    let organizations = self.model.config().organizations.clone();
                    let current = self.model.config().selected().map_or_else(
                        || "выберите организацию".to_owned(),
                        |org| org.title.clone(),
                    );

                    let mut chosen = None;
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
                        });
                    if let Some(organization) = chosen {
                        let effects = self.model.switch_organization(organization);
                        self.images.clear();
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

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(user) = &self.model.myself {
                            avatar(ui, user, 26.0);
                            ui.label(RichText::new(&user.display).font(regular(12.5)).color(TEXT));
                        }
                        // Выход нужен, чтобы сменить учётную запись или
                        // исправить неверный токен.
                        if ui
                            .button(RichText::new("Выйти").font(regular(11.5)))
                            .on_hover_text("Забыть токен и вернуться к экрану входа")
                            .clicked()
                        {
                            self.logout(ui.ctx());
                        }
                    });
                });

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Запрос").font(regular(12.0)).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.model.query)
                            .desired_width(420.0)
                            .font(regular(12.5)),
                    );

                    if ui.button("Показать").clicked() {
                        let effects = self.model.reload();
                        self.apply(effects);
                    }

                    let can_write = self.model.board_is_writable();
                    let new_issue =
                        egui::Button::new(RichText::new("+ Задача").font(regular(12.5)));
                    if ui
                        .add_enabled(can_write, new_issue)
                        .on_disabled_hover_text("В этой доске запись не разрешена")
                        .clicked()
                    {
                        self.model.open_new_issue();
                    }

                    if !can_write {
                        ui.label(
                            RichText::new("только чтение")
                                .font(regular(11.0))
                                .color(MUTED),
                        );
                    }
                });
            });
    }

    fn details_panel(&mut self, ui: &mut egui::Ui) {
        if self.model.open.is_none() {
            return;
        }

        // Поля берём по отдельности: панели нужен доступ и к открытой задаче,
        // и к текстурам картинок одновременно.
        let Self { model, images, .. } = self;
        let response = egui::Panel::right("issue_panel")
            // Ширину можно менять, потянув за левый край.
            .resizable(true)
            .default_size(470.0)
            .size_range(340.0..=900.0)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(PANEL).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                let dictionaries = &model.dictionaries;
                model
                    .open
                    .as_mut()
                    .and_then(|open| issue_panel::show(ui, open, images, dictionaries))
            });

        match response.inner {
            Some(PanelAction::Close) => self.model.close_issue(),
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
        if !self.model.form.visible {
            return;
        }

        let mut keep_open = true;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new("Новая задача")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut keep_open)
            .show(ctx, |ui| {
                ui.set_width(520.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Очередь").font(regular(12.0)).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.model.form.queue)
                            .desired_width(160.0)
                            .hint_text("ARCHGAN"),
                    );
                });
                ui.add_space(6.0);

                ui.label(RichText::new("Заголовок").font(regular(12.0)).color(MUTED));
                ui.add(
                    egui::TextEdit::singleline(&mut self.model.form.summary)
                        .desired_width(ui.available_width())
                        .hint_text("Коротко о задаче"),
                );
                ui.add_space(6.0);

                ui.label(RichText::new("Описание").font(regular(12.0)).color(MUTED));
                ui.add(
                    egui::TextEdit::multiline(&mut self.model.form.description)
                        .desired_rows(7)
                        .desired_width(ui.available_width())
                        .hint_text("Разметка Markdown, как в веб-клиенте"),
                );

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ready = !self.model.form.summary.trim().is_empty();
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

        if !keep_open || cancel {
            self.model.close_new_issue();
        }
        if submit {
            let effects = self.model.submit_new_issue();
            self.apply(effects);
        }
    }

    fn board_area(&mut self, ui: &mut egui::Ui) {
        if matches!(self.model.status, Status::Loading) && self.model.issues.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Загружаю доску…")
                        .font(regular(13.0))
                        .color(MUTED),
                );
            });
            return;
        }

        let Some(board) = self.model.board.clone() else {
            ui.label(
                RichText::new("Доска не выбрана")
                    .font(regular(13.0))
                    .color(MUTED),
            );
            return;
        };

        let organization = self.model.organization().unwrap_or_default().to_owned();
        let action = board_view::show(
            ui,
            &board,
            &self.model.issues,
            &self.images,
            &organization,
            self.model.selected.as_ref(),
            &mut self.widths,
            &mut self.board_height,
        );

        match action {
            Some(BoardAction::Select(key)) => {
                let effects = self.model.open_issue(key);
                self.apply(effects);
            }
            Some(BoardAction::Move { key, status_key }) => {
                let effects = self.model.move_issue_to_status(&key, &status_key);
                self.apply(effects);
            }
            Some(BoardAction::Deselect) => self.model.close_issue(),
            None => {}
        }
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("bottom_bar")
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(16, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Сообщение о результате действия важнее счётчика.
                    let text = match (&self.model.notice, &self.model.status) {
                        (Some(notice), _) => notice.clone(),
                        (None, Status::Loading) => "Загрузка…".to_owned(),
                        (None, Status::Ready) => {
                            format!("Задач на доске: {}", self.model.issues.len())
                        }
                        (None, Status::Failed(message)) => format!("Ошибка: {message}"),
                    };
                    ui.label(RichText::new(text).font(regular(11.5)).color(MUTED));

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
                        let writes = match self.model.config().write_queues.as_slice() {
                            [] => "только чтение".to_owned(),
                            queues => format!("запись: {}", queues.join(", ")),
                        };
                        ui.label(RichText::new(writes).font(mono(10.5)).color(MUTED));

                        if let Some(board) = &self.model.board {
                            ui.label(
                                RichText::new(format!("доска {}", board.id))
                                    .font(mono(10.5))
                                    .color(MUTED),
                            );
                        }
                    });
                });
            });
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
                        self.login_error =
                            Some(format!("Вход выполнен, но токен не сохранён: {error}"));
                    }
                }
                ctx.request_repaint();
            }
            Some(Err(message)) => {
                self.login = None;
                self.login_error = Some(message);
                ctx.request_repaint();
            }
        }
    }

    fn no_credentials_screen(&mut self, ui: &mut egui::Ui) {
        let has_token = config::load_token().is_some();

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::same(32)))
            .show(ui, |ui| {
                if !has_token {
                    ui.label(
                        RichText::new("Нужен доступ к Трекеру")
                            .font(bold(20.0))
                            .color(TEXT),
                    );
                    ui.add_space(8.0);

                    self.login_block(ui);
                    return;
                }

                ui.label(
                    RichText::new("Добавьте организацию")
                        .font(bold(20.0))
                        .color(TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Идентификатор вида bpf… у организации Yandex Cloud, число — у Яндекс 360. \
                         Вид определяется по форме идентификатора.",
                    )
                    .font(regular(12.5))
                    .color(MUTED),
                );
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Идентификатор").font(regular(13.0)));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_org_id)
                            .desired_width(320.0)
                            .hint_text("7730273 или bpf…"),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Название").font(regular(13.0)));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_org_title)
                            .desired_width(320.0)
                            .hint_text("как показывать в списке"),
                    );
                });

                ui.add_space(12.0);
                let ready = !self.new_org_id.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new("Сохранить и открыть"))
                    .clicked()
                {
                    self.save_new_organization(ui.ctx());
                }
            });
    }

    /// Вход через браузер: кнопка, ожидание, отмена.
    fn login_block(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = &self.login_error {
            ui.label(RichText::new(error).font(regular(13.0)).color(DANGER));
            ui.add_space(8.0);
        }

        if self.login.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Ждём подтверждения в браузере…")
                        .font(regular(13.0))
                        .color(TEXT),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Откроется страница Яндекса. Разрешите доступ, и окно откроется само.",
                )
                .font(regular(12.0))
                .color(MUTED),
            );
            ui.add_space(10.0);
            let cancel = ui.button("Отмена");
            if cancel.clicked() {
                if let Some(flow) = &self.login {
                    flow.cancel();
                }
                self.login = None;
            }
            return;
        }

        ui.label(
            RichText::new(
                "Войдите через Яндекс — приложение откроет браузер и получит токен доступа \
                 к Трекеру. Пароль приложению не передаётся.",
            )
            .font(regular(13.0))
            .color(TEXT),
        );
        ui.add_space(12.0);

        let saved_client = self.model.config().oauth_client_id();
        if saved_client.is_none() {
            ui.label(
                RichText::new("Идентификатор OAuth-приложения")
                    .font(regular(12.0))
                    .color(MUTED),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.client_id_draft)
                    .desired_width(320.0)
                    .hint_text("например, 1a2b3c4d5e6f7g8h"),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Приложение регистрируется на oauth.yandex.ru: адрес возврата \
                     http://127.0.0.1:21332/callback, доступ — Яндекс.Трекер.",
                )
                .font(regular(11.5))
                .color(MUTED),
            );
            ui.add_space(10.0);
        }

        let typed = self.client_id_draft.trim().to_owned();
        let ready = saved_client.is_some() || !typed.is_empty();

        // Адрес возврата виден целиком: его сверяют с настройками приложения.
        let redirect = self
            .model
            .config()
            .oauth_redirect()
            .unwrap_or_else(|| config::DEFAULT_REDIRECT.to_owned());
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Адрес возврата:")
                    .font(regular(11.5))
                    .color(MUTED),
            );
            ui.label(RichText::new(&redirect).font(mono(11.5)).color(TEXT));
            if ui.small_button("Скопировать").clicked() {
                ui.ctx().copy_text(redirect.clone());
            }
        });
        ui.add_space(10.0);

        if ui
            .add_enabled(ready, egui::Button::new("Войти через Яндекс"))
            .clicked()
        {
            let client_id = saved_client.unwrap_or_else(|| typed.clone());
            if self.model.config().oauth_client_id().is_none() {
                self.model.config_mut().oauth_client_id = Some(client_id.clone());
                self.persist();
            }
            self.login_error = None;
            // Адрес открывает egui: он передаёт его системе целиком, не
            // разбирая `&` как разделитель команд, — через `cmd start`
            // параметры запроса терялись.
            let context = ui.ctx().clone();
            let redirect = self.model.config().oauth_redirect();
            self.login = Some(LoginFlow::start(client_id, redirect, move |url: &str| {
                context.open_url(egui::OpenUrl::new_tab(url.to_owned()));
            }));
        }

        ui.add_space(20.0);
        ui.label(
            RichText::new(
                "Если у вашего OAuth-приложения нельзя указать локальный адрес возврата, \
                 возьмите токен со страницы Яндекса:",
            )
            .font(regular(12.0))
            .color(MUTED),
        );
        ui.add_space(6.0);

        if ui.button("Открыть страницу с токеном").clicked() {
            let client_id = self
                .model
                .config()
                .oauth_client_id()
                .unwrap_or_else(|| typed.clone());
            if !client_id.is_empty() {
                let url = ft_api::auth::token_page_url(&client_id);
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.token_draft)
                    .desired_width(320.0)
                    .password(true)
                    .hint_text("вставьте токен"),
            );
            let ready = !self.token_draft.trim().is_empty();
            if ui.add_enabled(ready, egui::Button::new("Войти")).clicked() {
                self.accept_token(ui.ctx());
            }
        });

        ui.add_space(16.0);
        ui.label(
            RichText::new(
                "Можно и вовсе без входа: задайте переменную окружения FASTTRACKER_TOKEN \
                 или положите токен в файл token в каталоге настроек приложения.",
            )
            .font(regular(11.5))
            .color(MUTED),
        );
    }

    /// Забывает токен и возвращает экран входа.
    fn logout(&mut self, ctx: &egui::Context) {
        let _ = config::clear_token();
        self.worker = None;
        self.images.clear();
        self.model = BoardModel::new(self.model.config().clone());
        self.login_error = None;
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

        let effects = self
            .model
            .add_organization(SavedOrganization::new(id, kind, title));
        self.apply(effects);

        self.new_org_id.clear();
        self.new_org_title.clear();
        self.start_worker(ctx);
    }
}

impl eframe::App for FastTrackerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.worker.is_none() {
            self.poll_login(ui.ctx());
            self.no_credentials_screen(ui);
            return;
        }

        self.poll_events(ui.ctx());
        self.top_bar(ui);
        self.details_panel(ui);
        self.bottom_bar(ui);
        self.new_issue_window(ui.ctx());

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(16, 12)))
            .show(ui, |ui| self.board_area(ui));
    }
}

fn to_color_image(image: &DecodedImage) -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(
        [image.width as usize, image.height as usize],
        &image.rgba,
    )
}
