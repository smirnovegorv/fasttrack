//! Окно приложения: состояние, раскладка панелей, обработка событий.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use eframe::egui::{self, Align, Frame, Layout, Margin, RichText};
use ft_api::OrgKind;
use ft_core::{Attachment, Board, Comment, Issue, IssueKey, User};
use ft_images::DecodedImage;

use crate::board_view::{self, BoardAction};
use crate::config::{self, Config, SavedOrganization};
use crate::issue_panel::{self, PanelAction};
use crate::theme::*;
use crate::widgets::avatar;
use crate::worker::{Command, Event, Worker};

/// Запрос по умолчанию: задачи выбранной доски.
///
/// Поле `Boards` во множественном числе — единственный способ отобрать задачи
/// доски на стороне Трекера. `Resolution: empty()` для этого не годится:
/// он возвращает задачи всей организации, включая чужие доски.
fn board_query(board_id: u64) -> String {
    format!("Boards: {board_id}")
}

/// Открытая задача в панели.
///
/// Поля приходят по мере загрузки: сначала карточка с доски (она уже есть),
/// затем полная задача, затем комментарии и вложения. Так панель появляется
/// мгновенно, а не через три запроса.
pub struct OpenIssue {
    pub key: IssueKey,
    pub issue: Option<Issue>,
    /// Пришла ли полная задача: у карточки с доски нет описания.
    pub full: bool,
    /// Идёт проверка изменений в фоне: задачу могли поправить другие.
    pub validating: bool,
    pub comments: Option<Vec<Comment>>,
    pub attachments: Option<Vec<Attachment>>,
    pub title_editing: bool,
    pub title_draft: String,
}

impl OpenIssue {
    fn new(key: IssueKey, preview: Option<Issue>) -> Self {
        Self {
            key,
            issue: preview,
            full: false,
            validating: true,
            comments: None,
            attachments: None,
            title_editing: false,
            title_draft: String::new(),
        }
    }

    fn loaded(&mut self, issue: Issue) {
        self.issue = Some(issue);
        self.full = true;
    }
}

enum Status {
    Loading,
    Ready,
    Failed(String),
}

pub struct FastTrackerApp {
    config: Config,
    config_path: Option<PathBuf>,
    worker: Option<Worker>,
    status: Status,
    myself: Option<User>,
    boards: Vec<Board>,
    board: Option<Board>,
    issues: Vec<Issue>,
    selected: Option<IssueKey>,
    open: Option<OpenIssue>,
    covers: HashMap<String, egui::TextureHandle>,
    requested_covers: HashSet<String>,
    query: String,
    new_org_id: String,
    new_org_title: String,
}

