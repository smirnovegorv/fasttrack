//! Состояние приложения и правила его изменения.
//!
//! Здесь нет egui: только данные и переходы между состояниями. Всё внешнее
//! выражается эффектами — командами фоновому потоку и просьбой сохранить
//! настройки. Благодаря этому поведение доски проверяется тестами без окна
//! и без сети.

use ft_core::{Attachment, Board, Comment, EntityRef, Issue, IssueKey, User};

use crate::config::{Config, SavedOrganization};
use crate::worker::{Command, Event};

/// Команда снаружи, которую нужно выполнить после изменения состояния.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Отправить команду фоновому потоку.
    Worker(Command),
    /// Сохранить настройки: изменился выбор организации или доски.
    Persist,
}

/// Что сейчас происходит с доской.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    Ready,
    Failed(String),
}

/// Открытая задача в панели.
///
/// Поля приходят по мере загрузки: сначала карточка с доски (она уже есть),
/// затем полная задача, затем комментарии и вложения.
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

impl std::fmt::Debug for OpenIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenIssue")
            .field("key", &self.key)
            .field("full", &self.full)
            .field("validating", &self.validating)
            .finish_non_exhaustive()
    }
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

/// Состояние окна целиком.
pub struct BoardModel {
    config: Config,
    pub myself: Option<User>,
    pub boards: Vec<Board>,
    pub board: Option<Board>,
    pub issues: Vec<Issue>,
    pub status: Status,
    pub selected: Option<IssueKey>,
    pub open: Option<OpenIssue>,
    pub query: String,
    /// Какие обложки уже запрошены: повторно не просим.
    requested_images: std::collections::HashSet<String>,
    /// Перемещения, которые сервер ещё не подтвердил: помним прежний статус,
    /// чтобы вернуть карточку на место при отказе.
    pending_moves: std::collections::HashMap<IssueKey, EntityRef>,
}

impl BoardModel {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            myself: None,
            boards: Vec::new(),
            board: None,
            issues: Vec::new(),
            status: Status::Loading,
            selected: None,
            open: None,
            query: String::new(),
            requested_images: std::collections::HashSet::new(),
            pending_moves: std::collections::HashMap::new(),
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn organization(&self) -> Option<&str> {
        self.config.selected.as_deref()
    }

    /// Первые команды после запуска.
    ///
    /// Доска открывается сразу по номеру из настроек, не дожидаясь списка
    /// досок: список приходит параллельно и только уточняет название.
    pub fn startup(&mut self) -> Vec<Effect> {
        let Some(organization) = self.config.selected().cloned() else {
            return Vec::new();
        };

        let mut effects = vec![Effect::Worker(Command::SwitchOrganization(organization))];

        if let (Some(board_id), Some(name)) = (self.config.board, self.config.board_name.clone()) {
            self.query = Self::default_query(board_id);
            effects.push(Effect::Worker(Command::LoadBoard {
                board_id,
                name,
                query: self.query.clone(),
            }));
        }

        effects.push(Effect::Worker(Command::LoadBoards));
        effects
    }

    /// Добавляет организацию и делает её текущей.
    pub fn add_organization(&mut self, organization: SavedOrganization) -> Vec<Effect> {
        self.config.add_organization(organization.clone());
        self.config.select(organization.id);
        vec![Effect::Persist]
    }

    /// Запрос по умолчанию для доски.
    pub fn default_query(board_id: u64) -> String {
        format!("Boards: {board_id}")
    }

