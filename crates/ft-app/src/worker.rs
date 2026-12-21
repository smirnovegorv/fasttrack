//! Фоновые потоки: сеть и кеш картинок не должны останавливать интерфейс.
//!
//! Команды разделены на два потока. Пользовательские (открыть задачу, поиск,
//! запись) выполняет диспетчер: он читает очередь и не ждёт предзагрузку,
//! картинки или обновление доски. Фоновая работа (предзагрузка, догрузка
//! страниц, обновление доски, справочники) идёт в отдельном потоке, картинки —
//! в своём пуле, комментарии и вложения — в ещё одном. Поэтому клик по задаче
//! не стоит в очереди за чужими запросами.
//!
//! Открытие задачи устроено в два шага: сначала её текст (сразу из кеша, если
//! он есть), затем комментарии, вложения и связи в фоновом потоке. Пока они
//! едут, панель уже показывает описание и принимает следующие клики.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ft_api::auth::{self, OauthClient, OauthConfig, YANDEX_CLOUD_REDIRECT};
use ft_api::{
    CloudClient, Credentials, DirectoryClient, FoundOrganization, IssuePatch, IssueQuery, NewIssue,
    Token, TrackerClient, TrackerWriter, UreqTransport, WriteAccess,
};
use ft_core::{Attachment, Board, Comment, HistoryEntry, Issue, IssueKey, Link, TransitionField};
use ft_images::{CacheConfig, DecodedImage, FetchError, ImageCache, ImageFetcher};

use crate::config::SavedOrganization;
use crate::issue_cache::IssueCache;

/// Сколько результатов поиска запрашиваем: больше всё равно не покажем.
const SEARCH_PAGE_SIZE: u32 = 50;

/// Поля связанной задачи: строка связи показывает исполнителя и статус,
/// а закрытую задачу — зачёркнутой.
const LINK_ISSUE_FIELDS: [&str; 5] = ["key", "summary", "status", "statusType", "assignee"];

/// Сколько связанных задач забираем одним поиском.
const LINK_ISSUE_BATCH: usize = 50;

/// Сколько изменившихся задач забираем за одну проверку.
const WATCH_PAGE_SIZE: u32 = 50;

/// Поля изменённой задачи: только то, что нужно для сравнения.
///
/// Уведомление показывает вид события, поэтому в проекцию входит всё, что
/// сравнивается со снимком в настройках: заголовок, приоритет и срок. Без них
/// поле в ответе всегда пустое, и изменение нельзя заметить.
const WATCH_FIELDS: [&str; 8] = [
    "key",
    "summary",
    "status",
    "assignee",
    "priority",
    "deadline",
    "updatedAt",
    "commentWithExternalMessageCount",
];

/// Сколько задач показываем в выборе второй задачи связи.
const LINK_SEARCH_PAGE_SIZE: u32 = 20;

/// Запрос доски: номер доски — единственное, что от неё нужно.
fn board_query(board_id: u64) -> String {
    format!("Boards: {board_id}")
}

/// Условия поиска по тексту — общие для доски и для выбора второй задачи
/// связи.
///
/// `Key:` в языке запросов Трекера сравнивает только точный ключ, поэтому
/// сам текст туда тоже попадает: набранный полностью `BACKEND-1362` находится
/// без всякой догадки. Номер, введённый отдельно («1362»), модель разрешает
/// по загруженным карточкам и передаёт полные ключи.
fn search_terms(text: &str, keys: &[IssueKey]) -> String {
    let quoted = text.replace('"', "");
    let mut terms = vec![
        format!("Summary: \"{quoted}\""),
        format!("Description: \"{quoted}\""),
        format!("Comment: \"{quoted}\""),
        format!("Assignee: \"{quoted}\""),
        format!("Key: \"{quoted}\""),
    ];

    for key in keys {
        // Полный ключ, совпавший с текстом, уже есть в запросе.
        if !key.as_str().eq_ignore_ascii_case(&quoted) {
            terms.push(format!("Key: \"{key}\""));
        }
    }

    terms.join(" OR ")
}

/// Запрос поиска по доске.
fn board_search_query(board_id: u64, text: &str, keys: &[IssueKey]) -> String {
    format!("Boards: {board_id} AND ({})", search_terms(text, keys))
}

/// Запрос поиска по всей организации — для выбора второй задачи связи.
fn link_search_query(text: &str, keys: &[IssueKey]) -> String {
    search_terms(text, keys)
}

/// Добавляет к результатам задачи, найденные по точному ключу.
///
/// `Key:` в языке запросов не влияет на порядок выдачи: при вводе номера
/// («2») по тексту находится столько задач, что нужная может не попасть
/// в страницу. Поэтому ключи, разрешённые моделью, запрашиваем отдельно
/// и ставим их в начало. Ошибку второго запроса не показываем: основные
/// результаты уже есть, и поиск из-за неё не должен выглядеть сломанным.
fn with_key_matches(
    client: &TrackerClient<UreqTransport>,
    issues: Vec<Issue>,
    keys: &[IssueKey],
) -> Vec<Issue> {
    if keys.is_empty() {
        return issues;
    }

    let query = keys
        .iter()
        .map(|key| format!("Key: \"{key}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    let Ok(found) = client.search(
        &IssueQuery::new(query)
            .per_page(keys.len() as u32)
            .fields(SEARCH_FIELDS)
            .expand(["sfDecoration"]),
    ) else {
        return issues;
    };

    merge_key_matches(issues, found)
}

/// Ставит найденные по ключу задачи в начало, не дублируя их.
fn merge_key_matches(issues: Vec<Issue>, found: Vec<Issue>) -> Vec<Issue> {
    let mut merged = found;
    for issue in issues {
        if !merged.iter().any(|known| known.key == issue.key) {
            merged.push(issue);
        }
    }
    merged
}

/// Забирает задачи, на которые указывают связи: их статус, исполнитель и
/// название показываются в строке связи.
fn load_link_issues(client: &TrackerClient<UreqTransport>, links: &[Link]) -> Vec<Issue> {
    let mut issues = Vec::new();
    for chunk in links.chunks(LINK_ISSUE_BATCH) {
        let query = chunk
            .iter()
            .map(|link| format!("Key: \"{}\"", link.target_key))
            .collect::<Vec<_>>()
            .join(" OR ");
        let search = IssueQuery::new(query)
            .per_page(chunk.len() as u32)
            .fields(LINK_ISSUE_FIELDS);
        match client.search(&search) {
            Ok(found) => issues.extend(found),
            Err(error) => ft_log::debug(
                "links",
                format!("не удалось получить связанные задачи: {error}"),
            ),
        }
    }
    issues
}

/// Подставляет в связи данные связанных задач.
fn apply_link_details(links: &mut [Link], issues: &[Issue]) {
    for link in links {
        let Some(issue) = issues.iter().find(|issue| issue.key == link.target_key) else {
            continue;
        };
        link.target_summary = issue.summary.clone();
        link.target_status = Some(issue.status.clone());
        link.target_status_category = issue.status_category.clone();
        link.target_assignee = issue.assignee.clone();
    }
}

/// Догружает данные связанных задач и раскладывает их по связям.
fn attach_link_details(client: &TrackerClient<UreqTransport>, links: &mut [Link]) {
    if links.is_empty() {
        return;
    }
    let issues = load_link_issues(client, links);
    apply_link_details(links, &issues);
}

/// Поля результата поиска: описание нужно для расстановки по важности.
const SEARCH_FIELDS: [&str; 13] = [
    "key",
    "summary",
    "description",
    "status",
    "statusType",
    "statusStartTime",
    "assignee",
    "parent",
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
const BOARD_FIELDS: [&str; 14] = [
    "key",
    "summary",
    "status",
    "statusType",
    "statusStartTime",
    "assignee",
    "parent",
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
///
/// Параллельность ниже, чем у пользовательских запросов: предзагрузка не
/// должна занимать все слоты лимитера.
const PREFETCH_LIMIT: usize = 24;
const PREFETCH_CONCURRENCY: usize = 2;

/// Сколько страниц доски грузим автоматически: 10 × 100 = 1000 задач.
///
/// Веб-клиент показывает доску целиком, поэтому и здесь догружаем все
/// страницы сразу, а не ждём нажатия кнопки. Предел нужен, чтобы огромная
/// доска не тянулась бесконечно.
const BOARD_PAGES_LIMIT: u32 = 10;

/// Как часто доска обновляется сама: чужие правки должны появляться без
/// ручного нажатия «Показать».
const REFRESH_INTERVAL: Duration = Duration::from_secs(60);

/// Сколько потоков качают картинки одновременно.
///
/// Картинки идут с S3, лимит API на них не распространяется, поэтому их
/// можно качать параллельно и не задерживать открытие задачи.
const IMAGE_WORKERS: usize = 3;

/// Сколько задач одновременно догружаем комментарии и вложения.
///
/// Один поток: внутри задачи три запроса и так идут параллельно, а второй
/// поток только конкурировал бы за лимитер с пользовательскими запросами.
const EXTRAS_WORKERS: usize = 1;

/// Сколько ждём подтверждения входа в Yandex Cloud.
const CLOUD_LOGIN_TIMEOUT: Duration = Duration::from_secs(180);

/// Если сервер не сообщил срок IAM-токена, считаем его максимальным.
const CLOUD_TOKEN_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);

/// Как часто фоновый поток просыпается, чтобы проверить флаг завершения.
const BACKGROUND_TICK: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq)]
pub enum Command {
    /// Переключить организацию: пересоздать клиент и кеш картинок.
    SwitchOrganization(SavedOrganization),
    /// Спросить у Directory API, в каких организациях Яндекс 360 состоит
    /// пользователь. От выбранной организации не зависит.
    LoadOrganizations,
    /// Найти облачные организации Yandex Cloud. Если сохранённого IAM-токена
    /// нет или он истёк, сначала открывается браузерный вход в Yandex Cloud.
    FindCloudOrganizations,
    LoadBoards,
    LoadBoard {
        board_id: u64,
        name: String,
    },
    /// Найти задачи доски по тексту: заголовок, описание, комментарии,
    /// исполнитель и ключ.
    SearchBoard {
        board_id: u64,
        text: String,
        /// Полные ключи, которые модель разрешила из введённого номера.
        keys: Vec<IssueKey>,
        /// Номер запроса: ответ на устаревший поиск модель отбрасывает.
        request_id: u64,
    },
    /// Догрузить следующую страницу задач доски.
    LoadMore {
        board_id: u64,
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
    /// Перечитать задачу после правки из MCP и обновить её карточку.
    RefreshIssue {
        key: IssueKey,
        /// Задача только что создана: даже пустая доска должна её показать.
        created: bool,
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
        /// Идентификаторы призванных пользователей: им уйдёт уведомление.
        summonees: Vec<String>,
    },
    /// Изменить текст комментария.
    EditComment {
        key: IssueKey,
        comment_id: String,
        text: String,
        summonees: Vec<String>,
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
        /// Полные ключи, которые модель разрешила из введённого номера.
        keys: Vec<IssueKey>,
        /// Номер запроса: ответ на устаревший поиск модель отбрасывает.
        request_id: u64,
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
    /// Загрузить вставленное из буфера обмена и вернуть ссылки на вложения.
    UploadPaste {
        request: u64,
        key: IssueKey,
        paste: crate::clipboard::Paste,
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
        /// Заполненные обязательные поля экрана перехода. `None` — первый
        /// шаг: сначала узнать у Трекера, нужны ли они.
        fields: Option<serde_json::Value>,
    },
    LoadImage {
        key: String,
        url: String,
    },
    /// Проверить, вышла ли новая версия приложения.
    CheckUpdate,
    /// Скачать обновление и установить его: приложение перезапустится.
    InstallUpdate,
    /// Остановить фоновые потоки при закрытии окна.
    ///
    /// Команда служебная: модель её не отправляет.
    Shutdown,
}

/// Поле задачи, которое сохраняется отдельно от остальных.
///
/// Нужно, чтобы модель знала, какой редактор закрывать по ответу сервера:
/// общий `Event::Failed` не говорил, чей это провал, и панель не могла
/// показать ошибку у поля.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedField {
    Title,
    Description,
}

/// Черновик текста, куда вставляются ссылки на загруженные вложения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DraftTarget {
    Description,
    /// Поле нового комментария внизу панели.
    NewComment,
    /// Правка уже существующего комментария: его идентификатор.
    Comment(String),
}