impl FastTrackerApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config_path = Config::default_path();
        let config = config_path.as_deref().map(Config::load).unwrap_or_default();

        let mut app = Self {
            config,
            config_path,
            worker: None,
            status: Status::Ready,
            myself: None,
            boards: Vec::new(),
            board: None,
            issues: Vec::new(),
            selected: None,
            open: None,
            covers: HashMap::new(),
            requested_covers: HashSet::new(),
            query: String::new(),
            new_org_id: String::new(),
            new_org_title: String::new(),
        };

        app.start_worker(&cc.egui_ctx);
        app
    }

    fn start_worker(&mut self, ctx: &egui::Context) {
        let (Some(token), Some(organization)) =
            (config::load_token(), self.config.selected().cloned())
        else {
            return;
        };

        let cache_dir = Config::cache_dir().unwrap_or_else(|| PathBuf::from("cache"));
        let worker = Worker::spawn(
            token,
            self.config.write_queues.clone(),
            cache_dir,
            ctx.clone(),
        );
        worker.send(Command::SwitchOrganization(organization));

        // Если доска известна из настроек, открываем её сразу: список досок
        // придёт параллельно и только уточнит название.
        if let (Some(board_id), Some(name)) = (self.config.board, self.config.board_name.clone()) {
            self.query = board_query(board_id);
            self.status = Status::Loading;
            worker.send(Command::LoadBoard {
                board_id,
                name,
                query: self.query.clone(),
            });
        }

        worker.send(Command::LoadBoards);

        self.worker = Some(worker);
        self.status = Status::Loading;
    }

    fn poll_events(&mut self, ctx: &egui::Context) {
        let mut events = Vec::new();
        if let Some(worker) = &self.worker {
            while let Some(event) = worker.try_recv() {
                events.push(event);
            }
        }

        for event in events {
            match event {
                Event::Myself(user) => self.myself = Some(*user),
                Event::Boards(boards) => {
                    self.boards = boards;
                    self.pick_board();
                }
                Event::Board { board, issues } => {
                    self.board = Some(board);
                    self.issues = issues;
                    self.status = Status::Ready;
                    self.request_covers();
                    self.prefetch_issues();
                }
                Event::BoardRefreshed { issues } => {
                    // Колонки и открытая задача остаются на месте: меняется
                    // только список карточек.
                    self.issues = issues;
                    self.request_covers();
                }
                Event::IssueOpened { issue, cached } => self.apply_issue(*issue, cached),
                Event::IssueExtras {
                    key,
                    comments,
                    attachments,
                    cached,
                } => {
                    if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                        open.comments = Some(comments);
                        open.attachments = Some(attachments);
                        if !cached {
                            open.validating = false;
                        }
                    }
                }
                Event::Cover { key, image } => {
                    let texture = ctx.load_texture(
                        &key,
                        to_color_image(&image),
                        egui::TextureOptions::LINEAR,
                    );
                    self.covers.insert(key, texture);
                }
                Event::Failed(message) => {
                    self.status = Status::Failed(message);
                    // Проверка изменений закончилась неудачей: индикатор
                    // «обновляю» больше не врёт.
                    if let Some(open) = self.open.as_mut() {
                        open.validating = false;
                    }
                }
            }
        }
    }

    /// Обновляет открытую задачу и её карточку на доске.
    fn apply_issue(&mut self, issue: Issue, cached: bool) {
        let key = issue.key.clone();

        if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
            open.loaded(issue.clone());
            open.validating = cached;
        }

        if let Some(card) = self.issues.iter_mut().find(|card| card.key == key) {
            *card = issue;
        }
    }

    /// Просит подтянуть тексты карточек заранее: тогда первый клик по ним
    /// открывает описание сразу, без ожидания сети.
    fn prefetch_issues(&mut self) {
        let keys: Vec<IssueKey> = self.issues.iter().map(|issue| issue.key.clone()).collect();

        if keys.is_empty() {
            return;
        }

        if let Some(worker) = &self.worker {
            worker.send(Command::Prefetch { keys });
        }
    }

    fn pick_board(&mut self) {
        let wanted = self.config.board;
        let board = wanted
            .and_then(|id| self.boards.iter().find(|board| board.id == id).cloned())
            .or_else(|| self.boards.first().cloned());

        let Some(board) = board else {
            self.status = Status::Failed("В организации нет досок".to_owned());
            return;
        };

        // Доска уже загружена (стартовали сразу с сохранённой) — уточняем
        // название и не тратим на неё второй запрос.
        if self
            .board
            .as_ref()
            .is_some_and(|current| current.id == board.id)
        {
            if let Some(current) = self.board.as_mut() {
                current.name.clone_from(&board.name);
            }
            self.config.board = Some(board.id);
            self.config.board_name = Some(board.name);
            self.save_config();
            return;
        }

        self.config.board = Some(board.id);
        self.config.board_name = Some(board.name.clone());
        self.save_config();
        self.query = board_query(board.id);
        self.load_board(board.id, board.name);
    }

    fn load_board(&mut self, board_id: u64, name: String) {
        self.status = Status::Loading;
        self.issues.clear();
        self.open = None;
        self.selected = None;

        let command = Command::LoadBoard {
            board_id,
            name,
            query: self.query.clone(),
        };
        if let Some(worker) = &self.worker {
            worker.send(command);
        }
    }

    fn request_covers(&mut self) {
        let Some(organization) = self.config.selected.clone() else {
            return;
        };

        let mut pending = Vec::new();
        for issue in &self.issues {
            let Some(cover) = &issue.cover else { continue };
            let Some(url) = cover.preview_url() else {
                continue;
            };
            let key = cover.cache_key(&organization);
            if !self.requested_covers.contains(&key) {
                pending.push((key, url.to_owned()));
            }
        }

        for (key, url) in pending {
            self.requested_covers.insert(key.clone());
            if let Some(worker) = &self.worker {
                worker.send(Command::LoadCover { key, url });
            }
        }
    }

    fn open_issue(&mut self, key: IssueKey) {
        // Карточка с доски уже содержит заголовок, статус и исполнителя,
        // поэтому панель открывается сразу, без ожидания сети.
        let preview = self.issues.iter().find(|issue| issue.key == key).cloned();

        self.selected = Some(key.clone());
        self.open = Some(OpenIssue::new(key.clone(), preview));

        if let Some(worker) = &self.worker {
            worker.send(Command::LoadIssue { key });
        }
    }

    fn switch_organization(&mut self, organization: SavedOrganization) {
        self.config.select(organization.id.clone());
        self.save_config();

        self.boards.clear();
        self.board = None;
        self.issues.clear();
        self.open = None;
        self.selected = None;
        self.covers.clear();
        self.requested_covers.clear();
        self.status = Status::Loading;

        if let Some(worker) = &self.worker {
            worker.send(Command::SwitchOrganization(organization));
            worker.send(Command::LoadBoards);
        }
    }

    fn save_config(&self) {
        if let Some(path) = &self.config_path {
            let _ = self.config.save(path);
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

                    let organizations = self.config.organizations.clone();
                    let current = self.config.selected().map_or_else(
                        || "выберите организацию".to_owned(),
                        |org| org.title.clone(),
                    );

                    let mut chosen = None;
                    egui::ComboBox::from_id_salt("organization")
                        .selected_text(RichText::new(current).font(regular(12.5)))
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            for organization in &organizations {
                                let selected = self.config.selected.as_deref()
                                    == Some(organization.id.as_str());
                                if ui.selectable_label(selected, &organization.title).clicked() {
                                    chosen = Some(organization.clone());
                                }
                            }
                        });
                    if let Some(organization) = chosen {
                        self.switch_organization(organization);
                    }

                    let boards = self.boards.clone();
                    let board_title = self
                        .board
                        .as_ref()
                        .map_or_else(|| "доска".to_owned(), |board| board.name.clone());

                    let mut board_pick = None;
                    egui::ComboBox::from_id_salt("board")
                        .selected_text(RichText::new(board_title).font(regular(12.5)))
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for board in &boards {
                                let selected =
                                    self.board.as_ref().is_some_and(|b| b.id == board.id);
                                if ui.selectable_label(selected, &board.name).clicked() {
                                    board_pick = Some((board.id, board.name.clone()));
                                }
                            }
                        });
                    if let Some((id, name)) = board_pick {
                        self.config.board = Some(id);
                        self.config.board_name = Some(name.clone());
                        self.save_config();
                        self.query = board_query(id);
                        self.load_board(id, name);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(user) = &self.myself {
                            avatar(ui, user, 26.0);
                            ui.label(RichText::new(&user.display).font(regular(12.5)).color(TEXT));
                        }
                    });
                });

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Запрос").font(regular(12.0)).color(MUTED));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .desired_width(420.0)
                            .font(regular(12.5)),
                    );

                    let mut reload = false;
                    if ui.button("Показать").clicked() {
                        reload = true;
                    }
                    if let Some(board) = &self.board {
                        if reload {
                            self.load_board(board.id, board.name.clone());
                        }
                    }
                });
            });
    }

    fn details_panel(&mut self, ui: &mut egui::Ui) {
        if self.open.is_none() {
            return;
        }

        let response = egui::Panel::right("issue_panel")
            .exact_size(470.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.fill(PANEL).inner_margin(Margin::same(0)))
            .show(ui, |ui| {
                self.open
                    .as_mut()
                    .and_then(|open| issue_panel::show(ui, open))
            });

        match response.inner {
            Some(PanelAction::Close) => {
                self.open = None;
                self.selected = None;
            }
            Some(PanelAction::SaveTitle(summary)) => {
                let Some(open) = self.open.as_mut() else {
                    return;
                };
                open.title_editing = false;
                open.title_draft.clear();

                if let Some(worker) = &self.worker {
                    worker.send(Command::SetSummary {
                        key: open.key.clone(),
                        summary,
                    });
                }
            }
            None => {}
        }
    }

    fn board_area(&mut self, ui: &mut egui::Ui) {
        if matches!(self.status, Status::Loading) && self.issues.is_empty() {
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

        let Some(board) = self.board.clone() else {
            ui.label(
                RichText::new("Доска не выбрана")
                    .font(regular(13.0))
                    .color(MUTED),
            );
            return;
        };

        let organization = self.config.selected.clone().unwrap_or_default();
        let height = ui.available_height();
        let action = board_view::show(
            ui,
            &board,
            &self.issues,
            &self.covers,
            &organization,
            self.selected.as_ref(),
            height,
        );

        if let Some(BoardAction::Select(key)) = action {
            self.open_issue(key);
        }
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("bottom_bar")
            .frame(Frame::NONE.fill(BG).inner_margin(Margin::symmetric(16, 6)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let text = match &self.status {
                        Status::Loading => "Загрузка…".to_owned(),
                        Status::Ready => format!("Задач на доске: {}", self.issues.len()),
                        Status::Failed(message) => format!("Ошибка: {message}"),
                    };
                    ui.label(RichText::new(text).font(regular(11.5)).color(MUTED));

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let writes = if self.config.write_queues.is_empty() {
                            "только чтение".to_owned()
                        } else {
                            format!("запись: {}", self.config.write_queues.join(", "))
                        };
                        ui.label(RichText::new(writes).font(mono(10.5)).color(MUTED));

                        if let Some(board) = &self.board {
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
                    ui.label(
                        RichText::new(
                            "Задайте переменную окружения FASTTRACKER_TOKEN или положите токен \
                             в файл token в каталоге настроек приложения.",
                        )
                        .font(regular(13.0))
                        .color(TEXT),
                    );
                    if let Some(path) = Config::default_path() {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!("Каталог настроек: {}", path.display()))
                                .font(mono(11.0))
                                .color(MUTED),
                        );
                    }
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

        self.config
            .add_organization(SavedOrganization::new(id.clone(), kind, title));
        self.config.select(id);
        self.save_config();

        self.new_org_id.clear();
        self.new_org_title.clear();
        self.start_worker(ctx);
    }
}

impl eframe::App for FastTrackerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.worker.is_none() {
            self.no_credentials_screen(ui);
            return;
        }

        self.poll_events(ui.ctx());
        self.top_bar(ui);
        self.details_panel(ui);
        self.bottom_bar(ui);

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