    /// Реакция на событие фонового потока.
    pub fn on_event(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Myself(user) => {
                self.myself = Some(*user);
                Vec::new()
            }
            Event::Boards(boards) => {
                self.boards = boards;
                self.pick_board()
            }
            Event::Board { board, issues } => {
                let changed = self.board.as_ref().map(|known| known.id) != Some(board.id);
                self.board = Some(board);
                self.issues = issues;
                self.status = Status::Ready;

                // При переходе на другую доску открытая задача к ней не
                // относится. При перезагрузке той же доски панель остаётся.
                if changed {
                    self.open = None;
                    self.selected = None;
                }

                let mut effects = self.cover_effects();
                effects.push(Effect::Worker(Command::Prefetch {
                    keys: self.issues.iter().map(|issue| issue.key.clone()).collect(),
                }));
                effects
            }
            Event::BoardRefreshed { issues } => {
                // Колонки, открытая задача и прокрутка не трогаются.
                self.issues = issues;
                self.cover_effects()
            }
            Event::IssueOpened { issue, cached } => {
                self.apply_issue(*issue, cached);
                self.inline_image_effects()
            }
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
                self.inline_image_effects()
            }
            Event::Cover { .. } => Vec::new(),
            Event::IssueMoved { key } => {
                self.pending_moves.remove(&key);
                Vec::new()
            }
            Event::MoveFailed { key, message } => {
                // Возвращаем карточку туда, откуда её взяли.
                if let Some(previous) = self.pending_moves.remove(&key) {
                    self.set_status(&key, previous);
                }
                self.status = Status::Failed(message);
                Vec::new()
            }
            Event::Failed(message) => {
                self.status = Status::Failed(message);
                // Проверка изменений закончилась неудачей: индикатор больше
                // не врёт.
                if let Some(open) = self.open.as_mut() {
                    open.validating = false;
                }
                Vec::new()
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

    /// Выбирает доску после получения их списка.
    fn pick_board(&mut self) -> Vec<Effect> {
        let wanted = self.config.board;
        let board = wanted
            .and_then(|id| self.boards.iter().find(|board| board.id == id).cloned())
            .or_else(|| self.boards.first().cloned());

        let Some(board) = board else {
            self.status = Status::Failed("В организации нет досок".to_owned());
            return Vec::new();
        };

        let before = (self.config.board, self.config.board_name.clone());
        self.config.board = Some(board.id);
        self.config.board_name = Some(board.name.clone());

        let mut effects = if self
            .board
            .as_ref()
            .is_some_and(|current| current.id == board.id)
        {
            // Доска уже загружена (стартовали сразу с сохранённой): уточняем
            // только название, второй запрос не нужен.
            if let Some(current) = self.board.as_mut() {
                current.name.clone_from(&board.name);
            }
            Vec::new()
        } else {
            self.query = Self::default_query(board.id);
            self.load_board(board.id, board.name)
        };

        // Настройки сохраняем, только если выбор действительно изменился.
        if before != (self.config.board, self.config.board_name.clone()) {
            effects.push(Effect::Persist);
        }
        effects
    }

    /// Загружает доску: команда на сеть плюс пометка о начале загрузки.
    fn load_board(&mut self, board_id: u64, name: String) -> Vec<Effect> {
        self.status = Status::Loading;
        vec![Effect::Worker(Command::LoadBoard {
            board_id,
            name,
            query: self.query.clone(),
        })]
    }

    /// Переключение доски из шапки.
    pub fn switch_board(&mut self, board_id: u64, name: String) -> Vec<Effect> {
        self.config.board = Some(board_id);
        self.config.board_name = Some(name.clone());
        self.query = Self::default_query(board_id);
        let mut effects = self.load_board(board_id, name);
        effects.push(Effect::Persist);
        effects
    }

    /// Повторить запрос с текущим текстом фильтра.
    pub fn reload(&mut self) -> Vec<Effect> {
        let Some(board) = self.board.clone() else {
            return Vec::new();
        };
        self.load_board(board.id, board.name)
    }

    /// Переключение организации: данные прежней больше не относятся к делу.
    pub fn switch_organization(&mut self, organization: SavedOrganization) -> Vec<Effect> {
        self.config.select(organization.id.clone());
        self.myself = None;
        self.boards.clear();
        self.board = None;
        self.issues.clear();
        self.open = None;
        self.selected = None;
        self.query.clear();
        self.requested_images.clear();
        self.status = Status::Loading;

        vec![
            Effect::Worker(Command::SwitchOrganization(organization)),
            Effect::Worker(Command::LoadBoards),
            Effect::Persist,
        ]
    }

    /// Открывает задачу: карточка с доски даёт мгновенный предпросмотр.
    pub fn open_issue(&mut self, key: IssueKey) -> Vec<Effect> {
        let preview = self.issues.iter().find(|issue| issue.key == key).cloned();

        self.selected = Some(key.clone());
        self.open = Some(OpenIssue::new(key.clone(), preview));

        vec![Effect::Worker(Command::LoadIssue { key })]
    }

    pub fn close_issue(&mut self) {
        self.open = None;
        self.selected = None;
    }

    /// Начинает правку заголовка.
    pub fn start_title_edit(&mut self) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(issue) = &open.issue else {
            return;
        };
        open.title_draft = issue.summary.clone();
        open.title_editing = true;
    }