#[derive(Debug)]
pub enum Event {
    /// Кто мы: нужно для подписи в шапке.
    Myself(Box<ft_core::User>),
    /// Аватарка текущего пользователя из Яндекс ID.
    MyAvatar(Option<String>),
    /// Организации Яндекс 360 и, если есть свежий IAM-токен, облачные.
    Organizations(Vec<FoundOrganization>),
    /// Облачные организации после отдельного входа в Yandex Cloud.
    CloudOrganizations(Vec<FoundOrganization>),
    /// Не удалось получить облачные организации или войти в Yandex Cloud.
    CloudOrganizationsError(String),
    /// Список организаций не пришёл: чаще всего у приложения нет доступа
    /// `directory:read_organization`.
    OrganizationsError(String),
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
    /// Связь добавить не удалось: причина видна прямо в диалоге.
    LinkFailed(String),
    /// Новая задача для связи создана; `link` — удалась ли сама связь.
    ///
    /// Событие отдельное, потому что после создания отказ связи уже нельзя
    /// показывать как «ничего не произошло»: задача осталась на доске.
    LinkedIssueCreated {
        /// Задача, к которой добавляли связь.
        key: IssueKey,
        issue: Box<Issue>,
        link: Result<Link, String>,
    },
    /// Найденные задачи для выбора второй задачи связи.
    IssueSearch {
        /// Номер запроса: ответ на устаревший поиск не показываем.
        request_id: u64,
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
    /// Вставленное из буфера загружено: ссылки можно вставить в черновик.
    Pasted {
        request: u64,
        key: IssueKey,
        attachments: Vec<Attachment>,
        failures: Vec<String>,
    },
    /// Результаты поиска по доске. `request_id` отсекает устаревшие ответы.
    BoardSearch {
        board_id: u64,
        request_id: u64,
        issues: Vec<Issue>,
    },
    /// Догруженная страница задач.
    BoardPage {
        board_id: u64,
        page: u32,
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
        board_id: u64,
        issues: Vec<Issue>,
    },
    /// Задача открыта. `cached` — данные из памяти, свежие ещё едут.
    IssueOpened {
        issue: Box<Issue>,
        cached: bool,
    },
    /// Задача изменилась вне интерфейса (MCP): карточку нужно обновить.
    ExternalIssue {
        issue: Box<Issue>,
        /// Задача только что создана, а не изменена.
        created: bool,
    },
    /// Подъехали комментарии и вложения.
    IssueExtras {
        key: IssueKey,
        comments: Vec<Comment>,
        attachments: Vec<Attachment>,
        cached: bool,
    },
    /// Пришла история изменений задачи.
    IssueHistory {
        key: IssueKey,
        history: Result<Vec<HistoryEntry>, String>,
    },
    /// Переход выполнен.
    IssueMoved {
        key: IssueKey,
    },
    /// Перед переходом нужно заполнить обязательные поля его экрана.
    MoveNeedsFields {
        key: IssueKey,
        to_status: String,
        fields: Vec<TransitionField>,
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
        /// Очереди с допустимыми в них типами задач.
        queues: Vec<ft_core::Queue>,
    },
    /// Поле сохранено сервером: только по этому событию редактор закрывается.
    Saved {
        key: IssueKey,
        field: SavedField,
        issue: Box<Issue>,
    },
    /// Поле сохранить не удалось: набранный текст остаётся в редакторе.
    SaveFailed {
        key: IssueKey,
        field: SavedField,
        message: String,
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
    /// Вышла новая версия.
    UpdateAvailable {
        version: String,
    },
    /// Новых версий нет.
    UpdateNotAvailable,
    /// Обновления недоступны: копия запущена не из установленного места.
    UpdateUnavailable {
        reason: String,
    },
    /// Обновление скачивается.
    UpdateDownloading {
        version: String,
    },
    /// Проверка или установка не удалась.
    UpdateFailed {
        message: String,
    },
    Failed(String),
}

pub struct Worker {
    commands: Sender<Command>,
    events: Receiver<Event>,
    shutdown: Arc<AtomicBool>,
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
        let (background_tx, background_rx) = mpsc::channel();
        let (image_tx, image_rx) = mpsc::channel();
        let (extras_tx, extras_rx) = mpsc::channel();

        let shutdown = Arc::new(AtomicBool::new(false));
        let runtime = Arc::new(Runtime::new(
            token,
            cache_dir,
            event_tx,
            ctx.clone(),
            Arc::clone(&shutdown),
            command_tx.clone(),
            extras_tx,
        ));

        // Пользовательские команды: диспетчер только раскладывает их, поэтому
        // фоновая работа не задерживает клик.
        let background_sender = background_tx.clone();
        let dispatcher_runtime = Arc::clone(&runtime);
        std::thread::spawn(move || {
            run_dispatcher(command_rx, background_tx, image_tx, dispatcher_runtime);
        });

        // Фоновая работа: предзагрузка, догрузка страниц, обновление доски.
        let background_runtime = Arc::clone(&runtime);
        std::thread::spawn(move || {
            run_background(background_rx, background_sender, background_runtime);
        });

        // Картинки: качаются параллельно и не занимают очередь команд.
        let image_receiver = Arc::new(Mutex::new(image_rx));
        for _ in 0..IMAGE_WORKERS {
            let receiver = Arc::clone(&image_receiver);
            let worker_runtime = Arc::clone(&runtime);
            std::thread::spawn(move || run_image_worker(receiver, worker_runtime));
        }

        // Комментарии, вложения и связи открытой задачи.
        let extras_receiver = Arc::new(Mutex::new(extras_rx));
        for _ in 0..EXTRAS_WORKERS {
            let receiver = Arc::clone(&extras_receiver);
            let worker_runtime = Arc::clone(&runtime);
            std::thread::spawn(move || run_extras_worker(receiver, worker_runtime));
        }

        Self {
            commands: command_tx,
            events: event_rx,
            shutdown,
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

impl Drop for Worker {
    fn drop(&mut self) {
        // Диспетчер ждёт команду, поэтому будим его явно: одно только
        // закрытие канала не сработает — отправитель есть и в Runtime.
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = self.commands.send(Command::Shutdown);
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
        // Аватарки Яндекс ID публичные: токен Трекера на чужой хост не шлём.
        let result = if url.starts_with("https://avatars.yandex.net/") {
            self.client.download_public(url)
        } else {
            self.client.download(url)
        };
        result.map_err(|error| FetchError::new(url, error.to_string()))
    }
}

/// Что загружено на доске: по этим данным идёт догрузка и обновление.
#[derive(Clone, Debug)]
struct BoardSpec {
    id: u64,
}

/// Текущая сессия: организация, клиент, кеши и выбранная доска.
///
/// Смена организации заменяет сессию целиком и увеличивает `epoch`; старые
/// фоновые задачи видят чужой номер и не трогают новые данные.
struct Session {
    epoch: u64,
    client: Option<Arc<TrackerClient<UreqTransport>>>,
    images: Option<Arc<ImageCache<TrackerFetcher>>>,
    issues: Arc<Mutex<IssueCache>>,
    board: Option<BoardSpec>,
}

/// Снимок сессии для одного обработчика: клиент и кеши не меняются, пока
/// задача работает; смену организации ловит проверка `epoch`.
#[derive(Clone)]
struct Snapshot {
    epoch: u64,
    client: Arc<TrackerClient<UreqTransport>>,
    images: Arc<ImageCache<TrackerFetcher>>,
    issues: Arc<Mutex<IssueCache>>,
    board: Option<BoardSpec>,
}

struct Runtime {
    session: Mutex<Session>,
    events: Sender<Event>,
    ctx: egui::Context,
    token: Token,
    cache_dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    /// Отправитель команд: нужен, чтобы запланировать сверку доски после
    /// создания задачи.
    commands: Sender<Command>,
    /// Очередь комментариев и вложений открытой задачи.
    extras: Sender<ExtrasJob>,
    /// Какие задачи уже стоят в очереди на комментарии: повторно не просим.
    pending_extras: Mutex<HashSet<(u64, IssueKey)>>,
    /// Счётчик записей: фоновое обновление, начатое до записи, устарело.
    mutations: AtomicU64,
    /// Найденное обновление: проверка и установка — два разных шага.
    pending_update: Mutex<Option<velopack::UpdateInfo>>,
}

impl Runtime {
    fn new(
        token: Token,
        cache_dir: PathBuf,
        events: Sender<Event>,
        ctx: egui::Context,
        shutdown: Arc<AtomicBool>,
        commands: Sender<Command>,
        extras: Sender<ExtrasJob>,
    ) -> Self {
        Self {
            session: Mutex::new(Session {
                epoch: 0,
                client: None,
                images: None,
                issues: Arc::new(Mutex::new(IssueCache::new(CACHE_CAPACITY))),
                board: None,
            }),
            events,
            ctx,
            token,
            cache_dir,
            shutdown,
            commands,
            extras,
            pending_extras: Mutex::new(HashSet::new()),
            mutations: AtomicU64::new(0),
            pending_update: Mutex::new(None),
        }
    }

    fn epoch(&self) -> u64 {
        self.lock_session().epoch
    }

    fn is_current(&self, epoch: u64) -> bool {
        self.lock_session().epoch == epoch
    }

    fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    fn mutations(&self) -> u64 {
        self.mutations.load(Ordering::Relaxed)
    }

    fn note_mutation(&self) {
        self.mutations.fetch_add(1, Ordering::Relaxed);
    }

    fn lock_session(&self) -> std::sync::MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn snapshot(&self) -> Option<Snapshot> {
        let session = self.lock_session();
        Some(Snapshot {
            epoch: session.epoch,
            client: session.client.clone()?,
            images: session.images.clone()?,
            issues: Arc::clone(&session.issues),
            board: session.board.clone(),
        })
    }

    fn board_id(&self) -> Option<u64> {
        self.lock_session().board.as_ref().map(|board| board.id)
    }

    fn set_board(&self, board: BoardSpec) {
        self.lock_session().board = Some(board);
    }

    fn switch_organization(&self, organization: SavedOrganization) {
        let credentials = Credentials::new(self.token.clone(), organization.organization());
        let client = Arc::new(TrackerClient::new(UreqTransport::new(), credentials));
        let fetcher = TrackerFetcher {
            client: Arc::clone(&client),
        };
        let images = Arc::new(ImageCache::new(
            fetcher,
            self.cache_dir.clone(),
            CacheConfig::default(),
        ));

        let mut session = self.lock_session();
        session.epoch = session.epoch.wrapping_add(1);
        session.client = Some(client);
        session.images = Some(images);
        session.issues = Arc::new(Mutex::new(IssueCache::new(CACHE_CAPACITY)));
        session.board = None;
        drop(session);

        // Очередь старой сессии больше не нужна: ответы всё равно отбросятся
        // проверкой epoch, а места они занимают.
        self.pending_extras
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Ставит задачу в очередь на комментарии и вложения.
    ///
    /// Повторный клик по той же задаче не создаёт вторую загрузку.
    fn enqueue_extras(&self, epoch: u64, key: IssueKey) {
        let mut pending = self
            .pending_extras
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !pending.insert((epoch, key.clone())) {
            return;
        }
        drop(pending);

        let _ = self.extras.send(ExtrasJob { epoch, key });
    }

    fn remove_pending_extras(&self, epoch: u64, key: &IssueKey) {
        self.pending_extras
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(epoch, key.clone()));
    }
}

/// Кладёт событие в очередь интерфейса, только если сессия ещё та же.
///
/// Проверка идёт под замком сессии, поэтому событие из старой организации
/// не может проскочить уже после переключения.
fn emit(runtime: &Runtime, epoch: u64, event: Event) {
    let session = runtime.lock_session();
    if session.epoch != epoch {
        return;
    }

    if runtime.events.send(event).is_ok() {
        drop(session);
        runtime.ctx.request_repaint();
    }
}

/// Спрашивает Directory API об организациях Яндекс 360 и, если есть свежий
/// IAM-токен, добавляет облачные организации.
///
/// Отдельный поток: ответ не нужен в этом же кадре, а диспетчер
/// пользовательских команд не должен его ждать.
fn request_organizations(runtime: &Arc<Runtime>) {
    let runtime = Arc::clone(runtime);
    std::thread::spawn(move || {
        let client = DirectoryClient::new(UreqTransport::new(), runtime.token.clone());
        let directory = client.organizations();
        let mut found = Vec::new();
        let mut directory_error = None;
        match directory {
            Ok(organizations) => found.extend(organizations),
            Err(error) => directory_error = Some(describe(&error)),
        }

        if let Some(token) = cached_cloud_token() {
            match CloudClient::new(UreqTransport::new(), Token::new(token)).organizations() {
                Ok(organizations) => found.extend(organizations),
                Err(ft_api::ApiError::Unauthorized) => crate::secret::clear_cloud_token(),
                Err(error) => {
                    ft_log::debug("organizations", format!("облачные организации: {error}"))
                }
            }
        }

        let event = if found.is_empty() {
            match directory_error {
                Some(message) => Event::OrganizationsError(message),
                None => Event::Organizations(found),
            }
        } else {
            Event::Organizations(found)
        };

        // Список не зависит от выбранной организации, поэтому номер сессии
        // не проверяем: событие не может «опоздать» к другой организации.
        if runtime.events.send(event).is_ok() {
            runtime.ctx.request_repaint();
        }
    });
}

/// Просит облачные организации, при необходимости открывая вход в Yandex Cloud.
fn request_cloud_organizations(runtime: &Arc<Runtime>) {
    let runtime = Arc::clone(runtime);
    std::thread::spawn(move || {
        let event = match find_cloud_organizations(&runtime) {
            Ok(organizations) => Event::CloudOrganizations(organizations),
            Err(message) => Event::CloudOrganizationsError(message),
        };

        if runtime.events.send(event).is_ok() {
            runtime.ctx.request_repaint();
        }
    });
}

fn find_cloud_organizations(runtime: &Runtime) -> Result<Vec<FoundOrganization>, String> {
    if let Some(token) = cached_cloud_token() {
        match CloudClient::new(UreqTransport::new(), Token::new(token)).organizations() {
            Ok(organizations) => return Ok(organizations),
            Err(ft_api::ApiError::Unauthorized) => crate::secret::clear_cloud_token(),
            Err(error) => return Err(describe(&error)),
        }
    }

    let token = login_cloud(runtime)?;
    CloudClient::new(UreqTransport::new(), token)
        .organizations()
        .map_err(|error| describe(&error))
}

/// Браузерный вход в Yandex Cloud; возвращает IAM-токен.
fn login_cloud(runtime: &Runtime) -> Result<Token, String> {
    let client = OauthClient::new(UreqTransport::new(), OauthConfig::yandex_cloud());
    let ctx = runtime.ctx.clone();
    let access = auth::login_via_browser(
        &client,
        Some(YANDEX_CLOUD_REDIRECT),
        CLOUD_LOGIN_TIMEOUT,
        runtime.shutdown.as_ref(),
        |url| {
            ctx.open_url(egui::OpenUrl::new_tab(url.to_owned()));
        },
    )
    .map_err(|error| error.to_string())?;

    let expires_at = cloud_expires_at(unix_now(), access.expires_in);
    if let Err(error) = crate::secret::save_cloud_token(access.token.expose(), expires_at) {
        ft_log::warn("cloud", format!("IAM-токен не сохранён: {error}"));
    }
    Ok(access.token)
}

fn cached_cloud_token() -> Option<String> {
    let token = crate::secret::load_cloud_token()?;
    if token.is_valid() {
        Some(token.token)
    } else {
        crate::secret::clear_cloud_token();
        None
    }
}

fn cloud_expires_at(now: i64, lifetime: Option<Duration>) -> i64 {
    now + lifetime.unwrap_or(CLOUD_TOKEN_LIFETIME).as_secs() as i64
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Clone)]
struct ImageJob {
    epoch: u64,
    key: String,
    url: String,
    cache: Arc<ImageCache<TrackerFetcher>>,
}

#[derive(Clone)]
struct ExtrasJob {
    epoch: u64,
    key: IssueKey,
}

enum Job {
    Command(Command),
    /// Догрузить страницы доски начиная с указанной.
    LoadPages {
        board_id: u64,
        from: u32,
    },
}

struct BackgroundJob {
    epoch: u64,
    job: Job,
}

/// Команды, которым не нужно занимать диспетчер пользовательских запросов.
fn is_background(command: &Command) -> bool {
    matches!(
        command,
        Command::Prefetch { .. }
            | Command::LoadBoards
            | Command::LoadDictionaries
            | Command::CheckWatch { .. }
            | Command::ReconcileBoard { .. }
            | Command::LoadMore { .. }
            | Command::DownloadAttachment { .. }
            | Command::CheckUpdate
            | Command::InstallUpdate
    )
}

/// Команды, меняющие данные Трекера.
///
/// Фоновое обновление, начатое до записи, может вернуть старое состояние и
/// затереть только что сохранённое. Поэтому запись увеличивает счётчик, и
/// такое обновление отбрасывается.
fn is_write(command: &Command) -> bool {
    matches!(
        command,
        Command::SetSummary { .. }
            | Command::SetDescription { .. }
            | Command::CreateIssue { .. }
            | Command::PatchIssue { .. }
            | Command::AddComment { .. }
            | Command::EditComment { .. }
            | Command::AddLink { .. }
            | Command::ChangeLinkType { .. }
            | Command::CreateLinkedIssue { .. }
            | Command::RemoveLink { .. }
            | Command::RemoveAttachment { .. }
            | Command::UploadPaste { .. }
            | Command::MoveIssue { .. }
    )
}

fn run_dispatcher(
    commands: Receiver<Command>,
    background: Sender<BackgroundJob>,
    images: Sender<ImageJob>,
    runtime: Arc<Runtime>,
) {
    while let Ok(command) = commands.recv() {
        match command {
            Command::Shutdown => break,
            Command::SwitchOrganization(organization) => {
                runtime.switch_organization(organization);
            }
            Command::LoadOrganizations => request_organizations(&runtime),
            Command::FindCloudOrganizations => request_cloud_organizations(&runtime),
            Command::LoadImage { key, url } => {
                let Some(snapshot) = runtime.snapshot() else {
                    continue;
                };
                let _ = images.send(ImageJob {
                    epoch: snapshot.epoch,
                    key,
                    url,
                    cache: snapshot.images,
                });
            }
            other if is_background(&other) => {
                let _ = background.send(BackgroundJob {
                    epoch: runtime.epoch(),
                    job: Job::Command(other),
                });
            }
            other => execute(other, &runtime, &background),
        }
    }
}

fn run_background(
    receiver: Receiver<BackgroundJob>,
    background: Sender<BackgroundJob>,
    runtime: Arc<Runtime>,
) {
    let mut last_refresh = Instant::now();

    loop {
        if runtime.is_shutdown() {
            break;
        }

        // Обновление доски проверяем по времени, а не только по таймауту
        // канала: иначе поток занятой предзагрузкой никогда до него не дойдёт.
        if last_refresh.elapsed() >= REFRESH_INTERVAL {
            if let Some(snapshot) = runtime.snapshot() {
                if let Some(board) = &snapshot.board {
                    refresh_board(&runtime, &snapshot, board.id);
                }
            }
            last_refresh = Instant::now();
        }

        match receiver.recv_timeout(BACKGROUND_TICK) {
            Ok(job) => {
                if job.epoch != runtime.epoch() {
                    continue;
                }
                match job.job {
                    Job::Command(command) => execute(command, &runtime, &background),
                    Job::LoadPages { board_id, from } => {
                        load_pages(&runtime, job.epoch, board_id, from);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_image_worker(receiver: Arc<Mutex<Receiver<ImageJob>>>, runtime: Arc<Runtime>) {
    loop {
        let job = {
            let receiver = receiver.lock().unwrap_or_else(PoisonError::into_inner);
            receiver.recv_timeout(BACKGROUND_TICK)
        };

        match job {
            Ok(job) => {
                if runtime.is_shutdown() {
                    break;
                }
                if !runtime.is_current(job.epoch) {
                    continue;
                }

                match job.cache.load_keyed(&job.key, &job.url) {
                    Ok(image) => emit(
                        &runtime,
                        job.epoch,
                        Event::Cover {
                            key: job.key,
                            image,
                        },
                    ),
                    Err(error) => {
                        // Картинка — украшение: без неё карточка показывается.
                        ft_log::debug("image", format!("обложка {}: {error}", job.key));
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if runtime.is_shutdown() {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_extras_worker(receiver: Arc<Mutex<Receiver<ExtrasJob>>>, runtime: Arc<Runtime>) {
    loop {
        let job = {
            let receiver = receiver.lock().unwrap_or_else(PoisonError::into_inner);
            receiver.recv_timeout(BACKGROUND_TICK)
        };

        match job {
            Ok(job) => {
                if runtime.is_shutdown() {
                    break;
                }
                if runtime.is_current(job.epoch) {
                    load_extras(&runtime, job.epoch, &job.key);
                }
                runtime.remove_pending_extras(job.epoch, &job.key);
            }
            Err(RecvTimeoutError::Timeout) => {
                if runtime.is_shutdown() {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// Выполняет команду, у которой есть клиент и сессия.
/// Спрашивает GitHub, вышла ли новая версия, и запоминает ответ.
///
/// Найденное обновление лежит в [`Runtime::pending_update`]: установка —
/// отдельный шаг, и заново скачивать ленту релизов для неё не нужно.
fn check_update(runtime: &Runtime) {
    match crate::updates::check() {
        Ok(crate::updates::Check::Available(info)) => {
            let version = crate::updates::version(&info);
            *runtime
                .pending_update
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(*info);
            notify(runtime, Event::UpdateAvailable { version });
        }
        Ok(crate::updates::Check::UpToDate) => notify(runtime, Event::UpdateNotAvailable),
        Ok(crate::updates::Check::NotInstalled(reason)) => {
            notify(runtime, Event::UpdateUnavailable { reason });
        }
        Err(message) => notify(runtime, Event::UpdateFailed { message }),
    }
}

/// Скачивает и устанавливает обновление.
///
/// Успешный вызов не возвращается: Velopack запускает установку, завершает
/// процесс и открывает приложение заново.
fn install_update(runtime: &Runtime) {
    let known = runtime
        .pending_update
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();

    let info = match known {
        Some(info) => info,
        // Между проверкой и установкой приложение могло перезапуститься:
        // тогда найденное обновление потеряно, и его ищут заново.
        None => match crate::updates::check() {
            Ok(crate::updates::Check::Available(info)) => *info,
            Ok(crate::updates::Check::UpToDate) => {
                notify(runtime, Event::UpdateNotAvailable);
                return;
            }
            Ok(crate::updates::Check::NotInstalled(reason)) => {
                notify(runtime, Event::UpdateUnavailable { reason });
                return;
            }
            Err(message) => {
                notify(runtime, Event::UpdateFailed { message });
                return;
            }
        },
    };

    let version = crate::updates::version(&info);
    notify(runtime, Event::UpdateDownloading { version });

    if let Err(message) = crate::updates::install(&info) {
        notify(runtime, Event::UpdateFailed { message });
    }
}

/// Отправляет событие вне сеанса: обновления не зависят от организации,
/// поэтому номер сеанса здесь не проверяется.
fn notify(runtime: &Runtime, event: Event) {
    if runtime.events.send(event).is_ok() {
        runtime.ctx.request_repaint();
    }
}

fn execute(command: Command, runtime: &Runtime, background: &Sender<BackgroundJob>) {
    if is_write(&command) {
        runtime.note_mutation();
    }

    // Обновления не зависят от Трекера: их проверяют и без выбранной
    // организации, поэтому до проверки сеанса.
    match &command {
        Command::CheckUpdate => {
            check_update(runtime);
            return;
        }
        Command::InstallUpdate => {
            install_update(runtime);
            return;
        }
        _ => {}
    }

    let Some(snapshot) = runtime.snapshot() else {
        return;
    };
    let client = &snapshot.client;

    match command {
        Command::Shutdown
        | Command::SwitchOrganization(_)
        | Command::LoadOrganizations
        | Command::FindCloudOrganizations
        | Command::LoadImage { .. }
        | Command::CheckUpdate
        | Command::InstallUpdate => {}

        Command::LoadBoards => {
            // Список досок и сведения о себе независимы — запрашиваем
            // одновременно, чтобы первый экран появлялся быстрее.
            let (boards, myself) = std::thread::scope(|scope| {
                let boards = scope.spawn(|| client.boards());
                let myself = scope.spawn(|| client.myself());
                (boards.join().ok(), myself.join().ok())
            });

            let has_myself = matches!(myself, Some(Ok(_)));
            if let Some(Ok(user)) = myself {
                emit(runtime, snapshot.epoch, Event::Myself(Box::new(user)));
            }

            match boards {
                Some(Ok(boards)) => emit(runtime, snapshot.epoch, Event::Boards(boards)),
                Some(Err(error)) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
                None => emit(
                    runtime,
                    snapshot.epoch,
                    Event::Failed("запрос досок прерван".to_owned()),
                ),
            }

            // Аватарку просим уже после доски и пользователя: она не должна
            // задерживать первый экран, а до её прихода видны инициалы.
            if has_myself {
                if let Ok(Some(url)) = client.my_avatar_url() {
                    emit(runtime, snapshot.epoch, Event::MyAvatar(Some(url)));
                }
            }
        }

        Command::LoadBoard { board_id, name } => {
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
                (Some(Ok(columns)), Some(Ok(found))) => {
                    let board = Board {
                        id: board_id,
                        name,
                        columns,
                        use_ranking: false,
                    };
                    // Запрос можно написать как угодно, но доска не должна
                    // показывать задачи, которых на ней нет.
                    let raw_len = found.len() as u32;
                    let issues = board.keep_members(found);
                    // Полная страница означает, что дальше может быть ещё.
                    // Считаем по ответу сервера, а не по числу своих задач:
                    // чужие записи не должны обрывать догрузку.
                    let has_more = raw_len == PAGE_SIZE;

                    // Доску запоминаем только после успеха: иначе фоновое
                    // обновление начнёт перечитывать её, пока идёт загрузка.
                    runtime.set_board(BoardSpec { id: board_id });

                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::Board {
                            board,
                            issues,
                            has_more,
                        },
                    );

                    // Остальные страницы догружаем сразу: веб-клиент
                    // показывает доску целиком, без кнопок.
                    if has_more {
                        let _ = background.send(BackgroundJob {
                            epoch: snapshot.epoch,
                            job: Job::LoadPages { board_id, from: 2 },
                        });
                    }
                }
                (Some(Err(error)), _) | (_, Some(Err(error))) => {
                    emit(runtime, snapshot.epoch, Event::Failed(describe(&error)));
                }
                _ => emit(
                    runtime,
                    snapshot.epoch,
                    Event::Failed("запрос доски прерван".to_owned()),
                ),
            }
        }

        Command::LoadIssue { key } => load_issue(runtime, &snapshot, key),

        Command::RefreshIssue { key, created } => refresh_issue(runtime, &snapshot, key, created),

        Command::Prefetch { keys } => prefetch(runtime, &snapshot, keys),

        Command::SetSummary { key, summary } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.update_issue(&key, &IssuePatch::new().summary(summary)) {
                Ok(issue) => {
                    // Кеш приводим к новому состоянию, чтобы следующий
                    // клик не показал старый заголовок.
                    remember_issue(&snapshot.issues, &issue);
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::Saved {
                            key,
                            field: SavedField::Title,
                            issue: Box::new(issue),
                        },
                    );
                }
                Err(error) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::SaveFailed {
                        key,
                        field: SavedField::Title,
                        message: describe(&error),
                    },
                ),
            }
        }

        Command::SetDescription { key, description } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.update_issue(&key, &IssuePatch::new().description(description)) {
                Ok(issue) => {
                    remember_issue(&snapshot.issues, &issue);
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::Saved {
                            key,
                            field: SavedField::Description,
                            issue: Box::new(issue),
                        },
                    );
                }
                Err(error) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::SaveFailed {
                        key,
                        field: SavedField::Description,
                        message: describe(&error),
                    },
                ),
            }
        }

        Command::CreateIssue { draft } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());

            match writer.create_issue(&draft) {
                Ok(issue) => {
                    remember_issue(&snapshot.issues, &issue);
                    schedule_reconcile(&runtime.commands, runtime.board_id());
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::IssueCreated(Some(Box::new(issue))),
                    );
                }
                // Запрос прошёл, а ответ разобрать не вышло: задача уже
                // создана, поэтому доску всё равно нужно перечитать.
                Err(ft_api::ApiError::Decode { .. }) => {
                    schedule_reconcile(&runtime.commands, runtime.board_id());
                    emit(runtime, snapshot.epoch, Event::IssueCreated(None));
                }
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::ReconcileBoard { board_id } => {
            // Доска могла смениться, пока ждали: тогда сверять нечего.
            if runtime.board_id() != Some(board_id) {
                return;
            }
            refresh_board(runtime, &snapshot, board_id);
        }

        Command::SearchBoard {
            board_id,
            text,
            keys,
            request_id,
        } => {
            if snapshot.board.as_ref().map(|board| board.id) != Some(board_id) {
                return;
            }

            let search = IssueQuery::new(board_search_query(board_id, &text, &keys))
                .per_page(SEARCH_PAGE_SIZE)
                .fields(SEARCH_FIELDS)
                .expand(["sfDecoration"]);

            match client.search(&search) {
                // Описание нужно, чтобы понять, где нашлось совпадение,
                // и расставить результаты по важности. Ключи, которые
                // модель разрешила из номера, запрашиваем отдельно: так
                // совпадение по ключу не теряется среди совпадений по тексту.
                Ok(issues) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::BoardSearch {
                        board_id,
                        request_id,
                        issues: with_key_matches(client, issues, &keys),
                    },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::LoadMore { board_id, page } => {
            if snapshot.board.as_ref().map(|board| board.id) != Some(board_id)
                || page > BOARD_PAGES_LIMIT
            {
                return;
            }

            let search = IssueQuery::new(board_query(board_id))
                .per_page(PAGE_SIZE)
                .page(page)
                .fields(BOARD_FIELDS)
                .expand(["sfDecoration"]);

            match client.search(&search) {
                Ok(found) => {
                    let full_page = found.len() as u32 == PAGE_SIZE;
                    let issues = found
                        .into_iter()
                        .filter(|issue| issue.is_on_board(board_id))
                        .collect();
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::BoardPage {
                            board_id,
                            page,
                            issues,
                            has_more: full_page && page < BOARD_PAGES_LIMIT,
                        },
                    );
                }
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::RemoveLink { key, link_id } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.remove_link(&key, &link_id) {
                Ok(()) => match client.links(&key) {
                    Ok(mut links) => {
                        attach_link_details(client, &mut links);
                        emit(runtime, snapshot.epoch, Event::Links { key, links })
                    }
                    Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
                },
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::PatchIssue { key, patch } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.update_issue(&key, &patch) {
                Ok(issue) => {
                    remember_issue(&snapshot.issues, &issue);
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::IssueOpened {
                            issue: Box::new(issue),
                            cached: false,
                        },
                    );
                }
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::LoadDictionaries => {
            // Четыре независимых справочника — запрашиваем одновременно.
            // Типы задач очередей нужны форме создания: общий `/issuetypes`
            // содержит и те, которые в конкретной очереди запрещены.
            let (users, priorities, issue_types, queues) = std::thread::scope(|scope| {
                let users = scope.spawn(|| client.users());
                let priorities = scope.spawn(|| client.priorities());
                let types = scope.spawn(|| client.issue_types());
                let queues = scope.spawn(|| client.queues_with_types());
                (
                    users.join().ok().and_then(Result::ok),
                    priorities.join().ok().and_then(Result::ok),
                    types.join().ok().and_then(Result::ok),
                    queues.join().ok().and_then(Result::ok),
                )
            });

            emit(
                runtime,
                snapshot.epoch,
                Event::Dictionaries {
                    users: users.unwrap_or_default(),
                    priorities: priorities.unwrap_or_default(),
                    issue_types: issue_types.unwrap_or_default(),
                    queues: queues.unwrap_or_default(),
                },
            );
        }

        Command::AddComment {
            key,
            text,
            summonees,
        } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.add_comment_with(&key, &text, &summonees) {
                Ok(comment) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::CommentAdded { key, comment },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::EditComment {
            key,
            comment_id,
            text,
            summonees,
        } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.update_comment_with(&key, &comment_id, &text, &summonees) {
                Ok(comment) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::CommentUpdated { key, comment },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::AddLink {
            key,
            relationship,
            target,
        } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.add_link(&key, &relationship, &target) {
                Ok(mut link) => {
                    attach_link_details(client, std::slice::from_mut(&mut link));
                    emit(runtime, snapshot.epoch, Event::LinkAdded { key, link })
                }
                Err(error) => emit(runtime, snapshot.epoch, Event::LinkFailed(describe(&error))),
            }
        }

        Command::ChangeLinkType {
            key,
            link_id,
            target,
            relationship,
        } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            if let Err(error) = writer.remove_link(&key, &link_id) {
                emit(runtime, snapshot.epoch, Event::Failed(describe(&error)));
                return;
            }

            match writer.add_link(&key, &relationship, &target) {
                Ok(mut link) => {
                    attach_link_details(client, std::slice::from_mut(&mut link));
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::LinkReplaced {
                            key,
                            old_id: link_id,
                            link,
                        },
                    )
                }
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::CreateLinkedIssue {
            key,
            queue,
            summary,
            relationship,
        } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            let draft = NewIssue::new(queue, summary);

            let created = match writer.create_issue(&draft) {
                Ok(issue) => issue,
                Err(error) => {
                    emit(runtime, snapshot.epoch, Event::LinkFailed(describe(&error)));
                    return;
                }
            };

            remember_issue(&snapshot.issues, &created);

            // Связь может не получиться уже после создания задачи. Событие
            // несёт обе половины, чтобы интерфейс показал задачу на доске
            // и честно сказал, что связи нет.
            let mut link = writer
                .add_link(&key, &relationship, created.key.as_str())
                .map_err(|error| describe(&error));
            if let Ok(link) = &mut link {
                // Задача только что создана: её поля уже есть в ответе,
                // искать её поиском сразу после создания не нужно.
                apply_link_details(std::slice::from_mut(link), std::slice::from_ref(&created));
            }
            emit(
                runtime,
                snapshot.epoch,
                Event::LinkedIssueCreated {
                    key,
                    issue: Box::new(created),
                    link,
                },
            );

            schedule_reconcile(&runtime.commands, runtime.board_id());
        }

        Command::SearchIssues {
            text,
            keys,
            request_id,
        } => {
            let search = IssueQuery::new(link_search_query(&text, &keys))
                .per_page(LINK_SEARCH_PAGE_SIZE)
                .fields(SEARCH_FIELDS);

            match client.search(&search) {
                Ok(issues) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::IssueSearch {
                        request_id,
                        issues: with_key_matches(client, issues, &keys),
                    },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::LinkFailed(describe(&error))),
            }
        }

        Command::RemoveAttachment { key, attachment_id } => {
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            match writer.remove_attachment(&key, &attachment_id) {
                Ok(()) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::AttachmentRemoved { key, attachment_id },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::UploadPaste {
            request,
            key,
            paste,
        } => {
            // Файлы читаются и картинка сжимается здесь, а не в кадре
            // интерфейса: вставка большого снимка не должна подвешивать окно.
            let (uploads, mut failures) = crate::clipboard::prepare(paste);
            let writer = TrackerWriter::new(client, WriteAccess::allow());
            let mut attachments = Vec::new();

            for upload in uploads {
                let name = upload.name.clone();
                match writer.upload_attachment(&key, &upload) {
                    Ok(attachment) => attachments.push(attachment),
                    Err(error) => failures.push(format!("{name}: {}", describe(&error))),
                }
            }

            emit(
                runtime,
                snapshot.epoch,
                Event::Pasted {
                    request,
                    key,
                    attachments,
                    failures,
                },
            );
        }

        Command::DownloadAttachment { name, url, path } => {
            match client.download(&url).and_then(|bytes| {
                std::fs::write(&path, bytes).map_err(|error| ft_api::ApiError::Rejected {
                    status: 0,
                    message: format!("не удалось записать файл: {error}"),
                })
            }) {
                Ok(()) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::AttachmentSaved { name, path },
                ),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::CheckWatch { since } => {
            let query = format!("(Assignee: me() OR Followers: me()) AND Updated: >\"{since}\"");
            let search = IssueQuery::new(query)
                .per_page(WATCH_PAGE_SIZE)
                .fields(WATCH_FIELDS);

            match client.search(&search) {
                Ok(issues) => emit(runtime, snapshot.epoch, Event::WatchUpdate { issues }),
                Err(error) => emit(runtime, snapshot.epoch, Event::Failed(describe(&error))),
            }
        }

        Command::MoveIssue {
            key,
            to_status,
            fields,
        } => {
            let transitions = match client.transitions(&key) {
                Ok(transitions) => transitions,
                Err(error) => {
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::MoveFailed {
                            key,
                            message: describe(&error),
                        },
                    );
                    return;
                }
            };

            let Some(transition) = transitions
                .iter()
                .find(|transition| transition.to_status_key == to_status)
            else {
                emit(
                    runtime,
                    snapshot.epoch,
                    Event::MoveFailed {
                        key,
                        message: format!("в этот статус перевести нельзя ({to_status})"),
                    },
                );
                return;
            };

            let writer = TrackerWriter::new(client, WriteAccess::allow());

            // Поля уже заполнены в форме: выполняем переход как есть.
            if let Some(fields) = fields {
                match writer.execute_transition_with(&key, &transition.id, &fields) {
                    Ok(()) => emit(runtime, snapshot.epoch, Event::IssueMoved { key }),
                    Err(error) => emit(
                        runtime,
                        snapshot.epoch,
                        Event::MoveFailed {
                            key,
                            message: describe(&error),
                        },
                    ),
                }
                return;
            }

            // Первый шаг: у перехода может быть экран с обязательными
            // полями. Спрашиваем только обязательные — без них Трекер
            // выполнить переход не даст. Если их нет, действуем как раньше.
            let required = match client.transition_fields(transition) {
                Ok(fields) => fields,
                Err(error) => {
                    emit(
                        runtime,
                        snapshot.epoch,
                        Event::MoveFailed {
                            key,
                            message: describe(&error),
                        },
                    );
                    return;
                }
            };
            if !required.is_empty() {
                emit(
                    runtime,
                    snapshot.epoch,
                    Event::MoveNeedsFields {
                        key,
                        to_status,
                        fields: required,
                    },
                );
                return;
            }

            match ft_api::write::execute_transition(&writer, &key, &transition.id) {
                Ok(()) => emit(runtime, snapshot.epoch, Event::IssueMoved { key }),
                Err(error) => emit(
                    runtime,
                    snapshot.epoch,
                    Event::MoveFailed {
                        key,
                        message: describe(&error),
                    },
                ),
            }
        }
    }
}

/// Открывает задачу: текст сразу, комментарии и вложения — отдельным потоком.
fn load_issue(runtime: &Runtime, snapshot: &Snapshot, key: IssueKey) {
    // Сначала то, что уже известно: текст важнее свежести на доли секунды.
    let cached = {
        let mut cache = snapshot
            .issues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.get(&key).cloned()
    };

    if let Some(cached) = &cached {
        emit(
            runtime,
            snapshot.epoch,
            Event::IssueOpened {
                issue: Box::new(cached.issue.clone()),
                cached: true,
            },
        );
        if let Some((comments, attachments)) = &cached.extras {
            emit(
                runtime,
                snapshot.epoch,
                Event::IssueExtras {
                    key: key.clone(),
                    comments: comments.clone(),
                    attachments: attachments.clone(),
                    cached: true,
                },
            );
        }
        if let Some(history) = &cached.history {
            emit(
                runtime,
                snapshot.epoch,
                Event::IssueHistory {
                    key: key.clone(),
                    history: Ok(history.clone()),
                },
            );
        }
    }

    // Затем проверяем, не изменил ли кто-то задачу.
    let issue = match snapshot.client.issue(&key) {
        Ok(issue) => issue,
        Err(error) => {
            emit(runtime, snapshot.epoch, Event::Failed(describe(&error)));
            return;
        }
    };

    remember_issue(&snapshot.issues, &issue);
    emit(
        runtime,
        snapshot.epoch,
        Event::IssueOpened {
            issue: Box::new(issue),
            cached: false,
        },
    );

    // Комментарии, вложения и связи — уже не в диспетчере: описание
    // показывается сразу, а панель не блокирует следующие клики.
    runtime.enqueue_extras(snapshot.epoch, key);
}

/// Перечитывает задачу после правки из MCP: карточка на доске должна
/// измениться сразу, а не после ежеминутного опроса.
fn refresh_issue(runtime: &Runtime, snapshot: &Snapshot, key: IssueKey, created: bool) {
    match snapshot.client.issue(&key) {
        Ok(issue) => {
            remember_issue(&snapshot.issues, &issue);
            emit(
                runtime,
                snapshot.epoch,
                Event::ExternalIssue {
                    issue: Box::new(issue),
                    created,
                },
            );
        }
        Err(error) => {
            // Не трогаем строку состояния: MCP-вызов всё равно уже ответил
            // агенту, а карточка догонит при следующем обновлении доски.
            ft_log::warn(
                "mcp",
                format!("не удалось перечитать {key} после правки: {error}"),
            );
        }
    }
}

/// Комментарии, вложения и связи открытой задачи.
///
/// Ошибка загрузки не превращается в «пустые комментарии» в кеше: пустой
/// список показали бы как «комментариев нет» и на следующем открытии.
fn load_extras(runtime: &Runtime, epoch: u64, key: &IssueKey) {
    let Some(snapshot) = runtime.snapshot() else {
        return;
    };
    if snapshot.epoch != epoch {
        return;
    }

    // Комментарии, вложения, связи и история независимы: грузим одновременно.
    let (comments, attachments, links, history) = std::thread::scope(|scope| {
        let comments = scope.spawn(|| snapshot.client.comments(key));
        let attachments = scope.spawn(|| snapshot.client.attachments(key));
        let links = scope.spawn(|| snapshot.client.links(key));
        let history = scope.spawn(|| snapshot.client.changelog(key));
        (
            comments.join(),
            attachments.join(),
            links.join(),
            history.join(),
        )
    });

    if !runtime.is_current(epoch) {
        return;
    }

    let comments = match comments {
        Ok(Ok(comments)) => Some(comments),
        Ok(Err(error)) => {
            emit(runtime, epoch, Event::Failed(describe(&error)));
            None
        }
        Err(_) => {
            emit(
                runtime,
                epoch,
                Event::Failed("загрузка комментариев прервана".to_owned()),
            );
            None
        }
    };

    let attachments = match attachments {
        Ok(Ok(attachments)) => Some(attachments),
        Ok(Err(error)) => {
            emit(runtime, epoch, Event::Failed(describe(&error)));
            None
        }
        Err(_) => {
            emit(
                runtime,
                epoch,
                Event::Failed("загрузка вложений прервана".to_owned()),
            );
            None
        }
    };

    // Если в кеше уже были комментарии, ошибка обновления не должна стереть
    // их с экрана: пустой список показали бы как «комментариев нет».
    let (had_cached_extras, had_cached_history) = {
        let mut cache = snapshot
            .issues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = cache.get(key);
        (
            entry.is_some_and(|entry| entry.extras.is_some()),
            entry.is_some_and(|entry| entry.history.is_some()),
        )
    };

    match (comments, attachments) {
        (Some(comments), Some(attachments)) => {
            {
                let mut cache = snapshot
                    .issues
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                cache.set_extras(key, comments.clone(), attachments.clone());
            }
            emit(
                runtime,
                epoch,
                Event::IssueExtras {
                    key: key.clone(),
                    comments,
                    attachments,
                    cached: false,
                },
            );
        }
        _ if had_cached_extras => {}
        _ => {
            // Пустые списки не кешируем: при повторном открытии задача
            // попробует загрузить их снова.
            emit(
                runtime,
                epoch,
                Event::IssueExtras {
                    key: key.clone(),
                    comments: Vec::new(),
                    attachments: Vec::new(),
                    cached: false,
                },
            );
        }
    }

    match history {
        Ok(Ok(history)) => {
            {
                let mut cache = snapshot
                    .issues
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                cache.set_history(key, history.clone());
            }
            emit(
                runtime,
                epoch,
                Event::IssueHistory {
                    key: key.clone(),
                    history: Ok(history),
                },
            );
        }
        Ok(Err(error)) => {
            let message = describe(&error);
            emit(runtime, epoch, Event::Failed(message.clone()));
            // Если история уже была показана из кеша, ошибка обновления не
            // должна подменять её пустым экраном: причина видна в строке
            // состояния, а старые события остаются на месте.
            if !had_cached_history {
                emit(
                    runtime,
                    epoch,
                    Event::IssueHistory {
                        key: key.clone(),
                        history: Err(message),
                    },
                );
            }
        }
        Err(_) => {
            let message = "загрузка истории прервана".to_owned();
            emit(runtime, epoch, Event::Failed(message.clone()));
            if !had_cached_history {
                emit(
                    runtime,
                    epoch,
                    Event::IssueHistory {
                        key: key.clone(),
                        history: Err(message),
                    },
                );
            }
        }
    }

    match links {
        Ok(Ok(mut links)) => {
            attach_link_details(&snapshot.client, &mut links);
            emit(
                runtime,
                epoch,
                Event::Links {
                    key: key.clone(),
                    links,
                },
            )
        }
        Ok(Err(error)) => {
            emit(runtime, epoch, Event::Failed(describe(&error)));
            // Пустой список снимает «загружаю…»: ошибка уже в нижней строке.
            emit(
                runtime,
                epoch,
                Event::Links {
                    key: key.clone(),
                    links: Vec::new(),
                },
            );
        }
        Err(_) => {
            emit(
                runtime,
                epoch,
                Event::Failed("загрузка связей прервана".to_owned()),
            );
            emit(
                runtime,
                epoch,
                Event::Links {
                    key: key.clone(),
                    links: Vec::new(),
                },
            );
        }
    }
}

/// Предзагрузка текстов: выполняется в фоне и не задерживает пользователя.
fn prefetch(runtime: &Runtime, snapshot: &Snapshot, keys: Vec<IssueKey>) {
    if issue_cache_len(&snapshot.issues) >= CACHE_CAPACITY {
        return;
    }

    let pending: Vec<IssueKey> = {
        let cache = snapshot
            .issues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        keys.into_iter()
            .filter(|key| !cache.contains(key))
            .take(PREFETCH_LIMIT)
            .collect()
    };

    for chunk in pending.chunks(PREFETCH_CONCURRENCY) {
        if runtime.is_shutdown() || !runtime.is_current(snapshot.epoch) {
            return;
        }

        let fetched: Vec<(IssueKey, Option<Issue>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|key| (key.clone(), scope.spawn(|| snapshot.client.issue(key).ok())))
                .collect();
            handles
                .into_iter()
                .map(|(key, handle)| (key, handle.join().unwrap_or(None)))
                .collect()
        });

        for (_, issue) in fetched {
            if let Some(issue) = issue {
                let mut cache = snapshot
                    .issues
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                // Текст обновляем, а уже загруженные комментарии сохраняем.
                // Если задачу успели открыть или изменить, пока шёл запрос,
                // её свежую версию не затираем: предзагрузка — только
                // заполнение пустого места.
                if !cache.contains(&issue.key) {
                    cache.put_text(issue);
                }
            }
        }
    }
}

/// Догружает страницы доски в фоне, пока они приходят полными.
fn load_pages(runtime: &Runtime, epoch: u64, board_id: u64, from: u32) {
    let Some(snapshot) = runtime.snapshot() else {
        return;
    };
    if snapshot.epoch != epoch || snapshot.board.as_ref().map(|board| board.id) != Some(board_id) {
        return;
    }

    for page in from..=BOARD_PAGES_LIMIT {
        if runtime.is_shutdown()
            || !runtime.is_current(epoch)
            || runtime.board_id() != Some(board_id)
        {
            return;
        }

        let search = IssueQuery::new(board_query(board_id))
            .per_page(PAGE_SIZE)
            .page(page)
            .fields(BOARD_FIELDS)
            .expand(["sfDecoration"]);

        let Ok(found) = snapshot.client.search(&search) else {
            return;
        };

        let full_page = found.len() as u32 == PAGE_SIZE;
        let issues: Vec<Issue> = found
            .into_iter()
            .filter(|issue| issue.is_on_board(board_id))
            .collect();

        emit(
            runtime,
            epoch,
            Event::BoardPage {
                board_id,
                page,
                issues,
                has_more: full_page && page < BOARD_PAGES_LIMIT,
            },
        );

        if !full_page {
            return;
        }
    }
}

/// Фоновое обновление доски: перезапрашиваются задачи, колонки уже загружены
/// и меняются редко. Обходим страницы, пока они приходят полными, — так
/// обновление не обрежет доску до первой сотни.
///
/// Ошибки намеренно не показываются: фоновое обновление не должно перебивать
/// сообщение о том, что пользователь сделал сам.
fn refresh_board(runtime: &Runtime, snapshot: &Snapshot, board_id: u64) {
    let mutations = runtime.mutations();
    let mut collected = Vec::new();

    for page in 1..=BOARD_PAGES_LIMIT {
        if runtime.is_shutdown()
            || !runtime.is_current(snapshot.epoch)
            || runtime.board_id() != Some(board_id)
        {
            return;
        }

        let search = IssueQuery::new(board_query(board_id))
            .per_page(PAGE_SIZE)
            .page(page)
            .fields(BOARD_FIELDS)
            .expand(["sfDecoration"]);

        match snapshot.client.search(&search) {
            Ok(issues) => {
                let found = issues.len() as u32;
                collected.extend(
                    issues
                        .into_iter()
                        .filter(|issue| issue.is_on_board(board_id)),
                );
                if found < PAGE_SIZE {
                    break;
                }
            }
            Err(error) => {
                ft_log::warn("board", format!("обновление доски не удалось: {error}"));
                return;
            }
        }
    }

    // Доска могла смениться, пока шли страницы; и запись, сделанная за это
    // время, важнее старого снимка.
    if runtime.board_id() != Some(board_id) || runtime.mutations() != mutations {
        return;
    }

    emit(
        runtime,
        snapshot.epoch,
        Event::BoardRefreshed {
            board_id,
            issues: collected,
        },
    );
}

/// Через сколько после создания задачи сверить доску с сервером.
///
/// Новая задача появляется в выборке доски не мгновенно: индекс обновляется
/// пару секунд (замерено ~3 с). Сверка идёт с запасом; если сервер всё ещё не
/// показал задачу, приложение оставит её на доске до следующего раза.
const RECONCILE_DELAY: Duration = Duration::from_secs(5);

/// Планирует сверку доски чуть позже: сразу после создания задачи её ещё нет
/// в выборке доски, индекс обновляется пару секунд.
fn schedule_reconcile(commands: &Sender<Command>, board_id: Option<u64>) {
    let Some(board_id) = board_id else {
        return;
    };

    let command = Command::ReconcileBoard { board_id };
    let sender = commands.clone();

    std::thread::spawn(move || {
        std::thread::sleep(RECONCILE_DELAY);
        let _ = sender.send(command);
    });
}

/// Кладёт задачу в кеш после записи: следующий клик покажет свежие данные.
fn remember_issue(issues: &Mutex<IssueCache>, issue: &Issue) {
    let mut cache = issues.lock().unwrap_or_else(PoisonError::into_inner);
    cache.put_text(issue.clone());
}

fn issue_cache_len(issues: &Mutex<IssueCache>) -> usize {
    issues.lock().unwrap_or_else(PoisonError::into_inner).len()
}

fn describe(error: &ft_api::ApiError) -> String {
    format!("{}. {}", error, error.user_hint())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> IssueKey {
        IssueKey::parse("A-1").expect("ключ корректен")
    }

    fn issue(value: &str) -> Issue {
        Issue {
            key: IssueKey::parse(value).expect("ключ корректен"),
            summary: "Задача".to_owned(),
            description: String::new(),
            status: ft_core::EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: Vec::new(),
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    #[test]
    fn errors_carry_a_hint() {
        let message = describe(&ft_api::ApiError::Unauthorized);
        assert!(message.contains("Войдите"));
    }

    #[test]
    fn iam_token_lifetime_comes_from_the_server_or_default() {
        assert_eq!(
            cloud_expires_at(1_000, Some(Duration::from_secs(4_320))),
            5_320
        );
        assert_eq!(
            cloud_expires_at(1_000, None),
            1_000 + CLOUD_TOKEN_LIFETIME.as_secs() as i64
        );
    }

    /// Строка связи показывает статус и исполнителя связанной задачи,
    /// а закрытая задача получает признак для зачёркивания.
    #[test]
    fn link_details_fill_status_assignee_and_closed() {
        let mut link = Link {
            id: "7".to_owned(),
            direction: ft_core::LinkDirection::Outward,
            link_type: "relates".to_owned(),
            label: "Связана с".to_owned(),
            target_key: IssueKey::parse("A-2").expect("ключ"),
            target_summary: "Старое имя".to_owned(),
            target_status: None,
            target_status_category: None,
            target_assignee: None,
        };
        let mut target = issue("A-2");
        target.summary = "Готово".to_owned();
        target.status = ft_core::EntityRef::new("5", "closed", "Закрыт");
        target.status_category = Some("done".to_owned());
        target.assignee = Some(ft_core::User::new("42", "Иван Петров"));

        apply_link_details(std::slice::from_mut(&mut link), &[target]);

        assert_eq!(link.target_summary, "Готово");
        assert_eq!(
            link.target_status
                .as_ref()
                .map(|status| status.display.as_str()),
            Some("Закрыт")
        );
        assert_eq!(
            link.target_assignee.as_ref().map(|user| user.id.as_str()),
            Some("42")
        );
        assert!(link.is_closed());
    }

    #[test]
    fn key_matches_are_put_first_without_duplicates() {
        let merged = merge_key_matches(
            vec![issue("A-1"), issue("A-2")],
            vec![issue("A-2"), issue("A-3")],
        );

        let keys: Vec<&str> = merged.iter().map(|issue| issue.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["A-2", "A-3", "A-1"],
            "точное совпадение по ключу идёт первым, текст не дублируется"
        );
    }

    #[test]
    fn board_search_query_looks_for_the_key_too() {
        let keys = vec![IssueKey::parse("BACKEND-1362").expect("ключ")];

        assert_eq!(
            board_search_query(63, "1362", &keys),
            "Boards: 63 AND (Summary: \"1362\" OR Description: \"1362\" \
             OR Comment: \"1362\" OR Assignee: \"1362\" OR Key: \"1362\" \
             OR Key: \"BACKEND-1362\")"
        );
    }

    #[test]
    fn search_queries_share_the_same_terms() {
        let keys = vec![IssueKey::parse("BACKEND-1362").expect("ключ")];
        let terms = search_terms("рельеф", &keys);

        assert_eq!(link_search_query("рельеф", &keys), terms);
        assert_eq!(
            board_search_query(63, "рельеф", &keys),
            format!("Boards: 63 AND ({terms})"),
            "поиск по связи отличается от поиска по доске только фильтром доски"
        );
        assert!(
            terms.contains("Description: \"рельеф\"")
                && terms.contains("Comment: \"рельеф\"")
                && terms.contains("Assignee: \"рельеф\""),
            "окна поиска ищут по одним и тем же полям: {terms}"
        );
    }

    #[test]
    fn search_query_does_not_repeat_the_typed_key() {
        let keys = vec![IssueKey::parse("BACKEND-1362").expect("ключ")];

        assert_eq!(
            board_search_query(63, "backend-1362", &keys)
                .matches("Key:")
                .count(),
            1,
            "полный ключ, совпавший с текстом, попадает в запрос один раз"
        );
    }

    #[test]
    fn user_requests_are_not_routed_to_background() {
        assert!(!is_background(&Command::LoadIssue { key: key() }));
        assert!(!is_background(&Command::SearchBoard {
            board_id: 1,
            text: "рельеф".to_owned(),
            keys: Vec::new(),
            request_id: 1,
        }));
        assert!(!is_background(&Command::SetSummary {
            key: key(),
            summary: "Новое".to_owned(),
        }));
    }

    #[test]
    fn heavy_work_is_routed_to_background() {
        assert!(is_background(&Command::Prefetch { keys: vec![key()] }));
        assert!(is_background(&Command::LoadMore {
            board_id: 1,
            page: 2,
        }));
        assert!(is_background(&Command::LoadBoards));
    }

    #[test]
    fn writes_are_marked_as_mutations() {
        assert!(is_write(&Command::SetSummary {
            key: key(),
            summary: "Новое".to_owned(),
        }));
        assert!(is_write(&Command::MoveIssue {
            key: key(),
            to_status: "open".to_owned(),
            fields: None,
        }));
        assert!(!is_write(&Command::LoadIssue { key: key() }));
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

    #[test]
    fn watch_request_asks_for_everything_it_compares() {
        // Снимок сравнивает заголовок, статус, исполнителя, приоритет, срок и
        // число комментариев. Поля, которого нет в проекции, в ответе нет, и
        // изменение такого атрибута прошло бы молча.
        for field in [
            "summary",
            "status",
            "assignee",
            "priority",
            "deadline",
            "commentWithExternalMessageCount",
        ] {
            assert!(WATCH_FIELDS.contains(&field), "нужно поле {field}");
        }
    }
}
