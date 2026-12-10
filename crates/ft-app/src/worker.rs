//! Фоновый поток: сеть и кеш картинок не должны останавливать интерфейс.
//!
//! Общение одностороннее: интерфейс отправляет команды, поток возвращает
//! события и просит перерисовать окно. Так UI-поток никогда не ждёт сеть.
//!
//! Открытие задачи устроено в два шага: сначала отдаётся то, что уже есть в
//! кеше (текст появляется в тот же кадр), затем в фоне запрашивается свежая
//! версия — задачу могут править другие люди.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use ft_api::{
    Credentials, IssuePatch, IssueQuery, NewIssue, Token, TrackerClient, TrackerWriter,
    UreqTransport, WriteAccess,
};
use ft_core::{Attachment, Board, Comment, Issue, IssueKey, Link};
use ft_images::{CacheConfig, DecodedImage, FetchError, ImageCache, ImageFetcher};

use crate::config::SavedOrganization;
use crate::issue_cache::{CachedIssue, IssueCache};

/// Сколько результатов поиска запрашиваем: больше всё равно не покажем.
const SEARCH_PAGE_SIZE: u32 = 50;

/// Сколько изменившихся задач забираем за одну проверку.
const WATCH_PAGE_SIZE: u32 = 50;

/// Поля изменённой задачи: только то, что нужно для сравнения.
const WATCH_FIELDS: [&str; 6] = [
    "key",
    "summary",
    "status",
    "assignee",
    "updatedAt",
    "commentWithExternalMessageCount",
];

/// Сколько задач показываем в выборе второй задачи связи.
const LINK_SEARCH_PAGE_SIZE: u32 = 20;

/// Запрос доски: номер доски — единственное, что от неё нужно.
fn board_query(board_id: u64) -> String {
    format!("Boards: {board_id}")
}

/// Поля результата поиска: описание нужно для расстановки по важности.
const SEARCH_FIELDS: [&str; 12] = [
    "key",
    "summary",
    "description",
    "status",
    "statusType",
    "statusStartTime",
    "assignee",
    "priority",
    "type",
    "queue",
    "boards",
    "sfDecoration",
];

/// Поля задачи для доски: только то, что показывается на карточке.
///
/// `queue` нужен не для показа, а для проверки: в ответе на создание задачи
/// списка досок нет, и принадлежность к доске определяется по очереди.
/// `createdAt` и `updatedAt` нужны сортировке: без них даты у всех задач
/// пустые, сравнение считает их равными и сортировка по дате молча не меняет
/// порядок карточек.
const BOARD_FIELDS: [&str; 13] = [
    "key",
    "summary",
    "status",
    "statusType",
    "statusStartTime",
    "assignee",
    "priority",
    "type",
    "queue",
    "boards",
    "createdAt",
    "updatedAt",
    "sfDecoration",
];

/// Сколько задач запрашиваем за раз.
const PAGE_SIZE: u32 = 100;

/// Сколько открытых задач держим в памяти.
const CACHE_CAPACITY: usize = 64;

/// Сколько задач предзагружаем заранее и по сколько одновременно.
const PREFETCH_LIMIT: usize = 24;
const PREFETCH_CONCURRENCY: usize = 3;

/// Сколько страниц доски грузим автоматически: 10 × 100 = 1000 задач.
///
/// Веб-клиент показывает доску целиком, поэтому и здесь догружаем все
/// страницы сразу, а не ждём нажатия кнопки. Предел нужен, чтобы огромная
/// доска не тянулась бесконечно.
const BOARD_PAGES_LIMIT: u32 = 10;