    pub fn cancel_title_edit(&mut self) {
        if let Some(open) = self.open.as_mut() {
            open.title_editing = false;
            open.title_draft.clear();
        }
    }

    /// Отправляет новый заголовок на сохранение.
    pub fn save_title(&mut self, summary: String) -> Vec<Effect> {
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };
        let key = open.key.clone();
        open.title_editing = false;
        open.title_draft.clear();

        vec![Effect::Worker(Command::SetSummary { key, summary })]
    }

    /// Перетаскивание карточки в зону статуса.
    ///
    /// Карточка переезжает сразу, не дожидаясь ответа сервера: иначе
    /// перетаскивание ощущалось бы как зависание. Если сервер откажет,
    /// [`Event::MoveFailed`] вернёт её на место.
    pub fn move_issue_to_status(&mut self, key: &IssueKey, status_key: &str) -> Vec<Effect> {
        let Some(board) = &self.board else {
            return Vec::new();
        };

        // Статус берём с доски: там же его отображаемое имя.
        let target = board
            .columns
            .iter()
            .flat_map(|column| column.statuses.iter())
            .find(|status| status.key == status_key)
            .cloned();

        let Some(target) = target else {
            return Vec::new();
        };

        let Some(issue) = self.issues.iter().find(|issue| &issue.key == key) else {
            return Vec::new();
        };

        // Карточка уже в этой зоне — делать нечего.
        if issue.status.key == target.key {
            return Vec::new();
        }

        let current_status = issue.status.clone();

        // Права проверяем до запроса: писать можно только в разрешённые
        // очереди, и об отказе лучше сказать сразу.
        if let Some(queue) = issue.queue.as_ref().map(|queue| queue.key.clone()) {
            if !self
                .config
                .write_queues
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&queue))
            {
                self.status = Status::Failed(format!("запись в очередь {queue} не разрешена"));
                return Vec::new();
            }
        }

        self.pending_moves
            .insert(key.clone(), EntityRef::new("", &current_status.key, ""));
        self.set_status(key, target.clone());

        vec![Effect::Worker(Command::MoveIssue {
            key: key.clone(),
            to_status: target.key,
        })]
    }

    /// Меняет статус задачи и в списке, и в открытой панели.
    fn set_status(&mut self, key: &IssueKey, status: EntityRef) {
        if let Some(issue) = self.issues.iter_mut().find(|issue| &issue.key == key) {
            issue.status = status.clone();
        }
        if let Some(open) = self.open.as_mut().filter(|open| &open.key == key) {
            if let Some(issue) = open.issue.as_mut() {
                issue.status = status;
            }
        }
    }

    /// Просит картинки, вставленные в описание задачи.
    ///
    /// В описании Трекер хранит относительные адреса вложений, поэтому
    /// картинку можно загрузить, только зная список вложений задачи.
    fn inline_image_effects(&mut self) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let (Some(issue), Some(attachments)) = (&open.issue, &open.attachments) else {
            return Vec::new();
        };

        let document = ft_wiki::parse(&issue.description);
        let mut effects = Vec::new();

        for source in document.image_sources() {
            let Some(id) = crate::description::attachment_id_from_source(&source) else {
                continue;
            };
            let Some(attachment) = attachments
                .iter()
                .find(|attachment| attachment.id == id.to_string())
            else {
                continue;
            };

            let key = crate::description::image_key(&issue.key, id);
            if self.requested_images.insert(key.clone()) {
                effects.push(Effect::Worker(Command::LoadImage {
                    key,
                    url: attachment.content_url.clone(),
                }));
            }
        }

        effects
    }

    /// Просит обложки, которые ещё не запрашивали.
    fn cover_effects(&mut self) -> Vec<Effect> {
        let Some(organization) = self.config.selected.clone() else {
            return Vec::new();
        };

        let mut effects = Vec::new();
        for issue in &self.issues {
            let Some(cover) = &issue.cover else { continue };
            let Some(url) = cover.preview_url() else {
                continue;
            };
            let key = cover.cache_key(&organization);
            if self.requested_images.insert(key.clone()) {
                effects.push(Effect::Worker(Command::LoadImage {
                    key,
                    url: url.to_owned(),
                }));
            }
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_core::{BoardColumn, Cover, EntityRef};

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
    }

    fn board(id: u64, name: &str) -> Board {
        Board {
            id,
            name: name.to_owned(),
            columns: Vec::new(),
            use_ranking: false,
        }
    }

    fn issue(text: &str) -> Issue {
        Issue {
            key: key(text),
            summary: format!("Задача {text}"),
            description: "Описание".to_owned(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            cover: None,
        }
    }

    fn model(board_id: Option<u64>) -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = board_id;
        BoardModel::new(config)
    }

    #[test]
    fn boards_event_opens_saved_board() {
        let mut model = model(Some(7));
        let effects = model.on_event(Event::Boards(vec![board(5, "Пять"), board(7, "Семь")]));

        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Worker(Command::LoadBoard { board_id: 7, .. }),
                Effect::Persist
            ]
        ));
        assert_eq!(model.query, "Boards: 7");
    }

    #[test]
    fn already_loaded_board_is_not_reloaded() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: Vec::new(),
        });

        let effects = model.on_event(Event::Boards(vec![board(5, "Генератор")]));

        assert_eq!(effects, vec![Effect::Persist]);
        assert_eq!(
            model.board.as_ref().map(|board| board.name.as_str()),
            Some("Генератор"),
            "название уточняется без второго запроса"
        );
    }

    #[test]
    fn board_event_asks_for_covers_and_prefetch_once() {
        let mut model = model(Some(5));
        let mut with_cover = issue("A-1");
        with_cover.cover = Some(Cover::File {
            attachment_id: 2933,
            thumbnail_url: Some("https://s3.example/thumb".into()),
            image_url: None,
        });

        let effects = model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-2"), with_cover],
        });

        let covers = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::Worker(Command::LoadImage { .. })))
            .count();
        assert_eq!(covers, 1);
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, Effect::Worker(Command::Prefetch { .. }))));

        // Повторная доска не просит ту же обложку снова.
        let again = model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-2")],
        });
        assert!(!again
            .iter()
            .any(|effect| matches!(effect, Effect::Worker(Command::LoadImage { .. }))));
    }

    #[test]
    fn refresh_keeps_open_issue_and_selection() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1"), issue("A-2")],
        });
        model.open_issue(key("A-2"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-2")),
            cached: false,
        });

        model.on_event(Event::BoardRefreshed {
            issues: vec![issue("A-1")],
        });

        assert_eq!(
            model.open.as_ref().map(|open| open.key.as_str()),
            Some("A-2"),
            "фоновая проверка не закрывает открытую задачу"
        );
        assert_eq!(model.selected.as_ref().map(IssueKey::as_str), Some("A-2"));
    }

    #[test]
    fn switching_board_closes_issue_from_previous_board() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));

        model.on_event(Event::Board {
            board: board(8, "Восемь"),
            issues: Vec::new(),
        });

        assert!(model.open.is_none());
        assert!(model.selected.is_none());
    }

    #[test]
    fn open_issue_shows_card_preview_before_network() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });

        let effects = model.open_issue(key("A-1"));

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.issue.as_ref().map(|issue| issue.summary.as_str()),
            Some("Задача A-1"),
            "заголовок виден сразу, до ответа сети"
        );
        assert!(!open.full, "описание ещё не пришло");
        assert!(open.validating);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::LoadIssue { .. })]
        ));
    }

    #[test]
    fn fresh_issue_fills_description_and_stops_validating() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));

        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert!(open.full);
        assert!(!open.validating);
    }

    #[test]
    fn cached_issue_keeps_validating_until_refresh_arrives() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));

        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: true,
        });
        assert!(model.open.as_ref().expect("открыта").validating);

        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: Vec::new(),
            cached: false,
        });
        assert!(!model.open.as_ref().expect("открыта").validating);
    }

    #[test]
    fn extras_of_another_issue_are_ignored() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));

        model.on_event(Event::IssueExtras {
            key: key("A-2"),
            comments: Vec::new(),
            attachments: Vec::new(),
            cached: false,
        });

        assert!(model.open.as_ref().expect("открыта").comments.is_none());
    }

    #[test]
    fn failed_refresh_stops_the_indicator() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: true,
        });

        model.on_event(Event::Failed("нет сети".to_owned()));

        assert!(!model.open.as_ref().expect("открыта").validating);
        assert_eq!(model.status, Status::Failed("нет сети".to_owned()));
    }

    #[test]
    fn switching_organization_clears_everything() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));

        let effects = model.switch_organization(SavedOrganization::new(
            "bpf1",
            ft_api::OrgKind::Cloud,
            "Другая",
        ));

        assert!(model.board.is_none());
        assert!(model.issues.is_empty());
        assert!(model.open.is_none());
        assert_eq!(model.organization(), Some("bpf1"));
        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Worker(Command::SwitchOrganization(_)),
                Effect::Worker(Command::LoadBoards),
                Effect::Persist
            ]
        ));
    }

    #[test]
    fn saving_title_sends_command_and_closes_editor() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
        });
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });

        model.start_title_edit();
        assert!(model.open.as_ref().expect("открыта").title_editing);

        let effects = model.save_title("Новый заголовок".to_owned());

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::SetSummary { .. })]
        ));
        let open = model.open.as_ref().expect("открыта");
        assert!(!open.title_editing);
        assert!(open.title_draft.is_empty());
    }

    #[test]
    fn switching_board_persists_choice() {
        let mut model = model(Some(5));
        let effects = model.switch_board(8, "Другая".to_owned());

        assert!(effects.contains(&Effect::Persist));
        assert_eq!(model.config().board, Some(8));
        assert_eq!(model.config().board_name.as_deref(), Some("Другая"));
    }

    #[test]
    fn reload_repeats_current_board_query() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: Vec::new(),
        });
        model.query = "Boards: 5 AND Assignee: me()".to_owned();

        let effects = model.reload();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::LoadBoard { query, .. })]
                if query.as_str() == "Boards: 5 AND Assignee: me()"
        ));
    }

    fn column(id: &str, name: &str, status_key: &str, status_display: &str) -> BoardColumn {
        BoardColumn {
            id: id.to_owned(),
            name: name.to_owned(),
            statuses: vec![EntityRef::new("1", status_key, status_display)],
        }
    }

    /// Доска с двумя колонками и задачей в первой.
    fn board_with_issue(write_queues: &[&str]) -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        config.write_queues = write_queues
            .iter()
            .map(|queue| (*queue).to_owned())
            .collect();

        let mut model = BoardModel::new(config);
        let board = Board {
            id: 5,
            name: "Пять".to_owned(),
            columns: vec![
                column("10", "Открыто", "open", "Открыт"),
                column("11", "В работе", "inProgress", "В работе"),
            ],
            use_ranking: false,
        };
        let mut task = issue("A-1");
        task.queue = Some(EntityRef::new("1", "ARCHGAN", "Генератор"));
        model.on_event(Event::Board {
            board,
            issues: vec![task],
        });
        model
    }

    #[test]
    fn drag_moves_card_immediately() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        let effects = model.move_issue_to_status(&key("A-1"), "inProgress");

        assert_eq!(
            model.issues[0].status.key, "inProgress",
            "карточка переезжает, не дожидаясь сервера"
        );
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::MoveIssue { to_status, .. })] if to_status == "inProgress"
        ));
    }

    #[test]
    fn drag_into_same_column_does_nothing() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        let effects = model.move_issue_to_status(&key("A-1"), "open");

        assert!(effects.is_empty());
        assert_eq!(model.issues[0].status.key, "open");
    }

    #[test]
    fn drag_into_unknown_column_does_nothing() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        let effects = model.move_issue_to_status(&key("A-1"), "нет-такой");

        assert!(effects.is_empty());
        assert_eq!(model.issues[0].status.key, "open");
    }

    #[test]
    fn drag_to_foreign_queue_is_refused_without_request() {
        let mut model = board_with_issue(&["OTHER"]);
        let effects = model.move_issue_to_status(&key("A-1"), "inProgress");

        assert!(effects.is_empty(), "запрос в чужую очередь не отправляется");
        assert_eq!(model.issues[0].status.key, "open", "карточка не сдвинулась");
        assert!(matches!(&model.status, Status::Failed(message) if message.contains("ARCHGAN")));
    }

    #[test]
    fn failed_move_returns_card_to_previous_column() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        model.move_issue_to_status(&key("A-1"), "inProgress");
        assert_eq!(model.issues[0].status.key, "inProgress");

        model.on_event(Event::MoveFailed {
            key: key("A-1"),
            message: "нет прав".to_owned(),
        });

        assert_eq!(
            model.issues[0].status.key, "open",
            "при отказе карточка возвращается"
        );
        assert_eq!(model.status, Status::Failed("нет прав".to_owned()));
    }

    #[test]
    fn successful_move_keeps_new_column() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        model.move_issue_to_status(&key("A-1"), "inProgress");

        model.on_event(Event::IssueMoved { key: key("A-1") });

        assert_eq!(model.issues[0].status.key, "inProgress");
        assert!(
            model.pending_moves.is_empty(),
            "подтверждённое перемещение больше не ждёт ответа"
        );
    }

    #[test]
    fn drag_updates_open_panel_status() {
        let mut model = board_with_issue(&["ARCHGAN"]);
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(model.issues[0].clone()),
            cached: false,
        });

        model.move_issue_to_status(&key("A-1"), "inProgress");

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.issue.as_ref().map(|issue| issue.status.key.as_str()),
            Some("inProgress")
        );
    }

    /// Колонка с двумя статусами: зона перетаскивания задаёт статус напрямую.
    #[test]
    fn one_column_with_two_statuses_uses_the_dropped_zone_status() {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        config.write_queues = vec!["ARCHGAN".to_owned()];

        let mut model = BoardModel::new(config);
        let mixed = BoardColumn {
            id: "20".to_owned(),
            name: "В работе".to_owned(),
            statuses: vec![
                EntityRef::new("1", "needInfo", "Требуется информация"),
                EntityRef::new("2", "inProgress", "В работе"),
            ],
        };
        let mut task = issue("A-1");
        task.queue = Some(EntityRef::new("1", "ARCHGAN", "Генератор"));
        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: vec![column("10", "Открыто", "open", "Открыт"), mixed.clone()],
                use_ranking: false,
            },
            issues: vec![task],
        });

        // Вторая зона той же колонки — другой статус.
        let effects = model.move_issue_to_status(&key("A-1"), "inProgress");

        assert_eq!(model.issues[0].status.key, "inProgress");
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::MoveIssue { to_status, .. })] if to_status == "inProgress"
        ));

        // И первая зона тоже работает.
        let back = model.move_issue_to_status(&key("A-1"), "needInfo");
        assert_eq!(model.issues[0].status.key, "needInfo");
        assert!(!back.is_empty());
    }
}