/// Как часто доска обновляется сама: чужие правки должны появляться без
/// ручного нажатия «Показать».
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq)]
pub enum Command {
    /// Переключить организацию: пересоздать клиент и кеш картинок.
    SwitchOrganization(SavedOrganization),
    LoadBoards,
    LoadBoard {
        board_id: u64,
        name: String,
    },
    /// Найти задачи доски по тексту: заголовок, описание, комментарии,
    /// исполнитель.
    SearchBoard {
        board_id: u64,
        text: String,
    },
    /// Догрузить следующую страницу задач доски.
    LoadMore {
        page: u32,
    },
    /// Удалить связь задачи.
    RemoveLink {
        key: IssueKey,
        link_id: String,
    },
    /// Открыть задачу: кеш сразу, проверка изменений следом.
    LoadIssue {
        key: IssueKey,
    },
    /// Заранее подтянуть тексты задач, чтобы первый клик был мгновенным.
    Prefetch {
        keys: Vec<IssueKey>,
    },
    /// Сохранить заголовок задачи.
    SetSummary {
        key: IssueKey,
        summary: String,
    },
    /// Сохранить описание задачи.
    SetDescription {
        key: IssueKey,
        description: String,
    },
    /// Создать задачу: черновик уже собран из формы.
    CreateIssue {
        draft: NewIssue,
    },
    /// Изменить поля задачи: исполнитель, приоритет, тип, срок.
    PatchIssue {
        key: IssueKey,
        patch: IssuePatch,
    },
    /// Загрузить справочники: сотрудники, приоритеты, типы задач.
    LoadDictionaries,
    /// Сверить доску с сервером: индекс доски обновляется не мгновенно,
    /// поэтому сразу после создания задачи её там ещё нет.
    ReconcileBoard {
        board_id: u64,
    },
    /// Добавить комментарий.
    AddComment {
        key: IssueKey,
        text: String,
    },
    /// Изменить текст комментария.
    EditComment {
        key: IssueKey,
        comment_id: String,
        text: String,
    },
    /// Связать задачу с другой.
    AddLink {
        key: IssueKey,
        relationship: String,
        target: String,
    },
    /// Сменить тип связи: Трекер не умеет менять его, поэтому связи
    /// пересоздаются — удаляем и добавляем с новым типом.
    ChangeLinkType {
        key: IssueKey,
        link_id: String,
        target: String,
        relationship: String,
    },
    /// Создать задачу и сразу связать её с открытой.
    CreateLinkedIssue {
        key: IssueKey,
        queue: String,
        summary: String,
        relationship: String,
    },
    /// Поиск задач по всей организации — для выбора второй задачи связи.
    SearchIssues {
        text: String,
    },
    /// Проверить изменения в задачах, где я исполнитель или наблюдатель.
    CheckWatch {
        since: String,
    },
    /// Удалить вложение задачи.
    RemoveAttachment {
        key: IssueKey,
        attachment_id: String,
    },
    /// Скачать вложение в файл.
    DownloadAttachment {
        name: String,
        url: String,
        path: std::path::PathBuf,
    },
    /// Перевести задачу в статус: так работает перетаскивание между колонками.
    MoveIssue {
        key: IssueKey,
        to_status: String,
    },
    LoadImage {
        key: String,
        url: String,
    },
}

#[derive(Debug)]
pub enum Event {
    /// Кто мы: нужно для подписи в шапке.
    Myself(Box<ft_core::User>),
    Boards(Vec<Board>),
    Board {
        board: Board,
        issues: Vec<Issue>,
        /// Есть ли ещё задачи за пределами загруженной страницы.
        has_more: bool,
    },
    /// Комментарий изменён: пришла его новая версия.
    CommentUpdated {
        key: IssueKey,
        comment: Comment,
    },
    /// Связь добавлена: её вернул Трекер.
    LinkAdded {
        key: IssueKey,
        link: Link,
    },
    /// Связь пересоздана с другим типом: старый номер и новая связь.
    LinkReplaced {
        key: IssueKey,
        old_id: String,
        link: Link,
    },
    /// Найденные задачи для выбора второй задачи связи.
    IssueSearch {
        issues: Vec<Issue>,
    },
    /// Изменения в моих задачах с указанного момента.
    WatchUpdate {
        issues: Vec<Issue>,
    },
    /// Вложение удалено.
    AttachmentRemoved {
        key: IssueKey,
        attachment_id: String,
    },
    /// Вложение сохранено на диск.
    AttachmentSaved {
        name: String,
        path: std::path::PathBuf,
    },
    /// Результаты поиска по доске.
    BoardSearch {
        board_id: u64,
        issues: Vec<Issue>,
    },
    /// Догруженная страница задач.
    BoardPage {
        board_id: u64,
        issues: Vec<Issue>,
        has_more: bool,
    },
    /// Связи задачи с другими задачами.
    Links {
        key: IssueKey,
        links: Vec<Link>,
    },
    /// Доска обновилась сама: меняются только задачи, колонки остаются.
    BoardRefreshed {
        issues: Vec<Issue>,
    },
    /// Задача открыта. `cached` — данные из памяти, свежие ещё едут.
    IssueOpened {
        issue: Box<Issue>,
        cached: bool,
    },
    /// Подъехали комментарии и вложения.
    IssueExtras {
        key: IssueKey,
        comments: Vec<Comment>,
        attachments: Vec<Attachment>,
        cached: bool,
    },
    /// Переход выполнен.
    IssueMoved {
        key: IssueKey,
    },
    /// Задача создана. `None` — запрос прошёл, но ответ не разобрался:
    /// задачу всё равно нужно показать на доске.
    IssueCreated(Option<Box<Issue>>),
    /// Комментарий добавлен.
    CommentAdded {
        key: IssueKey,
        comment: Comment,
    },
    /// Справочники для полей задачи.
    Dictionaries {
        users: Vec<ft_core::User>,
        priorities: Vec<ft_core::EntityRef>,
        issue_types: Vec<ft_core::EntityRef>,
    },
    /// Переход не удался: карточку нужно вернуть на место.
    MoveFailed {
        key: IssueKey,
        message: String,
    },
    Cover {
        key: String,
        image: Arc<DecodedImage>,
    },
    Failed(String),
}

pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker")
    }
}

impl Worker {
    pub fn spawn(token: Token, cache_dir: PathBuf, ctx: egui::Context) -> Self {
        let (command_tx, command_rx) = mpsc::channel();
        let (event_tx, event_rx) = mpsc::channel();

        // Копия отправителя нужна потоку, чтобы планировать отложенные дела:
        // сверку доски после создания задачи.
        let self_tx = command_tx.clone();

        std::thread::spawn(move || run(command_rx, self_tx, event_tx, token, cache_dir, ctx));

        Self {
            commands: command_tx,
            events: event_rx,
        }
    }

    pub fn send(&self, command: Command) {
        // Поток живёт столько же, сколько окно, поэтому ошибка отправки
        // означает лишь, что приложение закрывается.
        let _ = self.commands.send(command);
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

use eframe::egui;

/// Скачивание картинок через клиент Трекера.
#[derive(Debug)]
struct TrackerFetcher {
    client: Arc<TrackerClient<UreqTransport>>,
}

impl ImageFetcher for TrackerFetcher {
    fn fetch(&self, url: &str) -> Result<Vec<u8>, FetchError> {
        self.client
            .download(url)
            .map_err(|error| FetchError::new(url, error.to_string()))
    }
}

fn run(
    commands: Receiver<Command>,
    self_tx: Sender<Command>,
    events: Sender<Event>,
    token: Token,
    cache_dir: PathBuf,
    ctx: egui::Context,
) {
    let mut client: Option<Arc<TrackerClient<UreqTransport>>> = None;
    let mut cache: Option<ImageCache<TrackerFetcher>> = None;

    // Кеш задач переживает смену доски, но не смену организации: ключи задач
    // уникальны только внутри организации.
    let mut issues = IssueCache::new(CACHE_CAPACITY);

    // Последняя показанная доска: по ней идёт догрузка и фоновое обновление.
    let mut last_board: Option<BoardSpec> = None;

    loop {
        let command = match commands.recv_timeout(REFRESH_INTERVAL) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout) => {
                if let (Some(client), Some(board)) = (&client, &last_board) {
                    refresh_board(client, board, &events, &ctx);
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };

        match command {
            Command::SwitchOrganization(organization) => {
                let credentials = Credentials::new(token.clone(), organization.organization());
                let new_client = Arc::new(TrackerClient::new(UreqTransport::new(), credentials));
                let fetcher = TrackerFetcher {
                    client: Arc::clone(&new_client),
                };
                cache = Some(ImageCache::new(
                    fetcher,
                    cache_dir.clone(),
                    CacheConfig::default(),
                ));
                client = Some(new_client);
                issues.clear();
            }

            Command::LoadBoards => {
                let Some(client) = &client else {
                    continue;
                };

                // Список досок и сведения о себе независимы — запрашиваем
                // одновременно, чтобы первый экран появлялся быстрее.
                let (boards, myself) = std::thread::scope(|scope| {
                    let boards = scope.spawn(|| client.boards());
                    let myself = scope.spawn(|| client.myself());
                    (boards.join().ok(), myself.join().ok())
                });

                if let Some(Ok(user)) = myself {
                    emit(&events, &ctx, Event::Myself(Box::new(user)));
                }

                match boards {
                    Some(Ok(boards)) => emit(&events, &ctx, Event::Boards(boards)),
                    Some(Err(error)) => emit(&events, &ctx, Event::Failed(describe(&error))),
                    None => emit(
                        &events,
                        &ctx,
                        Event::Failed("запрос досок прерван".to_owned()),
                    ),
                }
            }

            Command::LoadBoard { board_id, name } => {
                let Some(client) = &client else {
                    continue;
                };

                last_board = Some(BoardSpec { id: board_id });

                let search = IssueQuery::new(board_query(board_id))
                    .per_page(PAGE_SIZE)
                    .fields(BOARD_FIELDS)
                    .expand(["sfDecoration"]);

                // Колонки и задачи друг от друга не зависят — грузим разом.
                let (columns, found) = std::thread::scope(|scope| {
                    let columns = scope.spawn(|| client.board_columns(board_id));
                    let found = scope.spawn(|| client.search(&search));
                    (columns.join().ok(), found.join().ok())
                });

                match (columns, found) {
                    (Some(Ok(columns)), Some(Ok(issues))) => {
                        let board = Board {
                            id: board_id,
                            name,
                            columns,
                            use_ranking: false,
                        };
                        // Запрос можно написать как угодно, но доска не должна
                        // показывать задачи, которых на ней нет.
                        let issues = board.keep_members(issues);
                        // Полная страница означает, что дальше может быть ещё.
                        let has_more = issues.len() as u32 == PAGE_SIZE;
                        emit(
                            &events,
                            &ctx,
                            Event::Board {
                                board,
                                issues,
                                has_more,
                            },
                        );

                        // Остальные страницы догружаем сразу: веб-клиент
                        // показывает доску целиком, без кнопок.
                        if has_more {
                            load_remaining_pages(
                                Arc::clone(client),
                                events.clone(),
                                ctx.clone(),
                                BoardSpec { id: board_id },
                                2,
                            );
                        }
                    }
                    (Some(Err(error)), _) | (_, Some(Err(error))) => {
                        emit(&events, &ctx, Event::Failed(describe(&error)));
                    }
                    _ => emit(
                        &events,
                        &ctx,
                        Event::Failed("запрос доски прерван".to_owned()),
                    ),
                }
            }

            Command::LoadIssue { key } => {
                let Some(client) = &client else {
                    continue;
                };

                // Сначала то, что уже известно: текст важнее свежести на доли
                // секунды.
                if let Some(cached) = issues.get(&key) {
                    emit(
                        &events,
                        &ctx,
                        Event::IssueOpened {
                            issue: Box::new(cached.issue.clone()),
                            cached: true,
                        },
                    );
                    if let Some((comments, attachments)) = &cached.extras {
                        emit(
                            &events,
                            &ctx,
                            Event::IssueExtras {
                                key: key.clone(),
                                comments: comments.clone(),
                                attachments: attachments.clone(),
                                cached: true,
                            },
                        );
                    }
                }

                // Затем проверяем, не изменил ли кто-то задачу.
                let issue = match client.issue(&key) {
                    Ok(issue) => issue,
                    Err(error) => {
                        emit(&events, &ctx, Event::Failed(describe(&error)));
                        continue;
                    }
                };
                emit(
                    &events,
                    &ctx,
                    Event::IssueOpened {
                        issue: Box::new(issue.clone()),
                        cached: false,
                    },
                );

                // Комментарии, вложения и связи независимы: грузим одновременно.
                let (comments, attachments, links) = std::thread::scope(|scope| {
                    let comments = scope.spawn(|| client.comments(&key));
                    let attachments = scope.spawn(|| client.attachments(&key));
                    let links = scope.spawn(|| client.links(&key));
                    (
                        comments.join().unwrap_or_else(|_| Ok(Vec::new())),
                        attachments.join().unwrap_or_else(|_| Ok(Vec::new())),
                        links.join().unwrap_or_else(|_| Ok(Vec::new())),
                    )
                });
                let comments = comments.unwrap_or_default();
                let attachments = attachments.unwrap_or_default();

                issues.put(
                    key.clone(),
                    CachedIssue::full(issue, comments.clone(), attachments.clone()),
                );
                emit(
                    &events,
                    &ctx,
                    Event::Links {
                        key: key.clone(),
                        links: links.unwrap_or_default(),
                    },
                );
                emit(
                    &events,
                    &ctx,
                    Event::IssueExtras {
                        key,
                        comments,
                        attachments,
                        cached: false,
                    },
                );
            }

            Command::Prefetch { keys } => {
                let Some(client) = &client else {
                    continue;
                };

                // Кеш заполнен — предзагрузка только вытеснила бы нужное.
                if issues.len() >= CACHE_CAPACITY {
                    continue;
                }

                let pending: Vec<IssueKey> = keys
                    .into_iter()
                    .filter(|key| !issues.contains(key))
                    .take(PREFETCH_LIMIT)
                    .collect();

                for chunk in pending.chunks(PREFETCH_CONCURRENCY) {
                    let fetched: Vec<(IssueKey, Option<Issue>)> = std::thread::scope(|scope| {
                        let handles: Vec<_> = chunk
                            .iter()
                            .map(|key| (key.clone(), scope.spawn(|| client.issue(key).ok())))
                            .collect();
                        handles
                            .into_iter()
                            .map(|(key, handle)| (key, handle.join().unwrap_or(None)))
                            .collect()
                    });

                    for (key, issue) in fetched {
                        if let Some(issue) = issue {
                            issues.put(key, CachedIssue::text_only(issue));
                        }
                    }
                }
            }

            Command::SetSummary { key, summary } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.update_issue(&key, &IssuePatch::new().summary(summary)) {
                    Ok(issue) => {
                        // Кеш приводим к новому состоянию, чтобы следующий
                        // клик не показал старый заголовок.
                        remember_issue(&mut issues, &issue);
                        emit(
                            &events,
                            &ctx,
                            Event::IssueOpened {
                                issue: Box::new(issue),
                                cached: false,
                            },
                        );
                    }
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::SetDescription { key, description } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.update_issue(&key, &IssuePatch::new().description(description)) {
                    Ok(issue) => {
                        remember_issue(&mut issues, &issue);
                        emit(
                            &events,
                            &ctx,
                            Event::IssueOpened {
                                issue: Box::new(issue),
                                cached: false,
                            },
                        );
                    }
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::CreateIssue { draft } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());

                match writer.create_issue(&draft) {
                    Ok(issue) => {
                        remember_issue(&mut issues, &issue);
                        schedule_reconcile(&self_tx, last_board.as_ref());
                        emit(&events, &ctx, Event::IssueCreated(Some(Box::new(issue))));
                    }
                    // Запрос прошёл, а ответ разобрать не вышло: задача уже
                    // создана, поэтому доску всё равно нужно перечитать.
                    Err(ft_api::ApiError::Decode { .. }) => {
                        schedule_reconcile(&self_tx, last_board.as_ref());
                        emit(&events, &ctx, Event::IssueCreated(None));
                    }
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::ReconcileBoard { board_id } => {
                let Some(client) = &client else {
                    continue;
                };
                // Доска могла смениться, пока ждали: тогда сверять нечего.
                let Some(spec) = last_board.as_ref().filter(|spec| spec.id == board_id) else {
                    continue;
                };
                refresh_board(client, spec, &events, &ctx);
            }

            Command::SearchBoard { board_id, text } => {
                let Some(client) = &client else {
                    continue;
                };

                let quoted = text.replace('"', "");
                let query = format!(
                    "Boards: {board_id} AND (Summary: \"{quoted}\" \
                     OR Description: \"{quoted}\" OR Comment: \"{quoted}\" \
                     OR Assignee: \"{quoted}\")"
                );

                let search = IssueQuery::new(query)
                    .per_page(SEARCH_PAGE_SIZE)
                    .fields(SEARCH_FIELDS)
                    .expand(["sfDecoration"]);

                match client.search(&search) {
                    // Описание нужно, чтобы понять, где нашлось совпадение,
                    // и расставить результаты по важности.
                    Ok(issues) => emit(&events, &ctx, Event::BoardSearch { board_id, issues }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::LoadMore { page } => {
                let Some(client) = &client else {
                    continue;
                };
                let Some(spec) = last_board.clone() else {
                    continue;
                };

                load_remaining_pages(Arc::clone(client), events.clone(), ctx.clone(), spec, page);
            }

            Command::RemoveLink { key, link_id } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.remove_link(&key, &link_id) {
                    Ok(()) => match client.links(&key) {
                        Ok(links) => emit(&events, &ctx, Event::Links { key, links }),
                        Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                    },
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::PatchIssue { key, patch } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.update_issue(&key, &patch) {
                    Ok(issue) => {
                        remember_issue(&mut issues, &issue);
                        emit(
                            &events,
                            &ctx,
                            Event::IssueOpened {
                                issue: Box::new(issue),
                                cached: false,
                            },
                        );
                    }
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::LoadDictionaries => {
                let Some(client) = &client else {
                    continue;
                };

                // Три независимых справочника — запрашиваем одновременно.
                let (users, priorities, issue_types) = std::thread::scope(|scope| {
                    let users = scope.spawn(|| client.users());
                    let priorities = scope.spawn(|| client.priorities());
                    let types = scope.spawn(|| client.issue_types());
                    (
                        users.join().ok().and_then(Result::ok),
                        priorities.join().ok().and_then(Result::ok),
                        types.join().ok().and_then(Result::ok),
                    )
                });

                emit(
                    &events,
                    &ctx,
                    Event::Dictionaries {
                        users: users.unwrap_or_default(),
                        priorities: priorities.unwrap_or_default(),
                        issue_types: issue_types.unwrap_or_default(),
                    },
                );
            }

            Command::AddComment { key, text } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.add_comment(&key, &text) {
                    Ok(comment) => emit(&events, &ctx, Event::CommentAdded { key, comment }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::EditComment {
                key,
                comment_id,
                text,
            } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.update_comment(&key, &comment_id, &text) {
                    Ok(comment) => emit(&events, &ctx, Event::CommentUpdated { key, comment }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::AddLink {
                key,
                relationship,
                target,
            } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.add_link(&key, &relationship, &target) {
                    Ok(link) => emit(&events, &ctx, Event::LinkAdded { key, link }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::ChangeLinkType {
                key,
                link_id,
                target,
                relationship,
            } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                if let Err(error) = writer.remove_link(&key, &link_id) {
                    emit(&events, &ctx, Event::Failed(describe(&error)));
                    continue;
                }

                match writer.add_link(&key, &relationship, &target) {
                    Ok(link) => emit(
                        &events,
                        &ctx,
                        Event::LinkReplaced {
                            key,
                            old_id: link_id,
                            link,
                        },
                    ),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::CreateLinkedIssue {
                key,
                queue,
                summary,
                relationship,
            } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                let draft = NewIssue::new(queue, summary);

                let created = match writer.create_issue(&draft) {
                    Ok(issue) => issue,
                    Err(error) => {
                        emit(&events, &ctx, Event::Failed(describe(&error)));
                        continue;
                    }
                };

                remember_issue(&mut issues, &created);

                match writer.add_link(&key, &relationship, created.key.as_str()) {
                    Ok(link) => emit(&events, &ctx, Event::LinkAdded { key, link }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }

                schedule_reconcile(&self_tx, last_board.as_ref());
            }

            Command::SearchIssues { text } => {
                let Some(client) = &client else {
                    continue;
                };

                let quoted = text.replace('"', "");
                let query = format!("Summary: \"{quoted}\" OR Key: \"{quoted}\"");
                let search = IssueQuery::new(query)
                    .per_page(LINK_SEARCH_PAGE_SIZE)
                    .fields(SEARCH_FIELDS);

                match client.search(&search) {
                    Ok(issues) => emit(&events, &ctx, Event::IssueSearch { issues }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::RemoveAttachment { key, attachment_id } => {
                let Some(client) = &client else {
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match writer.remove_attachment(&key, &attachment_id) {
                    Ok(()) => emit(
                        &events,
                        &ctx,
                        Event::AttachmentRemoved { key, attachment_id },
                    ),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::DownloadAttachment { name, url, path } => {
                let Some(client) = &client else {
                    continue;
                };

                match client.download(&url).and_then(|bytes| {
                    std::fs::write(&path, bytes).map_err(|error| ft_api::ApiError::Rejected {
                        status: 0,
                        message: format!("не удалось записать файл: {error}"),
                    })
                }) {
                    Ok(()) => emit(&events, &ctx, Event::AttachmentSaved { name, path }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::CheckWatch { since } => {
                let Some(client) = &client else {
                    continue;
                };

                let query =
                    format!("(Assignee: me() OR Followers: me()) AND Updated: >\"{since}\"");
                let search = IssueQuery::new(query)
                    .per_page(WATCH_PAGE_SIZE)
                    .fields(WATCH_FIELDS);

                match client.search(&search) {
                    Ok(issues) => emit(&events, &ctx, Event::WatchUpdate { issues }),
                    Err(error) => emit(&events, &ctx, Event::Failed(describe(&error))),
                }
            }

            Command::MoveIssue { key, to_status } => {
                let Some(client) = &client else {
                    continue;
                };

                let transitions = match client.transitions(&key) {
                    Ok(transitions) => transitions,
                    Err(error) => {
                        emit(
                            &events,
                            &ctx,
                            Event::MoveFailed {
                                key,
                                message: describe(&error),
                            },
                        );
                        continue;
                    }
                };

                let Some(transition) = transitions
                    .iter()
                    .find(|transition| transition.to_status_key == to_status)
                else {
                    emit(
                        &events,
                        &ctx,
                        Event::MoveFailed {
                            key,
                            message: format!("в этот статус перевести нельзя ({to_status})"),
                        },
                    );
                    continue;
                };

                let writer = TrackerWriter::new(client, WriteAccess::allow());
                match execute_transition(&writer, &key, &transition.id) {
                    Ok(()) => emit(&events, &ctx, Event::IssueMoved { key }),
                    Err(error) => emit(
                        &events,
                        &ctx,
                        Event::MoveFailed {
                            key,
                            message: describe(&error),
                        },
                    ),
                }
            }

            Command::LoadImage { key, url } => {
                let Some(cache) = &cache else {
                    continue;
                };
                match cache.load_keyed(&key, &url) {
                    Ok(image) => emit(&events, &ctx, Event::Cover { key, image }),
                    Err(error) => {
                        // Картинка — украшение: без неё карточка показывается.
                        eprintln!("обложка {key}: {error}");
                    }
                }
            }
        }
    }
}

/// Что загружено на доске: по этим данным идёт догрузка и обновление.
#[derive(Clone, Debug)]
struct BoardSpec {
    id: u64,
}

/// Через сколько после создания задачи сверить доску с сервером.
///
/// Новая задача появляется в выборке доски не мгновенно: индекс обновляется
/// пару секунд (замерено ~3 с). Сверка идёт с запасом; если сервер всё ещё не
/// показал задачу, приложение оставит её на доске до следующего раза.
const RECONCILE_DELAY: Duration = Duration::from_secs(5);

/// Фоновое обновление доски: перезапрашиваются задачи, колонки уже загружены
/// и меняются редко. Обходим страницы, пока они приходят полными, — так
/// обновление не обрежет доску до первой сотни.
///
/// Ошибки намеренно не показываются: фоновое обновление не должно перебивать
/// сообщение о том, что пользователь сделал сам.
fn refresh_board(
    client: &TrackerClient<UreqTransport>,
    spec: &BoardSpec,
    events: &Sender<Event>,
    ctx: &egui::Context,
) {
    let mut collected = Vec::new();

    for page in 1..=BOARD_PAGES_LIMIT {
        let search = IssueQuery::new(board_query(spec.id))
            .per_page(PAGE_SIZE)
            .page(page)
            .fields(BOARD_FIELDS)
            .expand(["sfDecoration"]);

        match client.search(&search) {
            Ok(issues) => {
                let found = issues.len() as u32;
                collected.extend(
                    issues
                        .into_iter()
                        .filter(|issue| issue.is_on_board(spec.id)),
                );
                if found < PAGE_SIZE {
                    break;
                }
            }
            Err(error) => {
                eprintln!("обновление доски: {error}");
                return;
            }
        }
    }

    emit(events, ctx, Event::BoardRefreshed { issues: collected });
}

/// Догружает остальные страницы доски в отдельном потоке.
///
/// Веб-клиент показывает доску целиком; здесь так же, но без ожидания:
/// пока грузятся страницы, интерфейс уже работает с первой.
fn load_remaining_pages(
    client: Arc<TrackerClient<UreqTransport>>,
    events: Sender<Event>,
    ctx: egui::Context,
    spec: BoardSpec,
    from: u32,
) {
    std::thread::spawn(move || {
        for page in from..=BOARD_PAGES_LIMIT {
            let search = IssueQuery::new(board_query(spec.id))
                .per_page(PAGE_SIZE)
                .page(page)
                .fields(BOARD_FIELDS)
                .expand(["sfDecoration"]);

            let Ok(issues) = client.search(&search) else {
                return;
            };

            let full_page = issues.len() as u32 == PAGE_SIZE;
            let issues: Vec<Issue> = issues
                .into_iter()
                .filter(|issue| issue.is_on_board(spec.id))
                .collect();

            emit(
                &events,
                &ctx,
                Event::BoardPage {
                    board_id: spec.id,
                    issues,
                    has_more: full_page && page < BOARD_PAGES_LIMIT,
                },
            );

            if !full_page {
                return;
            }
        }
    });
}

/// Выполняет переход, подставляя резолюцию, если Трекер её требует.
///
/// Требование зависит от настроек рабочего процесса очереди, поэтому вместо
/// угадывания пробуем обычный переход, а на отказе с упоминанием резолюции
/// повторяем с полем. Лишний запрос бывает только при закрытии задачи.
fn execute_transition(
    writer: &TrackerWriter<'_, UreqTransport>,
    key: &IssueKey,
    transition_id: &str,
) -> Result<(), ft_api::ApiError> {
    use ft_api::ApiError;

    match writer.execute_transition(key, transition_id) {
        Err(ApiError::Rejected {
            status: 422,
            message,
        }) if mentions_resolution(&message) => writer.execute_transition_with(
            key,
            transition_id,
            &serde_json::json!({ "resolution": "fixed" }),
        ),
        other => other,
    }
}

fn mentions_resolution(message: &str) -> bool {
    let lowered = message.to_lowercase();
    lowered.contains("резолюц") || lowered.contains("resolution")
}

/// Планирует сверку доски чуть позже: сразу после создания задачи её ещё нет
/// в выборке доски, индекс обновляется пару секунд.
fn schedule_reconcile(commands: &Sender<Command>, spec: Option<&BoardSpec>) {
    let Some(spec) = spec else {
        return;
    };

    let command = Command::ReconcileBoard { board_id: spec.id };
    let sender = commands.clone();

    std::thread::spawn(move || {
        std::thread::sleep(RECONCILE_DELAY);
        let _ = sender.send(command);
    });
}

/// Кладёт задачу в кеш после записи: следующий клик покажет свежие данные.
fn remember_issue(issues: &mut IssueCache, issue: &Issue) {
    let extras = issues
        .get(&issue.key)
        .and_then(|entry| entry.extras.clone());
    issues.put(
        issue.key.clone(),
        match extras {
            Some((comments, attachments)) => {
                CachedIssue::full(issue.clone(), comments, attachments)
            }
            None => CachedIssue::text_only(issue.clone()),
        },
    );
}

fn emit(events: &Sender<Event>, ctx: &egui::Context, event: Event) {
    if events.send(event).is_ok() {
        ctx.request_repaint();
    }
}

fn describe(error: &ft_api::ApiError) -> String {
    format!("{}. {}", error, error.user_hint())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_a_hint() {
        let message = describe(&ft_api::ApiError::Unauthorized);
        assert!(message.contains("Войдите"));
    }

    #[test]
    fn board_request_asks_for_the_dates_sorting_needs() {
        // Проекция полей отдаёт только запрошенное. Без дат сортировка по
        // созданию и изменению считала бы все задачи одинаковыми и не меняла
        // бы порядок — именно так кнопки сортировки «переставали работать».
        assert!(BOARD_FIELDS.contains(&"createdAt"), "нужна дата создания");
        assert!(BOARD_FIELDS.contains(&"updatedAt"), "нужна дата изменения");
        assert!(
            BOARD_FIELDS.contains(&"priority"),
            "нужен приоритет: по нему тоже сортируют"
        );
    }
}
