//! Состояние приложения и правила его изменения.
//!
//! Здесь нет egui: только данные и переходы между состояниями. Всё внешнее
//! выражается эффектами — командами фоновому потоку и просьбой сохранить
//! настройки. Благодаря этому поведение доски проверяется тестами без окна
//! и без сети.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ft_api::{FoundOrganization, IssuePatch, NewIssue};
use ft_core::{
    Attachment, Board, Comment, EntityRef, HistoryEntry, Issue, IssueKey, Link, Queue,
    TransitionField, TransitionFieldKind, User,
};

use crate::config::{
    Config, SavedBoardView, SavedOrganization, SavedSortKey, WatchedIssue, WATCH_SNAPSHOT_VERSION,
};
use crate::worker::{Command, DraftTarget, Event, SavedField};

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

/// Что известно об обновлении приложения.
///
/// Проверка идёт в фоне и не мешает работе: пока она выполняется, доска
/// живёт своей жизнью, а меню показывает, на каком шаге обновление.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    /// Спрашиваем GitHub, вышла ли новая версия.
    Checking,
    /// Новая версия есть: её номер.
    Available(String),
    /// Скачиваем: после установки приложение перезапустится.
    Downloading(String),
    /// Обновления недоступны: копия запущена не из установленного места.
    Unavailable(String),
    /// Проверка или установка не удалась.
    Failed(String),
}

/// Состояние сохранения поля, у которого есть черновик.
///
/// Правка не считается сделанной, пока сервер её не подтвердил: до этого
/// набранный текст остаётся в редакторе, а ошибка — рядом с полем. Раньше
/// редактор закрывался сразу после нажатия «Сохранить», и при обрыве сети
/// текст исчезал бесследно — оставалась только строка внизу.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FieldState {
    #[default]
    Idle,
    Saving,
    Failed(String),
}

impl FieldState {
    /// Запрос в пути: повторное нажатие второй запрос не отправляет.
    pub fn is_saving(&self) -> bool {
        matches!(self, Self::Saving)
    }

    /// Текст ошибки последней попытки: показывается у самого поля.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(message) => Some(message.as_str()),
            _ => None,
        }
    }
}

/// Несохранённые тексты задачи: переживают закрытие панели.
///
/// Черновик не сохраняется на диск — при выходе из приложения он пропадёт;
/// здесь важно, чтобы его не теряло ни одно действие внутри сеанса.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: Option<String>,
    pub description: Option<String>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.description.is_none()
    }
}

/// Пометка у восстановленного черновика: текст есть только локально.
pub const UNSAVED_DRAFT: &str = "Черновик не сохранён";

/// Вставка из буфера, которая ещё загружается.
///
/// Ссылку на вложение нельзя вставить сразу: сначала файл должен оказаться
/// на сервере. Пока загрузка идёт, редактор помнит, куда её вставить, и не
/// даёт сохранить текст — иначе ссылка приехала бы уже после сохранения.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingPaste {
    pub request: u64,
    pub target: DraftTarget,
    /// Позиция каретки в черновике на момент вставки, в символах.
    pub at: usize,
}

/// Кому адресован ответ на комментарий.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTarget {
    /// Комментарий, который цитируют.
    pub comment_id: String,
    /// Автор исходного комментария: ему уйдёт уведомление.
    pub author_id: String,
}

/// Какая вкладка открыта в нижней части карточки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IssueTab {
    /// Обсуждение задачи: открыто по умолчанию, как в веб-клиенте.
    #[default]
    Comments,
    /// История изменений карточки.
    History,
}

/// Открытая задача в панели.
///
/// Поля приходят по мере загрузки: сначала карточка с доски (она уже есть),
/// затем полная задача, затем комментарии и вложения.
pub struct OpenIssue {
    pub key: IssueKey,
    pub issue: Option<Issue>,
    /// Разобранное описание задачи: Markdown не парсится на каждом кадре.
    pub description_doc: Option<Arc<ft_wiki::Document>>,
    /// Разобранные комментарии по идентификатору.
    pub comment_docs: HashMap<String, Arc<ft_wiki::Document>>,
    /// Пришла ли полная задача: у карточки с доски нет описания.
    pub full: bool,
    /// Идёт проверка изменений в фоне: задачу могли поправить другие.
    pub validating: bool,
    pub comments: Option<Vec<Comment>>,
    pub attachments: Option<Vec<Attachment>>,
    /// История изменений: `None` — ещё грузится, `Some(Err(..))` — запрос
    /// не удался. Успешная история хранится рядом с комментариями и не
    /// пропадает при переключении вкладок.
    pub history: Option<Result<Vec<HistoryEntry>, String>>,
    /// Открытая вкладка внизу карточки.
    pub bottom_tab: IssueTab,
    /// Связи с другими задачами.
    pub links: Option<Vec<Link>>,
    pub title_editing: bool,
    pub title_draft: String,
    /// Что ушло на сервер: по нему видно, дописали ли текст, пока шёл запрос.
    pub title_sent: String,
    /// Сохранён ли заголовок: редактор закрывается только по подтверждению.
    pub title_state: FieldState,
    pub description_editing: bool,
    pub description_draft: String,
    /// Отправленная версия описания — по тому же правилу, что у заголовка.
    pub description_sent: String,
    /// Сохранено ли описание: то же правило, что у заголовка.
    pub description_state: FieldState,
    pub comment_draft: String,
    /// Комментарий, который сейчас правят.
    pub editing_comment: Option<String>,
    pub comment_edit_draft: String,
    /// Поле срока: дата вводится текстом.
    pub deadline_draft: String,
    /// Раздел «Параметры задачи» раскрыт: по умолчанию он свёрнут, чтобы
    /// текст и комментарии были видны сразу.
    pub parameters_open: bool,
    /// Вставки из буфера, которые ещё загружаются.
    pub uploads: Vec<PendingPaste>,
    /// Ответ на комментарий: автору уйдёт уведомление.
    pub reply_to: Option<ReplyTarget>,
    /// Перевести фокус в поле нового комментария: после кнопки «ответить».
    pub focus_comment: bool,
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
            description_doc: None,
            comment_docs: HashMap::new(),
            full: false,
            validating: true,
            comments: None,
            attachments: None,
            history: None,
            bottom_tab: IssueTab::Comments,
            links: None,
            title_editing: false,
            title_draft: String::new(),
            title_sent: String::new(),
            title_state: FieldState::Idle,
            description_editing: false,
            description_draft: String::new(),
            description_sent: String::new(),
            description_state: FieldState::Idle,
            comment_draft: String::new(),
            editing_comment: None,
            comment_edit_draft: String::new(),
            deadline_draft: String::new(),
            parameters_open: false,
            uploads: Vec::new(),
            reply_to: None,
            focus_comment: false,
        }
    }

    fn loaded(&mut self, issue: Issue) {
        // Срок показываем в поле, но не затираем то, что уже ввели.
        if self.deadline_draft.is_empty() {
            self.deadline_draft = issue
                .deadline
                .map(|date| date.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
        }

        // Разбираем Markdown один раз при загрузке. Если описание не
        // изменилось (обновился статус или заголовок), дерево переиспользуем.
        let unchanged = self
            .issue
            .as_ref()
            .is_some_and(|current| current.description == issue.description);
        if !unchanged || self.description_doc.is_none() {
            self.description_doc = Some(Arc::new(ft_wiki::parse(&issue.description)));
        }

        self.issue = Some(issue);
        self.full = true;
    }

    /// Идёт ли загрузка вставленного в это поле.
    pub fn is_uploading(&self, target: &DraftTarget) -> bool {
        self.uploads.iter().any(|pending| &pending.target == target)
    }
}

/// Черновик новой задачи.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewIssueForm {
    pub visible: bool,
    pub queue: String,
    pub summary: String,
    pub description: String,
    /// Ключ типа задачи, пусто — тип по умолчанию у очереди.
    pub issue_type: String,
    /// Ключ приоритета, пусто — обычный.
    pub priority: String,
    /// Логин исполнителя, пусто — не назначен.
    pub assignee: String,
    /// Срок в формате ГГГГ-ММ-ДД, пусто — без срока.
    pub deadline: String,
}

/// Открытое вложение: к задаче оно принадлежит, чтобы взять адрес картинки.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentPreview {
    pub issue: IssueKey,
    pub attachment: Attachment,
}

/// По чему сортируются задачи на доске.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortKey {
    /// Дата создания: по умолчанию старые сверху.
    #[default]
    Created,
    /// Дата последнего изменения.
    Updated,
    /// Приоритет: важные выше.
    Priority,
}

impl SortKey {
    /// Подпись для меню.
    pub fn title(self) -> &'static str {
        match self {
            Self::Created => "по дате создания",
            Self::Updated => "по последнему изменению",
            Self::Priority => "по приоритету",
        }
    }
}

impl From<SavedSortKey> for SortKey {
    fn from(saved: SavedSortKey) -> Self {
        match saved {
            SavedSortKey::Created => Self::Created,
            SavedSortKey::Updated => Self::Updated,
            SavedSortKey::Priority => Self::Priority,
        }
    }
}

impl From<SortKey> for SavedSortKey {
    fn from(key: SortKey) -> Self {
        match key {
            SortKey::Created => Self::Created,
            SortKey::Updated => Self::Updated,
            SortKey::Priority => Self::Priority,
        }
    }
}

/// Как сортировать: критерий и направление.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardSort {
    pub key: SortKey,
    /// По убыванию: новые выше, приоритет от низкого к высокому.
    pub descending: bool,
}

impl Default for BoardSort {
    fn default() -> Self {
        Self {
            key: SortKey::Created,
            descending: false,
        }
    }
}

impl BoardSort {
    /// Подпись кнопки в шапке: критерий и стрелка направления.
    pub fn title(self) -> String {
        format!(
            "{} {}",
            self.key.title(),
            if self.descending { "↓" } else { "↑" }
        )
    }

    /// Порядок карточек из сохранённого состояния доски.
    fn from_view(view: &SavedBoardView) -> Self {
        Self {
            key: view.sort.into(),
            descending: view.descending,
        }
    }

    /// Переносит порядок в состояние, которое уйдёт в файл настроек.
    fn write_to(self, view: &mut SavedBoardView) {
        view.sort = self.key.into();
        view.descending = self.descending;
    }
}

/// Уведомление: что изменилось в задаче, где я участвую.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub key: IssueKey,
    /// Заголовок задачи на момент события.
    pub title: String,
    /// Что именно случилось: «Новый комментарий», «Статус: … → …».
    pub text: String,
    pub unread: bool,
}

/// Какая вкладка открыта в диалоге связи.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LinkTab {
    /// Найти существующую задачу.
    #[default]
    Find,
    /// Создать новую и связать.
    Create,
}

/// Диалог добавления связи: как в веб-клиенте, две вкладки.
#[derive(Clone, Debug)]
pub struct LinkDialog {
    pub visible: bool,
    pub tab: LinkTab,
    /// Тип связи для новой связи.
    pub relationship: String,
    /// Строка поиска второй задачи.
    pub query: String,
    /// Номер запроса поиска: ответ на устаревший не показываем.
    pub search_request: u64,
    /// Найденные задачи: `None` — поиск ещё не выполнялся.
    pub results: Option<Vec<Issue>>,
    /// Выбранная задача из результатов.
    pub selected: Option<IssueKey>,
    /// Новая задача: очередь и заголовок.
    pub queue: String,
    pub summary: String,
    /// Запрос уже ушёл: кнопки не должны отправлять второй.
    pub busy: bool,
    /// Ошибка последней попытки: видна в самом диалоге, а не только
    /// в нижней строке окна.
    pub error: Option<String>,
}

impl Default for LinkDialog {
    fn default() -> Self {
        Self {
            visible: false,
            tab: LinkTab::Find,
            relationship: "relates".to_owned(),
            query: String::new(),
            search_request: 0,
            results: None,
            selected: None,
            queue: String::new(),
            summary: String::new(),
            busy: false,
            error: None,
        }
    }
}

/// Справочники для полей задачи.
#[derive(Clone, Debug, Default)]
pub struct Dictionaries {
    pub users: Vec<User>,
    pub priorities: Vec<EntityRef>,
    /// Типы задач всей организации.
    pub issue_types: Vec<EntityRef>,
    /// Очереди с типами, которые разрешены именно в них.
    pub queues: Vec<Queue>,
    /// Загружены ли справочники: до этого списки в панели пустые.
    pub loaded: bool,
}

impl Dictionaries {
    /// Типы, доступные в выбранной очереди.
    ///
    /// Если очередь ещё не загружена или API не прислал её типы, отдаём общий
    /// справочник: без данных ограничивать выбор нельзя, иначе форма молча
    /// осталась бы без типов. Когда очередь известна, показываем только её
    /// список — Трекер отклоняет неподходящий тип при создании.
    pub fn issue_types_for_queue(&self, queue: &str) -> &[EntityRef] {
        let queue = queue.trim();
        if queue.is_empty() {
            return &self.issue_types;
        }

        self.queues
            .iter()
            .find(|known| known.key.eq_ignore_ascii_case(queue))
            .filter(|known| !known.issue_types.is_empty())
            .map_or(self.issue_types.as_slice(), |known| {
                known.issue_types.as_slice()
            })
    }
}

/// Форма обязательных полей, которую показывает переход между статусами.
///
/// Трекер возвращает экран перехода только когда у него есть поля; без
/// заполнения обязательных полей он отвечает 422. Форма живёт в модели, а не
/// в окне: так её заполнение, отмена и повторная отправка проверяются тестами
/// без egui.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveForm {
    pub key: IssueKey,
    /// Статус, в который переводится задача.
    pub target: EntityRef,
    /// Статус до оптимистичного переноса: куда вернуть карточку при отмене.
    pub previous: EntityRef,
    pub fields: Vec<MoveFieldDraft>,
    /// Ошибка последней попытки перевести задачу.
    pub error: Option<String>,
    /// Запрос перехода уже в пути: повторно не отправляем.
    pub busy: bool,
}

impl MoveForm {
    fn new(
        key: IssueKey,
        target: EntityRef,
        previous: EntityRef,
        fields: &[TransitionField],
    ) -> Self {
        Self {
            key,
            target,
            previous,
            fields: fields.iter().cloned().map(MoveFieldDraft::new).collect(),
            error: None,
            busy: false,
        }
    }

    /// Можно ли отправлять переход: все обязательные поля заполнены.
    pub fn is_complete(&self) -> bool {
        self.fields.iter().all(MoveFieldDraft::is_filled)
    }

    fn payload(&self) -> Option<serde_json::Value> {
        if !self.is_complete() {
            return None;
        }
        let mut object = serde_json::Map::new();
        for draft in &self.fields {
            object.insert(draft.field.key.clone(), draft.json_value());
        }
        Some(serde_json::Value::Object(object))
    }
}

/// Черновик одного поля на экране перехода.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveFieldDraft {
    pub field: TransitionField,
    pub value: MoveFieldValue,
}

impl MoveFieldDraft {
    pub fn new(field: TransitionField) -> Self {
        let value = match &field.kind {
            TransitionFieldKind::Text => MoveFieldValue::Text(String::new()),
            TransitionFieldKind::Choice(_) => MoveFieldValue::Choice(None),
            TransitionFieldKind::User | TransitionFieldKind::Users => {
                MoveFieldValue::Users(Vec::new())
            }
        };
        Self { field, value }
    }

    pub fn is_filled(&self) -> bool {
        match &self.value {
            MoveFieldValue::Text(text) => !text.trim().is_empty(),
            MoveFieldValue::Choice(choice) => choice
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty()),
            MoveFieldValue::Users(users) => !users.is_empty(),
        }
    }

    /// Значение в том виде, в каком его ждёт тело выполнения перехода.
    ///
    /// Пользовательские поля принимают идентификатор (`trackerUid` или
    /// `cloudUid`); массив пользователей — массив таких идентификаторов.
    pub fn json_value(&self) -> serde_json::Value {
        use serde_json::Value;
        match &self.value {
            MoveFieldValue::Text(text) => Value::String(text.clone()),
            MoveFieldValue::Choice(Some(choice)) => Value::String(choice.clone()),
            MoveFieldValue::Choice(None) => Value::Null,
            MoveFieldValue::Users(ids) => {
                if self.field.kind == TransitionFieldKind::User {
                    ids.first()
                        .map(|id| Value::String(id.clone()))
                        .unwrap_or(Value::Null)
                } else {
                    Value::Array(ids.iter().cloned().map(Value::String).collect())
                }
            }
        }
    }

    /// Выбирает или снимает пользователя. Одиночное поле хранит одного,
    /// множественное — добавляет и убирает по одному.
    pub fn toggle_user(&mut self, id: &str) {
        let MoveFieldValue::Users(selected) = &mut self.value else {
            return;
        };
        match self.field.kind {
            TransitionFieldKind::User => {
                if selected.first().is_some_and(|current| current == id) {
                    selected.clear();
                } else {
                    *selected = vec![id.to_owned()];
                }
            }
            TransitionFieldKind::Users => {
                if let Some(position) = selected.iter().position(|current| current == id) {
                    selected.remove(position);
                } else {
                    selected.push(id.to_owned());
                }
            }
            _ => {}
        }
    }
}

/// Что пользователь уже ввёл в поле формы перехода.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveFieldValue {
    Text(String),
    Choice(Option<String>),
    /// Выбранные идентификаторы пользователей: один или несколько.
    Users(Vec<String>),
}

/// Сравнение моментов с учётом направления: задачи без даты всегда в конце.
///
/// Направление разворачивает только сами даты: «нет даты» — не значение,
/// которое можно поставить выше или ниже, поэтому такие задачи не всплывают
/// наверх при сортировке по убыванию.
fn compare_moments(
    left: Option<chrono::DateTime<chrono::FixedOffset>>,
    right: Option<chrono::DateTime<chrono::FixedOffset>>,
    descending: bool,
) -> std::cmp::Ordering {
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Место приоритета: чем меньше число, тем важнее задача.
fn priority_rank(issue: &Issue) -> u8 {
    match issue
        .priority
        .as_ref()
        .map(|priority| priority.key.as_str())
    {
        Some("blocker") => 0,
        Some("critical") => 1,
        Some("important") => 2,
        Some("normal") => 3,
        Some("minor") => 4,
        Some("minimal") => 5,
        Some("trivial") => 6,
        _ => 7,
    }
}

/// Уведомление о задаче с указанным текстом.
fn notification(issue: &Issue, text: &str) -> Notification {
    Notification {
        key: issue.key.clone(),
        title: issue.summary.clone(),
        text: text.to_owned(),
        unread: true,
    }
}

/// Сколько задач помним между проверками.
///
/// Снимок дополняется, а не заменяется ответом проверки, поэтому его надо
/// ограничивать: иначе файл настроек растёт вместе с числом задач, за
/// которыми когда-либо следили.
const WATCH_SNAPSHOT_LIMIT: usize = 500;

/// Снимок задачи для следующей проверки.
fn watched(issue: &Issue) -> WatchedIssue {
    WatchedIssue {
        key: issue.key.as_str().to_owned(),
        status: issue.status.key.clone(),
        status_display: issue.status.display.clone(),
        assignee: issue.assignee.as_ref().map(|user| user.id.clone()),
        comments: issue.comments_count,
        summary: issue.summary.clone(),
        priority: issue.priority.as_ref().map(|priority| priority.key.clone()),
        priority_display: issue
            .priority
            .as_ref()
            .map(|priority| priority.display.clone()),
        deadline: deadline_key(issue),
    }
}

/// Срок в том виде, в каком он лежит в снимке: по нему видно изменение.
fn deadline_key(issue: &Issue) -> Option<String> {
    issue
        .deadline
        .map(|date| date.format("%Y-%m-%d").to_string())
}

/// Назначена ли задача на меня.
fn is_mine(issue: &Issue, me: Option<&str>) -> bool {
    match (issue.assignee.as_ref(), me) {
        (Some(user), Some(me)) => user.id == me,
        _ => false,
    }
}

/// Что изменилось в задаче с прошлой проверки: по строке на изменение.
///
/// Сравниваем только то, что запрошено у Трекера в `WATCH_FIELDS`: поле,
/// которого нет в ответе, всегда выглядело бы изменённым.
fn watch_changes(old: &WatchedIssue, issue: &Issue, me: Option<&str>) -> Vec<String> {
    let mut texts = Vec::new();

    if old.status != issue.status.key {
        // У снимка без названия статуса остаётся ключ: «ожидает» лучше пустого
        // места в уведомлении.
        let was = if old.status_display.is_empty() {
            old.status.as_str()
        } else {
            old.status_display.as_str()
        };
        texts.push(format!("Статус: {was} → {}", issue.status.display));
    }

    if issue.comments_count > old.comments {
        let added = issue.comments_count - old.comments;
        texts.push(if added == 1 {
            "Новый комментарий".to_owned()
        } else {
            format!("Новых комментариев: {added}")
        });
    }

    let assignee = issue.assignee.as_ref().map(|user| user.id.as_str());
    if old.assignee.as_deref() != assignee {
        if assignee.is_some() && assignee == me {
            texts.push("Вам назначили задачу".to_owned());
        } else if me.is_some() && old.assignee.as_deref() == me {
            texts.push("Задачу сняли с вас".to_owned());
        } else {
            let name = issue
                .assignee
                .as_ref()
                .map_or("не назначен", |user| user.display.as_str());
            texts.push(format!("Исполнитель: {name}"));
        }
    }

    let priority = issue
        .priority
        .as_ref()
        .map(|priority| priority.key.as_str());
    if old.priority.as_deref() != priority {
        let was = old.priority_display.as_deref().unwrap_or("без приоритета");
        let now = issue
            .priority
            .as_ref()
            .map_or("без приоритета", |priority| {
                priority.display.as_str()
            });
        texts.push(format!("Приоритет: {was} → {now}"));
    }

    let deadline = deadline_key(issue);
    if old.deadline != deadline {
        texts.push(match issue.deadline {
            Some(date) => format!("Срок: {}", date.format("%d.%m.%Y")),
            None => "Срок снят".to_owned(),
        });
    }

    if old.summary != issue.summary {
        texts.push("Заголовок изменён".to_owned());
    }

    texts
}

/// Момент в формате языка запросов Трекера: `ГГГГ-ММ-ДД ЧЧ:ММ:СС`.
///
/// ISO-время с часовым поясом Трекер не принимает: на него приходит 422.
fn watch_moment(moment: chrono::DateTime<chrono::Local>) -> String {
    moment.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Отвечает ли ключ задачи на введённый текст: сам ключ или его номер.
///
/// Трекер ищет по `Key:` только точный ключ, а пользователь часто вводит один
/// номер: «1362» вместо `BACKEND-1362`. Сравнение с ключом повторяет это
/// правило, чтобы найденная по номеру задача не терялась при расстановке.
fn key_answers(key: &IssueKey, needle: &str) -> bool {
    let key = key.as_str().to_lowercase();
    if key == needle {
        return true;
    }

    let digits = !needle.is_empty() && needle.chars().all(|character| character.is_ascii_digit());
    digits
        && key
            .rsplit_once('-')
            .is_some_and(|(_, number)| number == needle)
}

/// Насколько хорошо задача отвечает на запрос: 0 — ключ или заголовок,
/// 1 — текст, 2 — комментарии, 3 — исполнитель.
///
/// Комментарии проверяет сервер: в ответе их нет, поэтому всё, что нашлось
/// не по видимым полям, считается совпадением в комментариях.
fn search_rank(issue: &Issue, needle: &str) -> u8 {
    if key_answers(&issue.key, needle) || issue.summary.to_lowercase().contains(needle) {
        0
    } else if issue.description.to_lowercase().contains(needle) {
        1
    } else if issue
        .assignee
        .as_ref()
        .is_some_and(|user| user.display.to_lowercase().contains(needle))
    {
        3
    } else {
        2
    }
}

/// Полные ключи загруженных задач для введённого номера.
///
/// `Key:` в языке запросов Трекера сравнивает только точный ключ, поэтому
/// «1362» само по себе не находит `BACKEND-1362`. Номер разрешаем по уже
/// загруженным карточкам: они на экране, и пользователь ждёт именно их.
/// Полный ключ в запрос попадает и сам по себе, поэтому задача находится,
/// даже когда её карточки ещё нет.
fn search_keys(text: &str, issues: &[Issue]) -> Vec<IssueKey> {
    let needle = text.trim().to_lowercase();
    if needle.is_empty() || !needle.chars().all(|character| character.is_ascii_digit()) {
        return Vec::new();
    }

    issues
        .iter()
        .filter(|issue| key_answers(&issue.key, &needle))
        .map(|issue| issue.key.clone())
        .collect()
}

/// Расставляет найденные задачи по важности совпадения.
///
/// Общая для поиска над доской и для выбора второй задачи связи: в обоих
/// случаях ключ или заголовок важнее описания, а описание — комментариев.
fn rank_search(issues: Vec<Issue>, needle: &str) -> Vec<Issue> {
    let needle = needle.trim().to_lowercase();
    let mut issues: Vec<(u8, Issue)> = issues
        .into_iter()
        .map(|issue| (search_rank(&issue, &needle), issue))
        .collect();
    issues.sort_by_key(|(rank, _)| *rank);
    issues.into_iter().map(|(_, issue)| issue).collect()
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
    /// Текст в строке поиска. Пусто — показывается вся доска.
    pub search_text: String,
    /// Показывать результаты поиска вместо доски.
    searching: bool,
    /// Номер поискового запроса: ответ на устаревший поиск не применяем.
    search_request: u64,
    /// Полный список задач доски: пока идёт поиск, он ждёт в стороне.
    board_issues: Vec<Issue>,
    /// Номер последней загруженной страницы задач доски.
    pub page: u32,
    /// Есть ли ещё задачи за пределами загруженных страниц.
    pub has_more: bool,
    /// Форма создания задачи.
    pub form: NewIssueForm,
    /// Справочники для полей задачи.
    pub dictionaries: Dictionaries,
    /// Сообщение о результате действия: «задача создана» и подобное.
    pub notice: Option<String>,
    /// Какие обложки уже запрошены: повторно не просим.
    requested_images: std::collections::HashSet<String>,
    /// Перемещения, которые сервер ещё не подтвердил: помним прежний статус,
    /// чтобы вернуть карточку на место при отказе.
    pending_moves: std::collections::HashMap<IssueKey, EntityRef>,
    /// Открытая форма обязательных полей перехода между статусами.
    pub move_form: Option<MoveForm>,
    /// Черновики закрытых задач: набранный текст не должен пропадать
    /// от нажатия на «×» или от переключения задачи.
    drafts: HashMap<IssueKey, Draft>,
    /// Диалог добавления связи.
    pub link_dialog: LinkDialog,
    /// Открытое окно просмотра вложения.
    pub preview: Option<AttachmentPreview>,
    /// Вложение, которое собираются удалить: ждём подтверждения.
    pub confirm_remove: Option<Attachment>,
    /// Как отсортированы задачи на доске.
    pub sort: BoardSort,
    /// Свёрнутые колонки: вместо карточек — узкая полоса.
    ///
    /// Набор живёт в модели, а не в окне: он сохраняется в настройках и
    /// относится к конкретной доске, поэтому при её смене берётся свой.
    pub collapsed: std::collections::HashSet<String>,
    /// Что изменилось в моих задачах: новые сверху.
    pub notifications: Vec<Notification>,
    /// Открыт ли список уведомлений.
    pub notifications_open: bool,
    /// Чем закончился запрос списка организаций Яндекс 360.
    ///
    /// Пусто, пока запрос не пришёл; ошибка не мешает работать с уже
    /// сохранёнными организациями.
    pub organizations_error: Option<String>,
    /// Идёт поиск облачных организаций: браузерный вход или запрос списка.
    pub cloud_searching: bool,
    /// Чем закончился ручной поиск облачных организаций.
    pub cloud_error: Option<String>,
    /// Что известно об обновлении приложения.
    pub update: UpdateState,
    /// Номер вставки из буфера: по нему ответ находит свой черновик.
    paste_request: u64,
}

impl BoardModel {
    pub fn new(config: Config) -> Self {
        // Порядок карточек и свёрнутые колонки прошлого запуска: доска
        // откроется в том виде, в каком её оставили.
        let view = config.current_board_view();
        Self {
            config,
            myself: None,
            boards: Vec::new(),
            board: None,
            issues: Vec::new(),
            status: Status::Loading,
            selected: None,
            open: None,
            search_text: String::new(),
            searching: false,
            search_request: 0,
            board_issues: Vec::new(),
            page: 0,
            has_more: false,
            form: NewIssueForm::default(),
            dictionaries: Dictionaries::default(),
            notice: None,
            requested_images: std::collections::HashSet::new(),
            pending_moves: std::collections::HashMap::new(),
            move_form: None,
            drafts: HashMap::new(),
            link_dialog: LinkDialog::default(),
            preview: None,
            confirm_remove: None,
            sort: BoardSort::from_view(&view),
            collapsed: view.collapsed.into_iter().collect(),
            notifications: Vec::new(),
            notifications_open: false,
            organizations_error: None,
            cloud_searching: false,
            cloud_error: None,
            update: UpdateState::Idle,
            paste_request: 0,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Настройки для правки: интерфейс меняет их и просит сохранить.
    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.config
    }

    pub fn organization(&self) -> Option<&str> {
        self.config.selected.as_deref()
    }

    /// Сколько задач доски загружено в интерфейсе.
    ///
    /// MCP-сервер показывает это число, чтобы было понятно, насколько
    /// загруженный список отличается от полного. Во время поиска доска лежит
    /// в `board_issues`, иначе — в `issues`.
    pub fn board_loaded(&self) -> usize {
        self.board_cards().len()
    }

    /// Полный список карточек текущей доски.
    ///
    /// Во время поиска видимый `issues` содержит только результаты, а сама
    /// доска лежит в `board_issues`. Все правила «есть ли задача на доске» и
    /// «какая у неё карточка» должны смотреть сюда, а не на то, что сейчас
    /// показано в строке результатов.
    fn board_cards(&self) -> &[Issue] {
        if self.is_searching() {
            &self.board_issues
        } else {
            &self.issues
        }
    }

    fn board_cards_mut(&mut self) -> &mut Vec<Issue> {
        if self.is_searching() {
            &mut self.board_issues
        } else {
            &mut self.issues
        }
    }

    /// Применяет свежую карточку к обеим копиям доски.
    ///
    /// Во время поиска одна и та же задача может быть и в `board_issues`,
    /// и в результатах поиска. Обновить только видимую копию нельзя: после
    /// очистки строки вернулась бы старая версия карточки.
    fn replace_card(&mut self, issue: &Issue) {
        for cards in [&mut self.issues, &mut self.board_issues] {
            if let Some(card) = cards.iter_mut().find(|card| card.key == issue.key) {
                *card = issue.clone();
            }
        }
    }

    /// Добавляет только что созданную задачу в полный список доски.
    ///
    /// В результаты активного поиска её не подмешиваем: она там не искалась
    /// и может не совпадать с запросом. После очистки строки карточка уже
    /// будет на своём месте.
    fn add_created_issue(&mut self, issue: Issue) {
        if !self.issue_fits_board(&issue) {
            return;
        }
        let cards = self.board_cards_mut();
        if !cards.iter().any(|card| card.key == issue.key) {
            cards.insert(0, issue);
        }
    }

    /// Первые команды после запуска.
    ///
    /// Доска открывается сразу по номеру из настроек, не дожидаясь списка
    /// досок: список приходит параллельно и только уточняет название.
    pub fn startup(&mut self) -> Vec<Effect> {
        // Список организаций нужен и тогда, когда ни одна ещё не выбрана:
        // из него появляется первая. Проверку обновлений делаем сразу:
        // она не зависит от входа и не задерживает доску.
        let mut effects = vec![
            Effect::Worker(Command::LoadOrganizations),
            Effect::Worker(Command::CheckUpdate),
        ];

        let Some(organization) = self.config.selected().cloned() else {
            return effects;
        };

        effects.push(Effect::Worker(Command::SwitchOrganization(organization)));

        if let (Some(board_id), Some(name)) = (self.config.board, self.config.board_name.clone()) {
            effects.push(Effect::Worker(Command::LoadBoard { board_id, name }));
        }

        effects.push(Effect::Worker(Command::LoadBoards));
        effects.push(Effect::Worker(Command::LoadDictionaries));
        effects
    }

    /// Добавляет организацию и делает её текущей.
    pub fn add_organization(&mut self, organization: SavedOrganization) -> Vec<Effect> {
        self.config.add_organization(organization.clone());
        self.config.select(organization.id);
        vec![Effect::Persist]
    }

    /// Просит найти облачные организации; при необходимости worker сначала
    /// откроет браузерный вход в Yandex Cloud.
    pub fn find_cloud_organizations(&mut self) -> Vec<Effect> {
        if self.cloud_searching {
            return Vec::new();
        }
        self.cloud_searching = true;
        self.cloud_error = None;
        self.notice = Some("Открываю вход в Yandex Cloud…".to_owned());
        vec![Effect::Worker(Command::FindCloudOrganizations)]
    }

    /// Дополняет список найденными организациями и обновляет их названия.
    ///
    /// Организация могли переименовать, а вид (`bpf…` или числовой id)
    /// определяет заголовок для Трекера.
    fn merge_organizations(&mut self, found: Vec<FoundOrganization>) -> bool {
        let mut changed = false;

        for organization in found {
            let title = match organization.title.trim() {
                "" => organization.id.clone(),
                title => title.to_owned(),
            };

            match self
                .config
                .organizations
                .iter_mut()
                .find(|saved| saved.id == organization.id)
            {
                Some(saved) if saved.kind != organization.kind || saved.title != title => {
                    saved.kind = organization.kind;
                    saved.title = title;
                    changed = true;
                }
                Some(_) => {}
                None => {
                    self.config.organizations.push(SavedOrganization::new(
                        organization.id,
                        organization.kind,
                        title,
                    ));
                    changed = true;
                }
            }
        }

        changed
    }

    fn after_organizations(&mut self, changed: bool) -> Vec<Effect> {
        // Выбор пользователя не трогаем, но если не выбрано ничего, берём
        // первую организацию: иначе экран останется пустым.
        if self.config.selected().is_none() {
            if let Some(first) = self.config.organizations.first().cloned() {
                return self.switch_organization(first);
            }
        }

        if changed {
            return vec![Effect::Persist];
        }

        Vec::new()
    }

    fn apply_organizations(&mut self, found: Vec<FoundOrganization>) -> Vec<Effect> {
        let changed = self.merge_organizations(found);
        self.organizations_error = None;
        self.after_organizations(changed)
    }

    fn apply_cloud_organizations(&mut self, found: Vec<FoundOrganization>) -> Vec<Effect> {
        let changed = self.merge_organizations(found);
        self.cloud_searching = false;
        self.cloud_error = None;
        self.notice = Some("Облачные организации обновлены".to_owned());
        self.after_organizations(changed)
    }

    /// Реакция на событие фонового потока.
    pub fn on_event(&mut self, event: Event) -> Vec<Effect> {
        match event {
            Event::Myself(user) => {
                self.myself = Some(*user);
                Vec::new()
            }
            Event::MyAvatar(url) => {
                if let Some(me) = self.myself.as_mut() {
                    me.avatar_url = url;
                }
                self.avatar_effects()
            }
            Event::Organizations(organizations) => self.apply_organizations(organizations),
            Event::CloudOrganizations(organizations) => {
                self.apply_cloud_organizations(organizations)
            }
            Event::OrganizationsError(message) => {
                // Список организаций — удобство, а не условие работы: молча
                // остаёмся при том, что уже сохранено, и ждём ручного ввода.
                self.organizations_error = Some(message);
                Vec::new()
            }
            Event::CloudOrganizationsError(message) => {
                self.cloud_searching = false;
                self.cloud_error = Some(message);
                self.notice = Some("Облачные организации не получены".to_owned());
                Vec::new()
            }
            Event::Boards(boards) => {
                self.boards = boards;
                self.pick_board()
            }
            Event::Board {
                board,
                issues,
                has_more,
            } => {
                let board_id = board.id;
                let changed = self.board.as_ref().map(|known| known.id) != Some(board_id);
                self.board = Some(board);
                if changed {
                    // Другая доска: поиск к ней не относится.
                    self.search_text.clear();
                    self.searching = false;
                    self.search_request = self.search_request.wrapping_add(1);
                    self.board_issues.clear();
                }
                // Пока идёт поиск, свежий список доски ждёт в стороне:
                // результаты поиска затирать нельзя.
                if self.searching {
                    self.board_issues = issues;
                } else {
                    self.issues = issues;
                }
                self.status = Status::Ready;
                self.page = 1;
                self.has_more = has_more;

                // При переходе на другую доску открытая задача к ней не
                // относится. При перезагрузке той же доски панель остаётся.
                if changed {
                    // Несохранённый текст переезда не переживает: он уходит
                    // в черновики задачи.
                    self.remember_drafts();
                    self.open = None;
                    self.selected = None;
                    // Форма перехода принадлежит прежней доске: её статусов
                    // и задачи в новой уже нет.
                    self.move_form = None;
                    self.pending_moves.clear();
                    // У каждой доски свой порядок карточек и свой набор
                    // свёрнутых колонок: берём их из настроек.
                    if let Some(organization) = self.config.selected.clone() {
                        let view = self.config.board_view(&organization, board_id);
                        self.sort = BoardSort::from_view(&view);
                        self.collapsed = view.collapsed.into_iter().collect();
                    }
                }

                let mut effects = self.cover_effects();
                let prefetch_keys = self
                    .board_cards()
                    .iter()
                    .map(|issue| issue.key.clone())
                    .collect();
                effects.push(Effect::Worker(Command::Prefetch {
                    keys: prefetch_keys,
                }));
                effects
            }
            Event::BoardPage {
                board_id,
                page,
                issues,
                has_more,
            } => {
                // Страница пришла для прежней доски — не наше дело.
                if self.board.as_ref().map(|board| board.id) != Some(board_id) {
                    return Vec::new();
                }
                // Страницы приходят по порядку; запоздавшую или повторную
                // не применяем, иначе счётчик страниц поедет.
                if page != self.page + 1 {
                    return Vec::new();
                }
                // Догруженные задачи добавляем в конец, повторы пропускаем:
                // за время загрузки доска могла обновиться.
                let target = if self.searching {
                    &mut self.board_issues
                } else {
                    &mut self.issues
                };
                for issue in issues {
                    if !target.iter().any(|known| known.key == issue.key) {
                        target.push(issue);
                    }
                }
                self.page = page;
                self.has_more = has_more;
                self.status = Status::Ready;
                self.cover_effects()
            }
            Event::Links { key, links } => {
                if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                    open.links = Some(links);
                }
                Vec::new()
            }
            Event::CommentUpdated { key, comment } => {
                let Some(open) = self.open.as_mut().filter(|open| open.key == key) else {
                    return Vec::new();
                };

                let comment_id = comment.id.clone();
                let document = Arc::new(ft_wiki::parse(&comment.text));
                if let Some(comments) = open.comments.as_mut() {
                    if let Some(existing) = comments.iter_mut().find(|item| item.id == comment.id) {
                        *existing = comment;
                    }
                }
                open.comment_docs.insert(comment_id, document);
                open.editing_comment = None;
                open.comment_edit_draft.clear();
                self.notice = Some("Комментарий изменён".to_owned());
                // В тексте могли появиться новые картинки.
                self.inline_image_effects()
            }

            Event::WatchUpdate { issues } => self.apply_watch(issues),

            Event::AttachmentRemoved { key, attachment_id } => {
                let Some(open) = self.open.as_mut().filter(|open| open.key == key) else {
                    return Vec::new();
                };

                if let Some(list) = open.attachments.as_mut() {
                    list.retain(|attachment| attachment.id != attachment_id);
                }
                if self
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.attachment.id == attachment_id)
                {
                    self.preview = None;
                }

                self.notice = Some("Вложение удалено".to_owned());
                Vec::new()
            }

            Event::AttachmentSaved { name, path } => {
                self.notice = Some(format!("{name} сохранён: {}", path.display()));
                Vec::new()
            }

            Event::Pasted {
                request,
                key,
                attachments,
                failures,
            } => self.apply_paste(request, key, attachments, failures),

            Event::IssueSearch { request_id, issues } => {
                // Ответ на прежний запрос не показываем: пока он шёл, текст
                // мог смениться.
                if self.link_dialog.visible && request_id == self.link_dialog.search_request {
                    self.link_dialog.results = Some(rank_search(issues, &self.link_dialog.query));
                }
                Vec::new()
            }

            Event::LinkFailed(message) => {
                // Ошибку показываем и в диалоге: нижнюю строку легко
                // не заметить, а диалог без неё выглядит как «ничего
                // не произошло».
                if self.link_dialog.visible {
                    self.link_dialog.busy = false;
                    self.link_dialog.error = Some(message);
                } else {
                    self.status = Status::Failed(message);
                }
                Vec::new()
            }

            Event::LinkedIssueCreated { key, issue, link } => {
                let issue = *issue;
                let created = issue.key.clone();
                self.add_created_issue(issue);
                self.link_dialog = LinkDialog::default();

                match link {
                    Ok(link) => {
                        if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                            if let Some(links) = open.links.as_mut() {
                                if !links.iter().any(|item| item.id == link.id) {
                                    links.push(link);
                                }
                            }
                        }
                        self.status = Status::Ready;
                        self.notice = Some(format!("Задача {created} создана и связана"));
                    }
                    Err(message) => {
                        // Задача уже есть, поэтому диалог закрываем: повторное
                        // нажатие создало бы вторую такую же.
                        self.status = Status::Failed(format!(
                            "Задача {created} создана, но связь не добавлена: {message}"
                        ));
                    }
                }
                Vec::new()
            }

            Event::LinkReplaced { key, old_id, link } => {
                let Some(open) = self.open.as_mut().filter(|open| open.key == key) else {
                    return Vec::new();
                };

                if let Some(links) = open.links.as_mut() {
                    if let Some(existing) = links.iter_mut().find(|item| item.id == old_id) {
                        *existing = link;
                    } else {
                        links.push(link);
                    }
                }
                self.notice = Some("Тип связи изменён".to_owned());
                Vec::new()
            }

            Event::LinkAdded { key, link } => {
                let Some(open) = self.open.as_mut().filter(|open| open.key == key) else {
                    return Vec::new();
                };

                if let Some(links) = open.links.as_mut() {
                    if !links.iter().any(|item| item.id == link.id) {
                        links.push(link);
                    }
                }
                self.link_dialog = LinkDialog::default();
                self.notice = Some("Связь добавлена".to_owned());
                Vec::new()
            }

            Event::BoardSearch {
                board_id,
                request_id,
                issues,
            } => {
                // Результаты от прежней доски или от прежнего запроса не
                // показываем: они могли прийти уже после очистки строки.
                if self.board.as_ref().map(|board| board.id) != Some(board_id)
                    || request_id != self.search_request
                    || !self.searching
                {
                    return Vec::new();
                }

                self.issues = self.ranked_search(issues);
                self.status = Status::Ready;
                self.cover_effects()
            }

            Event::BoardRefreshed { board_id, issues } => {
                // Обновление могло начаться на прежней доске.
                if self.board.as_ref().map(|board| board.id) != Some(board_id) {
                    return Vec::new();
                }
                // Фоновый снимок мог успеть прочитать старый статус, пока
                // переход ждёт заполнения формы. Не даём ему вернуть карточку
                // назад: её место определяет незавершённое перемещение.
                let mut issues = issues;
                let optimistic: Vec<(IssueKey, EntityRef)> = self
                    .pending_moves
                    .keys()
                    .filter_map(|key| self.known_status(key).map(|status| (key.clone(), status)))
                    .collect();
                for issue in &mut issues {
                    if let Some((_, status)) = optimistic.iter().find(|(key, _)| key == &issue.key)
                    {
                        issue.status = status.clone();
                    }
                }
                // Колонки, открытая задача и прокрутка не трогаются.
                if self.searching {
                    self.board_issues = issues;
                } else {
                    self.issues = issues;
                }
                self.cover_effects()
            }
            Event::IssueOpened { issue, cached } => {
                self.apply_issue(*issue, cached);
                self.inline_image_effects()
            }
            Event::ExternalIssue { issue, created } => {
                self.upsert_board_issue(*issue, created);
                Vec::new()
            }
            Event::IssueExtras {
                key,
                comments,
                attachments,
                cached,
            } => {
                if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                    // Разбираем комментарии один раз здесь, а не в отрисовке.
                    open.comment_docs = comments
                        .iter()
                        .map(|comment| {
                            (comment.id.clone(), Arc::new(ft_wiki::parse(&comment.text)))
                        })
                        .collect();
                    open.comments = Some(comments);
                    open.attachments = Some(attachments);
                    if !cached {
                        open.validating = false;
                    }
                }
                self.inline_image_effects()
            }
            Event::IssueHistory { key, history } => {
                if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                    open.history = Some(history);
                }
                Vec::new()
            }
            Event::Saved { key, field, issue } => {
                self.apply_issue(*issue, false);
                self.save_confirmed(&key, field);
                // В сохранённом тексте могли появиться новые картинки:
                // раньше это делал обработчик `IssueOpened`.
                self.inline_image_effects()
            }
            Event::SaveFailed {
                key,
                field,
                message,
            } => {
                self.save_failed(&key, field, message);
                Vec::new()
            }
            Event::Cover { .. } => Vec::new(),
            Event::IssueMoved { key } => {
                self.pending_moves.remove(&key);
                if let Some(form) = self.move_form.take().filter(|form| form.key == key) {
                    self.notice = Some(format!(
                        "Задача {} переведена в «{}»",
                        form.key, form.target.display
                    ));
                }
                Vec::new()
            }
            Event::MoveNeedsFields {
                key,
                to_status,
                fields,
            } => {
                // Пока шёл запрос, пользователь мог отменить перенос или
                // утащить карточку в другой статус: старая форма не нужна.
                let still_pending = self.pending_moves.contains_key(&key);
                let target_is_current = self
                    .known_status(&key)
                    .is_some_and(|status| status.key == to_status);
                if !still_pending || !target_is_current {
                    return Vec::new();
                }
                if let (Some(previous), Some(target)) = (
                    self.pending_moves.get(&key).cloned(),
                    self.known_status(&key),
                ) {
                    self.move_form = Some(MoveForm::new(key, target, previous, &fields));
                }
                Vec::new()
            }
            Event::IssueCreated(issue) => {
                // Форма закрывается только по подтверждению сервера.
                self.form = NewIssueForm::default();
                self.notice = Some(match &issue {
                    Some(issue) => format!("Задача {} создана", issue.key),
                    None => "Задача создана".to_owned(),
                });

                // Карточку показываем сразу: в выборке доски новая задача
                // появляется только через пару секунд, а ждать не хочется.
                // Сверку с сервером поток сделает сам.
                if let Some(issue) = issue {
                    self.add_created_issue(*issue);
                }
                Vec::new()
            }
            Event::CommentAdded { key, comment } => {
                if let Some(open) = self.open.as_mut().filter(|open| open.key == key) {
                    open.comment_docs
                        .insert(comment.id.clone(), Arc::new(ft_wiki::parse(&comment.text)));
                    open.comments.get_or_insert_with(Vec::new).push(comment);
                    open.comment_draft.clear();
                    open.reply_to = None;
                    open.focus_comment = false;
                    if let Some(issue) = open.issue.as_mut() {
                        issue.comments_count += 1;
                    }
                }
                for cards in [&mut self.issues, &mut self.board_issues] {
                    if let Some(card) = cards.iter_mut().find(|card| card.key == key) {
                        card.comments_count += 1;
                    }
                }
                // Картинки нового комментария ещё не запрашивали.
                self.inline_image_effects()
            }
            Event::MoveFailed { key, message } => {
                // Возвращаем карточку туда, откуда её взяли.
                if let Some(previous) = self.pending_moves.remove(&key) {
                    self.set_status(&key, previous);
                }
                // Если ошибка пришла из формы обязательных полей, не теряем
                // введённое: остаёмся в форме и показываем причину рядом.
                // Следующая отправка снова займёт место в pending_moves.
                if let Some(form) = self.move_form.as_mut().filter(|form| form.key == key) {
                    form.busy = false;
                    form.error = Some(message.clone());
                }
                self.status = Status::Failed(message);
                Vec::new()
            }
            Event::Dictionaries {
                users,
                priorities,
                issue_types,
                queues,
            } => {
                self.dictionaries = Dictionaries {
                    users,
                    priorities,
                    issue_types,
                    queues,
                    loaded: true,
                };
                // Форму могли открыть до прихода справочников: выбранный
                // тогда тип больше не должен остаться, если он не подходит.
                if self.form.visible {
                    self.clear_unavailable_form_type();
                }
                Vec::new()
            }
            Event::UpdateAvailable { version } => {
                // Обновление не устанавливается само: пользователь решает,
                // когда перезапускать приложение.
                self.notice = Some(format!(
                    "Доступно обновление {version}: меню «⋯» → «Обновить»"
                ));
                self.update = UpdateState::Available(version);
                Vec::new()
            }
            Event::UpdateNotAvailable => {
                // Ответ на явную проверку: иначе нажатие выглядело бы как
                // «ничего не произошло».
                if self.update == UpdateState::Checking {
                    self.notice = Some("Обновлений нет".to_owned());
                }
                self.update = UpdateState::Idle;
                Vec::new()
            }
            Event::UpdateUnavailable { reason } => {
                // Запуск из исходников — обычное дело: молчим, но меню
                // честно говорит, почему обновлений не будет.
                self.update = UpdateState::Unavailable(reason);
                Vec::new()
            }
            Event::UpdateDownloading { version } => {
                self.update = UpdateState::Downloading(version);
                Vec::new()
            }
            Event::UpdateFailed { message } => {
                self.notice = Some(format!("Обновление не установлено: {message}"));
                self.update = UpdateState::Failed(message);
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

        self.replace_card(&issue);
    }

    /// Применяет задачу, изменившуюся вне интерфейса (MCP).
    ///
    /// Если карточки на доске ещё нет — например, задачу только что создали —
    /// она добавляется сразу, не дожидаясь следующего опроса сервера. На
    /// пустой доске новая задача показывается даже тогда, когда очередь ещё
    /// не с чем сравнить.
    fn upsert_board_issue(&mut self, issue: Issue, created: bool) {
        let fits = self.issue_fits_board(&issue);
        self.apply_issue(issue.clone(), false);

        let board_empty = self.board_cards().is_empty();
        if !fits && !(created && board_empty) {
            return;
        }

        let cards = self.board_cards_mut();
        if let Some(card) = cards.iter_mut().find(|card| card.key == issue.key) {
            *card = issue;
        } else {
            cards.insert(0, issue);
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
        vec![Effect::Worker(Command::LoadBoard { board_id, name })]
    }

    /// Переключение доски из шапки.
    pub fn switch_board(&mut self, board_id: u64, name: String) -> Vec<Effect> {
        self.cancel_move_form();
        self.config.board = Some(board_id);
        self.config.board_name = Some(name.clone());
        self.search_text.clear();
        self.searching = false;
        self.search_request = self.search_request.wrapping_add(1);
        self.board_issues.clear();
        self.page = 0;
        self.has_more = false;
        let mut effects = self.load_board(board_id, name);
        effects.push(Effect::Persist);
        effects
    }

    /// Ищет задачи доски по тексту.
    ///
    /// Ищем на сервере: так находятся и задачи, у которых совпадение только
    /// в комментариях или в описании, — их нет в загруженной доске.
    ///
    /// Каждому запросу даётся номер: ответ на прежний запрос мог прийти
    /// позже нового, и тогда его нужно отбросить, а не затирать доску.
    pub fn search(&mut self, text: &str) -> Vec<Effect> {
        self.search_text = text.to_owned();
        let text = text.trim().to_owned();

        let Some(board_id) = self.board.as_ref().map(|board| board.id) else {
            return Vec::new();
        };

        self.search_request = self.search_request.wrapping_add(1);
        let request_id = self.search_request;

        if text.is_empty() {
            // Возвращаем доску, только если её действительно прятали.
            if self.searching {
                self.searching = false;
                self.issues = std::mem::take(&mut self.board_issues);
            }
            return Vec::new();
        }

        if !self.searching {
            self.board_issues = self.issues.clone();
            self.searching = true;
        }

        self.status = Status::Loading;
        let keys = self.key_matches(&text);
        vec![Effect::Worker(Command::SearchBoard {
            board_id,
            text,
            keys,
            request_id,
        })]
    }

    /// Полные ключи задач доски для введённого номера.
    ///
    /// `Key:` в языке запросов Трекера сравнивает только точный ключ, поэтому
    /// «1362» само по себе не находит `BACKEND-1362`. Номер разрешаем по уже
    /// загруженной доске: карточка на экране есть, и пользователь ждёт её,
    /// а не пустой список.
    fn key_matches(&self, text: &str) -> Vec<IssueKey> {
        search_keys(text, &self.board_issues)
    }

    /// Показываются ли сейчас результаты поиска.
    pub fn is_searching(&self) -> bool {
        self.searching
    }

    /// Текст нижней строки окна.
    ///
    /// Ошибка важнее сообщения о прошлом действии: иначе провал сохранения
    /// заслонялся бы, например, «Ссылка скопирована» и выглядел бы как успех.
    pub fn status_line(&self) -> String {
        match (&self.status, &self.notice) {
            (Status::Failed(message), _) => format!("Ошибка: {message}"),
            (_, Some(notice)) => notice.clone(),
            (Status::Loading, _) => "Загрузка…".to_owned(),
            (Status::Ready, _) if self.searching => format!(
                "Найдено: {} по запросу «{}»",
                self.issues.len(),
                self.search_text.trim()
            ),
            (Status::Ready, _) => format!("Задач на доске: {}", self.issues.len()),
        }
    }

    /// Расставляет результаты поиска по важности совпадения.
    fn ranked_search(&self, issues: Vec<Issue>) -> Vec<Issue> {
        rank_search(issues, &self.search_text)
    }

    /// Перезагрузить экран целиком — как F5 в браузере.
    ///
    /// Доска приносит только карточки, поэтому отдельно перечитываем открытую
    /// задачу (вместе с комментариями и вложениями) и справочники: чаще всего
    /// устаревают именно они. Идущий поиск повторяем, иначе обновлённая доска
    /// осталась бы с прежними результатами. Черновики правки не трогаем:
    /// случайный F5 не должен стирать набранный текст.
    pub fn reload(&mut self) -> Vec<Effect> {
        let Some(board) = self.board.clone() else {
            return Vec::new();
        };

        self.notice = None;
        let mut effects = self.load_board(board.id, board.name);
        effects.push(Effect::Worker(Command::LoadDictionaries));

        if let Some(open) = &self.open {
            effects.push(Effect::Worker(Command::LoadIssue {
                key: open.key.clone(),
            }));
        }

        if self.searching {
            let text = self.search_text.clone();
            effects.extend(self.search(&text));
        }

        effects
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
        self.move_form = None;
        self.pending_moves.clear();
        self.search_text.clear();
        self.searching = false;
        self.search_request = self.search_request.wrapping_add(1);
        self.board_issues.clear();
        self.page = 0;
        self.has_more = false;
        // Порядок и свёрнутые колонки принадлежат доске прежней организации:
        // их применит загрузка новой.
        self.sort = BoardSort::default();
        self.collapsed.clear();
        self.requested_images.clear();
        // Ключи задач в другой организации могут совпадать, а тексты — нет.
        self.drafts.clear();
        self.config.open_issue = None;
        // Снимок наблюдения и уведомления привязаны к ключам задач, а они
        // в разных организациях совпадают. Иначе первая же проверка новой
        // организации сравнила бы задачи с чужими и прислала ложные события.
        self.config.watch.clear();
        self.config.last_watch = None;
        self.config.watch_version = 0;
        self.notifications.clear();
        self.notifications_open = false;
        self.status = Status::Loading;

        vec![
            Effect::Worker(Command::SwitchOrganization(organization)),
            Effect::Worker(Command::LoadBoards),
            Effect::Worker(Command::LoadDictionaries),
            Effect::Persist,
        ]
    }

    /// Ссылка на открытую задачу в веб-клиенте.
    pub fn open_issue_url(&self) -> Option<String> {
        let open = self.open.as_ref()?;
        Some(ft_core::issue_url(open.key.as_str()))
    }

    /// Открывает задачу: карточка с доски даёт мгновенный предпросмотр.
    pub fn open_issue(&mut self, key: IssueKey) -> Vec<Effect> {
        // Сообщение о прошлом действии больше не актуально.
        self.notice = None;
        // Диалог связи относился к прежней задаче: со сменой задачи он
        // потерял бы адресата.
        self.link_dialog = LinkDialog::default();

        let preview = self.issues.iter().find(|issue| issue.key == key).cloned();

        // Открытая задача переживает перезапуск: её видно сразу, как вкладку
        // в браузере.
        self.config.open_issue = Some(key.as_str().to_owned());
        self.selected = Some(key.clone());
        self.open = Some(OpenIssue::new(key.clone(), preview));

        // Черновик, оставшийся от прошлого открытия, возвращаем в редактор
        // со словами о том, что сервер его не видел.
        self.restore_drafts(&key);

        vec![Effect::Worker(Command::LoadIssue { key }), Effect::Persist]
    }

    /// Закрывает панель задачи и забывает её в настройках.
    ///
    /// Несохранённый текст не выбрасывается: он уходит в черновики задачи
    /// и вернётся в редактор при следующем открытии. Панель закрывают по «×»
    /// часто, и терять из-за этого набранное нельзя.
    pub fn close_issue(&mut self) -> Vec<Effect> {
        self.remember_drafts();
        self.open = None;
        self.selected = None;
        // Без открытой задачи связывать нечего: диалог не должен оставаться
        // на экране с неработающими кнопками.
        self.link_dialog = LinkDialog::default();

        if self.config.open_issue.take().is_some() {
            vec![Effect::Persist]
        } else {
            Vec::new()
        }
    }

    /// Складывает несохранённые тексты открытой задачи в черновики.
    fn remember_drafts(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };

        // Открытый и сразу закрытый редактор черновика не создаёт: текст
        // должен отличаться от серверного.
        let title = open.title_draft.trim();
        let title = (!title.is_empty()
            && open
                .issue
                .as_ref()
                .is_none_or(|issue| title != issue.summary.trim()))
        .then(|| title.to_owned());

        let description = open.description_draft.trim();
        let description = (!description.is_empty()
            && open
                .issue
                .as_ref()
                .is_none_or(|issue| description != issue.description.trim()))
        .then(|| description.to_owned());

        if title.is_none() && description.is_none() {
            return;
        }

        let key = open.key.clone();
        let draft = self.drafts.entry(key).or_default();
        if title.is_some() {
            draft.title = title;
        }
        if description.is_some() {
            draft.description = description;
        }
    }

    /// Возвращает черновик задачи в редактор.
    fn restore_drafts(&mut self, key: &IssueKey) {
        let Some(draft) = self.drafts.get(key).cloned() else {
            return;
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };

        if let Some(title) = draft.title {
            open.title_editing = true;
            open.title_draft = title;
            open.title_state = FieldState::Failed(UNSAVED_DRAFT.to_owned());
        }
        if let Some(description) = draft.description {
            open.description_editing = true;
            open.description_draft = description;
            open.description_state = FieldState::Failed(UNSAVED_DRAFT.to_owned());
        }
    }

    /// Убирает черновик поля: правка сделана или отменена.
    fn drop_draft(&mut self, key: &IssueKey, field: SavedField) {
        let Some(draft) = self.drafts.get_mut(key) else {
            return;
        };

        match field {
            SavedField::Title => draft.title = None,
            SavedField::Description => draft.description = None,
        }

        let empty = draft.is_empty();
        if empty {
            self.drafts.remove(key);
        }
    }

    /// Сервер подтвердил правку: только теперь редактор закрывается.
    fn save_confirmed(&mut self, key: &IssueKey, field: SavedField) {
        let mut typed_while_saving = false;

        if let Some(open) = self.open.as_mut().filter(|open| &open.key == key) {
            match field {
                SavedField::Title => {
                    // Пока запрос летел, текст могли дополнить: сервер видел
                    // предыдущую версию, и закрывать редактор нельзя —
                    // дописанное ещё не сохранено.
                    typed_while_saving = open.title_draft != open.title_sent;
                    open.title_state = FieldState::Idle;
                    if !typed_while_saving {
                        open.title_editing = false;
                        open.title_draft.clear();
                    }
                }
                SavedField::Description => {
                    typed_while_saving = open.description_draft != open.description_sent;
                    open.description_state = FieldState::Idle;
                    if !typed_while_saving {
                        open.description_editing = false;
                        open.description_draft.clear();
                    }
                }
            }
        }

        if typed_while_saving {
            self.notice = Some("Сохранено; новый текст в поле ещё не отправлен".to_owned());
        } else {
            self.drop_draft(key, field);
        }

        // Успешная запись значит, что связь есть: прошлая ошибка больше не
        // актуальна и не должна занимать нижнюю строку.
        if matches!(self.status, Status::Failed(_)) {
            self.status = Status::Ready;
        }
    }

    /// Сохранить не удалось: текст остаётся в редакторе, ошибка — у поля.
    ///
    /// Если правку успели отменить, возвращать нечего: черновика уже нет,
    /// и остаётся только строка состояния.
    fn save_failed(&mut self, key: &IssueKey, field: SavedField, message: String) {
        if let Some(open) = self.open.as_mut().filter(|open| &open.key == key) {
            match field {
                SavedField::Title if !open.title_draft.trim().is_empty() => {
                    open.title_editing = true;
                    open.title_state = FieldState::Failed(message.clone());
                }
                SavedField::Description if !open.description_draft.trim().is_empty() => {
                    open.description_editing = true;
                    open.description_state = FieldState::Failed(message.clone());
                }
                _ => {}
            }
        }

        self.status = Status::Failed(message);
    }

    /// Начинает правку заголовка.
    ///
    /// Если у задачи остался черновик (панель закрыли, не сохранив), правим
    /// его, а не серверный текст: иначе черновик считался бы пропавшим.
    pub fn start_title_edit(&mut self) {
        let Some(key) = self.open.as_ref().map(|open| open.key.clone()) else {
            return;
        };
        let draft = self.drafts.get(&key).and_then(|draft| draft.title.clone());

        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(issue) = &open.issue else {
            return;
        };

        match draft {
            Some(text) => {
                open.title_draft = text;
                open.title_state = FieldState::Failed(UNSAVED_DRAFT.to_owned());
            }
            None => {
                open.title_draft = issue.summary.clone();
                open.title_state = FieldState::Idle;
            }
        }
        open.title_editing = true;
    }

    pub fn cancel_title_edit(&mut self) {
        let Some(key) = self.open.as_ref().map(|open| open.key.clone()) else {
            return;
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };

        // Пока запрос в пути, отменять нечего: текст уже улетел, а ответ
        // придёт всё равно. Кнопка «Отмена» в это время недоступна.
        if open.title_state.is_saving() {
            return;
        }

        open.title_editing = false;
        open.title_draft.clear();
        open.title_state = FieldState::Idle;
        self.drop_draft(&key, SavedField::Title);
    }

    /// Отправляет новый заголовок на сохранение.
    ///
    /// Редактор не закрывается: он ждёт подтверждения сервера. При ошибке
    /// текст остаётся на месте — иначе правка терялась бы молча.
    pub fn save_title(&mut self, summary: String) -> Vec<Effect> {
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };

        if open.title_state.is_saving() || summary.trim().is_empty() {
            return Vec::new();
        }

        let key = open.key.clone();
        open.title_draft = summary.clone();
        open.title_sent = summary.clone();
        open.title_editing = true;
        open.title_state = FieldState::Saving;

        // Место в нижней строке занимает состояние правки: прошлое
        // сообщение к ней уже не относится.
        self.notice = None;

        vec![Effect::Worker(Command::SetSummary { key, summary })]
    }

    /// Статусы текущей доски в порядке колонок: из них панель задачи
    /// предлагает перевести задачу, не таща карточку через всю доску.
    pub fn board_statuses(&self) -> Vec<EntityRef> {
        let Some(board) = &self.board else {
            return Vec::new();
        };

        let mut statuses: Vec<EntityRef> = Vec::new();
        for status in board
            .columns
            .iter()
            .flat_map(|column| column.statuses.iter())
        {
            if !statuses.iter().any(|known| known.key == status.key) {
                statuses.push(status.clone());
            }
        }
        statuses
    }

    /// Известный статус задачи: из карточки на доске или из открытой панели.
    fn known_status(&self, key: &IssueKey) -> Option<EntityRef> {
        self.board_cards()
            .iter()
            .find(|issue| &issue.key == key)
            .map(|issue| issue.status.clone())
            .or_else(|| {
                self.open
                    .as_ref()
                    .filter(|open| &open.key == key)
                    .and_then(|open| open.issue.as_ref())
                    .map(|issue| issue.status.clone())
            })
    }

    /// Перетаскивание карточки в зону статуса или выбор статуса в панели.
    ///
    /// Карточка переезжает сразу, не дожидаясь ответа сервера: иначе
    /// перетаскивание ощущалось бы как зависание. Если сервер откажет,
    /// [`Event::MoveFailed`] вернёт её на место.
    ///
    /// Задача может быть открыта и без своей карточки на доске — например,
    /// из уведомления; тогда текущий статус берём из открытой панели.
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

        let current_status = self.known_status(key);

        let Some(current_status) = current_status else {
            return Vec::new();
        };

        // Карточка уже в этой зоне — делать нечего.
        if current_status.key == target.key {
            return Vec::new();
        }

        self.pending_moves.insert(key.clone(), current_status);
        self.set_status(key, target.clone());

        vec![Effect::Worker(Command::MoveIssue {
            key: key.clone(),
            to_status: target.key,
            fields: None,
        })]
    }

    /// Закрывает форму обязательных полей и возвращает карточку на место.
    ///
    /// Пока запрос перехода в пути, отменять нечего: результат всё равно
    /// придёт, и форма должна дождаться его.
    pub fn cancel_move_form(&mut self) {
        let Some(form) = self.move_form.take() else {
            return;
        };
        if form.busy {
            self.move_form = Some(form);
            return;
        }
        self.pending_moves.remove(&form.key);
        self.set_status(&form.key, form.previous);
    }

    /// Отправляет переход с заполненными обязательными полями.
    ///
    /// Пока обязательные поля пусты, запрос не уходит: иначе Трекер снова
    /// ответит 422. Повторное нажатие во время запроса тоже ничего не шлёт.
    pub fn submit_move_form(&mut self) -> Vec<Effect> {
        let (key, target, previous, fields) = {
            let Some(form) = self.move_form.as_mut() else {
                return Vec::new();
            };
            if form.busy {
                return Vec::new();
            }
            let Some(fields) = form.payload() else {
                form.error = Some("Заполните обязательные поля".to_owned());
                return Vec::new();
            };
            form.busy = true;
            form.error = None;
            (
                form.key.clone(),
                form.target.clone(),
                form.previous.clone(),
                fields,
            )
        };

        // После неудачной попытки форма осталась открытой, а карточка уже
        // вернулась на место. Повторная отправка снова делает её целевой,
        // чтобы подтверждение или новая ошибка обработались одинаково.
        self.pending_moves.insert(key.clone(), previous);
        self.set_status(&key, target);
        self.status = Status::Ready;
        let to_status = self
            .known_status(&key)
            .map(|status| status.key)
            .unwrap_or_default();
        vec![Effect::Worker(Command::MoveIssue {
            key,
            to_status,
            fields: Some(fields),
        })]
    }

    /// Меняет статус задачи и в списке, и в открытой панели.
    fn set_status(&mut self, key: &IssueKey, status: EntityRef) {
        for cards in [&mut self.issues, &mut self.board_issues] {
            if let Some(issue) = cards.iter_mut().find(|issue| &issue.key == key) {
                issue.status = status.clone();
            }
        }
        if let Some(open) = self.open.as_mut().filter(|open| &open.key == key) {
            if let Some(issue) = open.issue.as_mut() {
                issue.status = status;
            }
        }
    }

    /// Типы задач, доступные в очереди, которую сейчас заполняет форма.
    pub fn form_issue_types(&self) -> &[EntityRef] {
        self.dictionaries.issue_types_for_queue(&self.form.queue)
    }

    /// Сбрасывает выбранный тип, если он не подходит к новой очереди.
    ///
    /// Пользователь может сначала выбрать тип, а потом исправить очередь:
    /// оставлять недопустимый тип в форме нельзя, иначе создание упадёт.
    pub fn clear_unavailable_form_type(&mut self) {
        if self.form.issue_type.is_empty() {
            return;
        }
        let available = self.form_issue_types();
        // Справочники могли ещё не приехать: пустой список — это «не знаем»,
        // а не «типов нет», и стирать выбор пользователя нельзя.
        if available.is_empty()
            || available
                .iter()
                .any(|kind| kind.key == self.form.issue_type)
        {
            return;
        }
        self.form.issue_type.clear();
    }

    /// Показывает форму новой задачи.
    pub fn open_new_issue(&mut self) {
        // По умолчанию подставляем очередь текущей доски: чаще всего задачу
        // создают там, где сейчас смотрят.
        let queue = self
            .board_cards()
            .iter()
            .find_map(|issue| issue.queue.as_ref().map(|queue| queue.key.clone()))
            .unwrap_or_default();
        self.form = NewIssueForm {
            visible: true,
            queue,
            ..NewIssueForm::default()
        };
    }

    pub fn close_new_issue(&mut self) {
        self.form = NewIssueForm::default();
    }

    /// Отправляет новую задачу на создание.
    ///
    /// Проверки до запроса: без заголовка Трекер откажет, а в чужую очередь
    /// писать нельзя — об этом лучше сказать сразу.
    pub fn submit_new_issue(&mut self) -> Vec<Effect> {
        let summary = self.form.summary.trim().to_owned();
        let queue = self.form.queue.trim().to_owned();

        if summary.is_empty() {
            self.notice = Some("Нужен заголовок задачи".to_owned());
            return Vec::new();
        }
        if queue.is_empty() {
            self.notice = Some("Нужна очередь".to_owned());
            return Vec::new();
        }
        let available = self.form_issue_types();
        if !self.form.issue_type.is_empty()
            && !available.is_empty()
            && !available
                .iter()
                .any(|kind| kind.key == self.form.issue_type)
        {
            self.notice = Some(format!("Тип задачи недоступен в очереди {queue}"));
            return Vec::new();
        }

        let mut draft = NewIssue::new(queue, summary);
        if !self.form.description.trim().is_empty() {
            draft = draft.description(self.form.description.trim().to_owned());
        }
        if !self.form.issue_type.is_empty() {
            draft = draft.issue_type(self.form.issue_type.clone());
        }
        if !self.form.priority.is_empty() {
            draft = draft.priority(self.form.priority.clone());
        }
        if !self.form.assignee.is_empty() {
            draft = draft.assignee(self.form.assignee.clone());
        }
        if !self.form.deadline.trim().is_empty() {
            draft = draft.deadline(self.form.deadline.trim().to_owned());
        }

        vec![Effect::Worker(Command::CreateIssue { draft })]
    }

    /// Отправляет комментарий к открытой задаче.
    pub fn submit_comment(&mut self) -> Vec<Effect> {
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.is_uploading(&DraftTarget::NewComment))
        {
            self.notice = Some("Дождитесь загрузки вложения".to_owned());
            return Vec::new();
        }

        let Some(open) = &self.open else {
            return Vec::new();
        };

        let text = open.comment_draft.trim().to_owned();
        if text.is_empty() {
            return Vec::new();
        }

        let key = open.key.clone();
        let summonees = comment_summonees(&text, open.reply_to.as_ref(), &self.dictionaries.users);
        vec![Effect::Worker(Command::AddComment {
            key,
            text,
            summonees,
        })]
    }

    /// Цитирует комментарий в поле нового ответа.
    ///
    /// Автор исходного комментария запоминается: при отправке его идентификатор
    /// уйдёт в `summonees`, и Трекер пришлёт ему уведомление.
    pub fn reply_to_comment(&mut self, comment_id: &str) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(comment) = open
            .comments
            .as_ref()
            .and_then(|comments| comments.iter().find(|comment| comment.id == comment_id))
            .cloned()
        else {
            return;
        };

        let quote = reply_quote(&comment);
        let draft = open.comment_draft.trim_end();
        open.comment_draft = if draft.is_empty() {
            format!("{quote}\n")
        } else {
            format!("{quote}\n{draft}")
        };
        open.reply_to = Some(ReplyTarget {
            comment_id: comment.id.clone(),
            author_id: comment
                .author
                .as_ref()
                .map(|author| author.id.clone())
                .unwrap_or_default(),
        });
        open.focus_comment = true;
        open.editing_comment = None;
    }

    /// Начинает правку комментария.
    pub fn start_comment_edit(&mut self, comment_id: &str, text: &str) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.editing_comment = Some(comment_id.to_owned());
        open.comment_edit_draft = text.to_owned();
    }

    pub fn cancel_comment_edit(&mut self) {
        let Some(comment_id) = self
            .open
            .as_ref()
            .and_then(|open| open.editing_comment.clone())
        else {
            return;
        };
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.is_uploading(&DraftTarget::Comment(comment_id)))
        {
            self.notice = Some("Дождитесь загрузки вложения".to_owned());
            return;
        }

        let Some(open) = self.open.as_mut() else {
            return;
        };
        open.editing_comment = None;
        open.comment_edit_draft.clear();
    }

    /// Сохраняет изменённый комментарий.
    pub fn save_comment_edit(&mut self) -> Vec<Effect> {
        let Some(comment_id) = self
            .open
            .as_ref()
            .and_then(|open| open.editing_comment.clone())
        else {
            return Vec::new();
        };
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.is_uploading(&DraftTarget::Comment(comment_id.clone())))
        {
            self.notice = Some("Дождитесь загрузки вложения".to_owned());
            return Vec::new();
        }

        let Some(open) = &self.open else {
            return Vec::new();
        };
        let text = open.comment_edit_draft.trim().to_owned();
        if text.is_empty() {
            self.notice = Some("Комментарий не может быть пустым".to_owned());
            return Vec::new();
        }

        let key = open.key.clone();
        let summonees = comment_summonees(&text, None, &self.dictionaries.users);
        vec![Effect::Worker(Command::EditComment {
            key,
            comment_id,
            text,
            summonees,
        })]
    }

    /// Начинает загрузку вставленного из буфера обмена.
    ///
    /// Ссылка на вложение появляется в тексте только по ответу сервера:
    /// адрес вложения выдаёт Трекер. Позиция каретки запоминается, чтобы
    /// вставка не уехала в конец, пока файл загружается.
    pub fn paste_into(
        &mut self,
        target: DraftTarget,
        at: usize,
        paste: crate::clipboard::Paste,
    ) -> Vec<Effect> {
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };
        let key = open.key.clone();

        self.paste_request = self.paste_request.wrapping_add(1);
        let request = self.paste_request;
        open.uploads.push(PendingPaste {
            request,
            target: target.clone(),
            at,
        });
        self.notice = Some("Загружаю вложение…".to_owned());

        vec![Effect::Worker(Command::UploadPaste {
            request,
            key,
            paste,
        })]
    }

    /// Вставляет ссылки на загруженные вложения в тот черновик, откуда
    /// нажимали Ctrl+V.
    fn apply_paste(
        &mut self,
        request: u64,
        key: IssueKey,
        attachments: Vec<Attachment>,
        failures: Vec<String>,
    ) -> Vec<Effect> {
        let Some(open) = self.open.as_mut().filter(|open| open.key == key) else {
            return Vec::new();
        };
        let Some(index) = open
            .uploads
            .iter()
            .position(|pending| pending.request == request)
        else {
            return Vec::new();
        };
        let pending = open.uploads.remove(index);

        let inserted = if attachments.is_empty() {
            0
        } else {
            let block = attachments
                .iter()
                .map(Attachment::reference)
                .collect::<Vec<_>>()
                .join("\n\n");
            match draft_mut(open, &pending.target) {
                Some(draft) => {
                    insert_block(draft, pending.at, &block);
                    attachments.len()
                }
                None => 0,
            }
        };

        if let Some(list) = open.attachments.as_mut() {
            for attachment in &attachments {
                if !list.iter().any(|known| known.id == attachment.id) {
                    list.push(attachment.clone());
                }
            }
        }

        let mut message = match (inserted, failures.is_empty()) {
            (0, true) => "В буфере не было файлов".to_owned(),
            (1, true) => "Вложение добавлено".to_owned(),
            (count, true) => format!("Вложений добавлено: {count}"),
            (0, false) => format!("Не загрузилось: {}", failures.join("; ")),
            (count, false) => format!(
                "Вложений добавлено: {count}; не загрузилось: {}",
                failures.join("; ")
            ),
        };
        if !attachments.is_empty() && inserted == 0 {
            message = "Вложение загружено, но поле уже закрыто: ссылка не добавлена".to_owned();
            if !failures.is_empty() {
                message.push_str(&format!("; не загрузилось: {}", failures.join("; ")));
            }
        }
        self.notice = Some(message);

        // Миниатюра нового вложения должна появиться в списке сразу.
        self.inline_image_effects()
    }

    /// Открывает окно просмотра вложения.
    pub fn open_preview(&mut self, attachment: &Attachment) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };

        self.preview = Some(AttachmentPreview {
            issue: open.key.clone(),
            attachment: attachment.clone(),
        });

        // Крупная картинка нужна только в превью: в плитке хватает миниатюры.
        if !attachment.is_image() {
            return Vec::new();
        }

        let key = crate::attachments::full_image_key(&open.key, &attachment.id);
        if !self.requested_images.insert(key.clone()) {
            return Vec::new();
        }

        vec![Effect::Worker(Command::LoadImage {
            key,
            url: attachment.content_url.clone(),
        })]
    }

    /// Закрывает окно просмотра.
    pub fn close_preview(&mut self) {
        self.preview = None;
    }

    /// Спрашивает подтверждение удаления вложения.
    pub fn ask_remove_attachment(&mut self, attachment: &Attachment) {
        self.confirm_remove = Some(attachment.clone());
    }

    /// Удаляет вложение после подтверждения.
    pub fn remove_attachment(&mut self) -> Vec<Effect> {
        let Some(attachment) = self.confirm_remove.take() else {
            return Vec::new();
        };
        let Some(open) = &self.open else {
            return Vec::new();
        };

        vec![Effect::Worker(Command::RemoveAttachment {
            key: open.key.clone(),
            attachment_id: attachment.id.clone(),
        })]
    }

    /// Скачивает вложение в выбранный файл.
    pub fn download_attachment(
        &mut self,
        attachment: &Attachment,
        path: std::path::PathBuf,
    ) -> Vec<Effect> {
        vec![Effect::Worker(Command::DownloadAttachment {
            name: attachment.name.clone(),
            url: attachment.content_url.clone(),
            path,
        })]
    }

    /// Кто встречается на доске: исполнители и авторы задач.
    ///
    /// По этому набору список исполнителей сначала показывает тех, кто здесь
    /// действительно работает, а не всех сотрудников организации.
    pub fn active_users(&self) -> std::collections::HashSet<String> {
        let mut active = std::collections::HashSet::new();
        for issue in self.board_cards() {
            if let Some(user) = &issue.assignee {
                active.insert(user.id.clone());
            }
        }
        active
    }

    /// Выбирает критерий сортировки; повторный выбор переключает направление.
    ///
    /// Порядок сразу уходит в настройки: перезапуск должен открыть доску
    /// отсортированной так же.
    pub fn set_sort(&mut self, key: SortKey) -> Vec<Effect> {
        if self.sort.key == key {
            self.sort.descending = !self.sort.descending;
        } else {
            self.sort = BoardSort {
                key,
                descending: false,
            };
        }
        self.remember_board_view()
    }

    /// Переключает направление сортировки.
    pub fn toggle_sort_direction(&mut self) -> Vec<Effect> {
        self.sort.descending = !self.sort.descending;
        self.remember_board_view()
    }

    /// Сворачивает или разворачивает колонку доски.
    ///
    /// Состояние относится к текущей доске и сохраняется сразу: свернуть
    /// ненужные колонки достаточно один раз.
    pub fn set_column_collapsed(&mut self, column_id: &str, collapsed: bool) -> Vec<Effect> {
        let changed = if collapsed {
            self.collapsed.insert(column_id.to_owned())
        } else {
            self.collapsed.remove(column_id)
        };
        if !changed {
            return Vec::new();
        }
        self.remember_board_view()
    }

    /// Запоминает состояние отображения текущей доски в настройках.
    ///
    /// Без выбранной доски писать некуда: но вид меняют только тогда, когда
    /// доска уже открыта, поэтому в интерфейсе этот случай не встречается.
    fn remember_board_view(&mut self) -> Vec<Effect> {
        let (Some(organization), Some(board)) = (self.config.selected.clone(), self.config.board)
        else {
            return Vec::new();
        };

        let mut view = self.config.board_view(&organization, board);
        self.sort.write_to(&mut view);
        view.collapsed = self.collapsed.iter().cloned().collect();
        // Порядок колонок в файле не важен, но стабильный список проще читать.
        view.collapsed.sort();
        self.config.remember_board_view(view);

        vec![Effect::Persist]
    }

    /// Задачи доски в порядке сортировки.
    pub fn sorted_issues(&self) -> Vec<Issue> {
        let mut issues = self.issues.clone();
        let descending = self.sort.descending;

        issues.sort_by(|left, right| match self.sort.key {
            SortKey::Created => compare_moments(left.created_at, right.created_at, descending),
            SortKey::Updated => compare_moments(left.updated_at, right.updated_at, descending),
            SortKey::Priority => {
                let ordering = priority_rank(left).cmp(&priority_rank(right));
                if descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            }
        });

        issues
    }

    /// Задачи в том порядке, в каком они показываются на доске.
    ///
    /// Результаты поиска сохраняют порядок по важности совпадения: их
    /// расставил поиск, и пересортировка по дате спрятала бы лучшее совпадение
    /// в середину списка.
    pub fn displayed_issues(&self) -> Vec<Issue> {
        if self.searching {
            self.issues.clone()
        } else {
            self.sorted_issues()
        }
    }

    /// Сколько уведомлений ещё не прочитано.
    pub fn unread_notifications(&self) -> usize {
        self.notifications.iter().filter(|item| item.unread).count()
    }

    /// Спрашивает у GitHub, вышла ли новая версия.
    ///
    /// Повторное нажатие во время проверки или скачивания ничего не делает:
    /// второй запрос ничего не уточнит, а сеть займёт зря.
    pub fn check_updates(&mut self) -> Vec<Effect> {
        if matches!(
            self.update,
            UpdateState::Checking | UpdateState::Downloading(_)
        ) {
            return Vec::new();
        }

        self.update = UpdateState::Checking;
        vec![Effect::Worker(Command::CheckUpdate)]
    }

    /// Скачивает обновление и перезапускает приложение.
    ///
    /// Настройки сохраняются до перезапуска: установка закрывает процесс,
    /// и всё, что не успело лечь на диск, пропало бы.
    pub fn install_update(&mut self) -> Vec<Effect> {
        let UpdateState::Available(version) = self.update.clone() else {
            return Vec::new();
        };

        self.update = UpdateState::Downloading(version);
        vec![Effect::Persist, Effect::Worker(Command::InstallUpdate)]
    }

    /// Просит проверить изменения в задачах, где я исполнитель или наблюдатель.
    pub fn check_watch(&mut self) -> Vec<Effect> {
        let since = self
            .config
            .last_watch
            .clone()
            .unwrap_or_else(|| watch_moment(chrono::Local::now() - chrono::Duration::hours(1)));
        vec![Effect::Worker(Command::CheckWatch { since })]
    }

    /// Сравнивает пришедшие задачи со снимком и делает уведомления.
    ///
    /// Первая проверка только запоминает состояние: иначе при первом запуске
    /// посыпались бы уведомления обо всех старых изменениях.
    ///
    /// Снимок дополняется, а не заменяется ответом проверки. Запрос отдаёт
    /// только задачи, изменённые за последнее окно, поэтому при замене задача,
    /// которую правили после паузы в опросе, выглядела бы новой — и любое
    /// изменение приходило бы как «Вам назначили задачу». Именно так и было.
    pub fn apply_watch(&mut self, issues: Vec<Issue>) -> Vec<Effect> {
        // Снимок старого формата не годится для сравнения: в нём нет половины
        // полей. Такой ответ, как и первый, только запоминаем.
        let rearm =
            self.config.last_watch.is_none() || self.config.watch_version < WATCH_SNAPSHOT_VERSION;
        let me = self.myself.as_ref().map(|user| user.id.clone());

        let previous: HashMap<String, WatchedIssue> = if rearm {
            // Снимок другой версии не годится и как основа: в нём нет полей,
            // о которых снимок этой версии знает, и они выглядели бы новыми.
            HashMap::new()
        } else {
            self.config
                .watch
                .iter()
                .cloned()
                .map(|item| (item.key.clone(), item))
                .collect()
        };

        let mut fresh = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Vec::with_capacity(issues.len() + previous.len());

        for issue in &issues {
            let key = issue.key.as_str().to_owned();
            if !rearm {
                match previous.get(&key) {
                    Some(old) => {
                        for text in watch_changes(old, issue, me.as_deref()) {
                            fresh.push(notification(issue, &text));
                        }
                    }
                    None => {
                        // Задачи в снимке не было: известно только, что она
                        // попала в мои. Что именно изменилось, Трекер не
                        // рассказывает — канала событий у него нет.
                        let text = if is_mine(issue, me.as_deref()) {
                            "Вам назначили задачу"
                        } else {
                            "Изменения в задаче"
                        };
                        fresh.push(notification(issue, text));
                    }
                }
            }
            seen.insert(key);
            next.push(watched(issue));
        }

        // Задачи, которых не было в ответе, остаются в снимке: их состояние
        // по-прежнему нужно, чтобы следующее изменение получило верный вид.
        if !rearm {
            for old in &self.config.watch {
                if !seen.contains(&old.key) {
                    next.push(old.clone());
                }
            }
        }
        // Свежие в начале списка: при переполнении уходят давно не попадавшиеся
        // задачи, а не те, что изменились только что.
        next.truncate(WATCH_SNAPSHOT_LIMIT);

        // Новые сверху, старые не копим бесконечно.
        fresh.append(&mut self.notifications);
        fresh.truncate(50);
        self.notifications = fresh;

        self.config.watch = next;
        self.config.watch_version = WATCH_SNAPSHOT_VERSION;
        self.config.last_watch = Some(watch_moment(
            chrono::Local::now() - chrono::Duration::minutes(10),
        ));

        vec![Effect::Persist]
    }

    /// Помечает уведомления прочитанными.
    pub fn read_notifications(&mut self) {
        for item in &mut self.notifications {
            item.unread = false;
        }
    }

    /// Убирает все уведомления и вместе с ними счётчик непрочитанных.
    pub fn clear_notifications(&mut self) {
        self.notifications.clear();
    }

    /// Открывает задачу из уведомления и убирает отметку «новое».
    pub fn open_notification(&mut self, index: usize) -> Vec<Effect> {
        let Some(item) = self.notifications.get_mut(index) else {
            return Vec::new();
        };
        item.unread = false;
        let key = item.key.clone();
        self.notifications_open = false;
        self.open_issue(key)
    }

    /// Открывает диалог добавления связи.
    pub fn open_link_dialog(&mut self) {
        let queue = self
            .board_cards()
            .iter()
            .find_map(|issue| issue.queue.as_ref().map(|queue| queue.key.clone()))
            .unwrap_or_default();

        self.link_dialog = LinkDialog {
            visible: true,
            queue,
            ..LinkDialog::default()
        };
    }

    pub fn close_link_dialog(&mut self) {
        self.link_dialog.visible = false;
    }

    /// Ищет задачу для связи по всей организации.
    ///
    /// Логика та же, что у поиска над доской: в запрос входят заголовок,
    /// описание, комментарии, исполнитель и ключ, а введённый номер модель
    /// разрешает в полный ключ по загруженным карточкам. Так «1380» находит
    /// `BACKEND-1380`, хотя трекерный `Key:` понимает только полный ключ.
    pub fn search_for_link(&mut self, text: &str) -> Vec<Effect> {
        self.link_dialog.query = text.to_owned();
        self.link_dialog.error = None;
        let text = text.trim().to_owned();

        self.link_dialog.search_request = self.link_dialog.search_request.wrapping_add(1);

        if text.is_empty() {
            self.link_dialog.results = None;
            self.link_dialog.selected = None;
            return Vec::new();
        }

        self.link_dialog.results = None;
        self.link_dialog.selected = None;
        let keys = self.link_search_keys(&text);
        vec![Effect::Worker(Command::SearchIssues {
            text,
            keys,
            request_id: self.link_dialog.search_request,
        })]
    }

    /// Полные ключи задач, уже загруженных на доску, для введённого номера.
    fn link_search_keys(&self, text: &str) -> Vec<IssueKey> {
        // Во время поиска по доске полный список лежит в `board_issues`,
        // а `issues` — это результаты. Для номера нужен полный список.
        let loaded = if self.searching {
            &self.board_issues
        } else {
            &self.issues
        };
        search_keys(text, loaded)
    }

    /// Выбирает найденную задачу.
    pub fn pick_link_issue(&mut self, key: &IssueKey) {
        self.link_dialog.selected = Some(key.clone());
    }

    /// Связывает открытую задачу с выбранной.
    pub fn submit_link_find(&mut self) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let Some(target) = self.link_dialog.selected.clone() else {
            self.link_dialog.error = Some("Выберите задачу из списка".to_owned());
            return Vec::new();
        };

        let key = open.key.clone();
        let relationship = self.link_dialog.relationship.clone();
        self.link_dialog.busy = true;
        self.link_dialog.error = None;
        vec![Effect::Worker(Command::AddLink {
            key,
            relationship,
            target: target.as_str().to_owned(),
        })]
    }

    /// Создаёт новую задачу и сразу связывает её с открытой.
    pub fn submit_link_create(&mut self) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };

        let summary = self.link_dialog.summary.trim().to_owned();
        let queue = self.link_dialog.queue.trim().to_owned();

        if summary.is_empty() {
            self.link_dialog.error = Some("Нужен заголовок новой задачи".to_owned());
            return Vec::new();
        }
        if queue.is_empty() {
            self.link_dialog.error = Some("Нужна очередь новой задачи".to_owned());
            return Vec::new();
        }

        let key = open.key.clone();
        let relationship = self.link_dialog.relationship.clone();
        self.link_dialog.busy = true;
        self.link_dialog.error = None;
        vec![Effect::Worker(Command::CreateLinkedIssue {
            key,
            queue,
            summary,
            relationship,
        })]
    }

    /// Меняет тип существующей связи: Трекер такое не умеет, поэтому связь
    /// пересоздаётся с тем же адресатом.
    pub fn change_link_type(&mut self, link: &Link, relationship: &str) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        if link.link_type == relationship {
            return Vec::new();
        }

        vec![Effect::Worker(Command::ChangeLinkType {
            key: open.key.clone(),
            link_id: link.id.clone(),
            target: link.target_key.as_str().to_owned(),
            relationship: relationship.to_owned(),
        })]
    }

    pub fn start_description_edit(&mut self) {
        let Some(key) = self.open.as_ref().map(|open| open.key.clone()) else {
            return;
        };
        let draft = self
            .drafts
            .get(&key)
            .and_then(|draft| draft.description.clone());

        let Some(open) = self.open.as_mut() else {
            return;
        };
        let Some(issue) = &open.issue else {
            return;
        };

        match draft {
            Some(text) => {
                open.description_draft = text;
                open.description_state = FieldState::Failed(UNSAVED_DRAFT.to_owned());
            }
            None => {
                open.description_draft = issue.description.clone();
                open.description_state = FieldState::Idle;
            }
        }
        open.description_editing = true;
    }

    pub fn cancel_description_edit(&mut self) {
        let Some(key) = self.open.as_ref().map(|open| open.key.clone()) else {
            return;
        };
        let Some(open) = self.open.as_mut() else {
            return;
        };

        if open.description_state.is_saving() {
            return;
        }
        if open.is_uploading(&DraftTarget::Description) {
            self.notice = Some("Дождитесь загрузки вложения".to_owned());
            return;
        }

        open.description_editing = false;
        open.description_draft.clear();
        open.description_state = FieldState::Idle;
        self.drop_draft(&key, SavedField::Description);
    }

    /// Сохраняет описание открытой задачи.
    ///
    /// Как и заголовок, редактор закрывается только по ответу сервера:
    /// при обрыве сети текст остаётся на месте.
    pub fn save_description(&mut self) -> Vec<Effect> {
        let Some(open) = self.open.as_mut() else {
            return Vec::new();
        };

        if open.description_state.is_saving() {
            return Vec::new();
        }
        if open.is_uploading(&DraftTarget::Description) {
            self.notice = Some("Дождитесь загрузки вложения".to_owned());
            return Vec::new();
        }

        let key = open.key.clone();
        let description = open.description_draft.clone();
        open.description_sent = description.clone();
        open.description_editing = true;
        open.description_state = FieldState::Saving;
        self.notice = None;

        vec![Effect::Worker(Command::SetDescription { key, description })]
    }

    /// Догружает следующую страницу задач доски.
    pub fn load_more(&mut self) -> Vec<Effect> {
        if !self.has_more {
            return Vec::new();
        }
        let Some(board_id) = self.board.as_ref().map(|board| board.id) else {
            return Vec::new();
        };

        self.status = Status::Loading;
        vec![Effect::Worker(Command::LoadMore {
            board_id,
            page: self.page + 1,
        })]
    }

    /// Удаляет связь задачи с другой задачей.
    pub fn remove_link(&mut self, link_id: String) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };

        let key = open.key.clone();

        vec![Effect::Worker(Command::RemoveLink { key, link_id })]
    }

    /// Ставит исполнителя или снимает его.
    pub fn set_assignee(&mut self, login: Option<String>) -> Vec<Effect> {
        let patch = match login {
            Some(login) => IssuePatch::new().assignee(login),
            None => IssuePatch::new().clear_assignee(),
        };
        self.patch_open(patch)
    }

    pub fn set_priority(&mut self, key: String) -> Vec<Effect> {
        self.patch_open(IssuePatch::new().priority(key))
    }

    /// Назначает текущего пользователя исполнителем, не открывая задачу.
    ///
    /// Так работает пункт меню карточки: панель не нужна, а карточка обновится
    /// событием `IssueOpened` после ответа сервера.
    pub fn assign_to_me(&mut self, key: &IssueKey) -> Vec<Effect> {
        let login = self.myself.as_ref().and_then(|me| me.login.clone());

        let Some(login) = login else {
            self.notice = Some("Не известен свой логин: назначить не могу".to_owned());
            return Vec::new();
        };

        self.notice = Some(format!("Назначаю себя на {}", key.as_str()));

        vec![Effect::Worker(Command::PatchIssue {
            key: key.clone(),
            patch: IssuePatch::new().assignee(login),
        })]
    }

    pub fn set_issue_type(&mut self, key: String) -> Vec<Effect> {
        self.patch_open(IssuePatch::new().issue_type(key))
    }

    /// Ставит срок или снимает его.
    ///
    /// Пустая строка снимает срок; иначе нужна дата `ГГГГ-ММ-ДД` — на
    /// произвольный текст Трекер ответит ошибкой, лучше сказать сразу.
    pub fn set_deadline(&mut self, text: &str) -> Vec<Effect> {
        let text = text.trim();

        if text.is_empty() {
            return self.patch_open(IssuePatch::new().clear_deadline());
        }

        match chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            Ok(date) => {
                self.patch_open(IssuePatch::new().deadline(date.format("%Y-%m-%d").to_string()))
            }
            Err(_) => {
                self.notice = Some("Срок нужен в виде ГГГГ-ММ-ДД".to_owned());
                Vec::new()
            }
        }
    }

    /// Отправляет правку полей открытой задачи.
    fn patch_open(&mut self, patch: IssuePatch) -> Vec<Effect> {
        let Some(open) = &self.open else {
            return Vec::new();
        };

        let key = open.key.clone();

        vec![Effect::Worker(Command::PatchIssue { key, patch })]
    }

    /// Попадает ли задача на текущую доску.
    ///
    /// В ответе на создание списка досок нет, поэтому смотрим на очередь:
    /// если на доске уже есть задачи этой очереди, новая тоже на ней.
    fn issue_fits_board(&self, issue: &Issue) -> bool {
        let Some(board) = &self.board else {
            return false;
        };

        if issue.board_ids.contains(&board.id) {
            return true;
        }

        let Some(queue) = issue.queue.as_ref().map(|queue| queue.key.as_str()) else {
            return false;
        };

        self.board_cards().iter().any(|known| {
            known
                .queue
                .as_ref()
                .is_some_and(|known_queue| known_queue.key == queue)
        })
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

        // Для плиток вложений нужны миниатюры. Для картинок внутри текста —
        // оригинал: в веб-версии они показываются во всю ширину, а миниатюра
        // квадратная и на такой ширине выглядела бы обрезанной.
        let mut thumbnail_ids: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();
        let mut text_ids: std::collections::BTreeSet<u64> = std::collections::BTreeSet::new();

        match &open.description_doc {
            Some(document) => {
                for source in document.image_sources() {
                    if let Some(id) = crate::attachments::attachment_id_from_source(&source) {
                        thumbnail_ids.insert(id);
                        text_ids.insert(id);
                    }
                }
            }
            None => {
                for source in ft_wiki::parse(&issue.description).image_sources() {
                    if let Some(id) = crate::attachments::attachment_id_from_source(&source) {
                        thumbnail_ids.insert(id);
                        text_ids.insert(id);
                    }
                }
            }
        }

        for comment in open.comments.iter().flatten() {
            let sources = match open.comment_docs.get(&comment.id) {
                Some(document) => document.image_sources(),
                None => ft_wiki::parse(&comment.text).image_sources(),
            };
            for source in sources {
                if let Some(id) = crate::attachments::attachment_id_from_source(&source) {
                    thumbnail_ids.insert(id);
                    text_ids.insert(id);
                }
            }
        }

        for attachment in attachments
            .iter()
            .filter(|attachment| attachment.is_image())
        {
            if let Ok(id) = attachment.id.parse::<u64>() {
                thumbnail_ids.insert(id);
            }
        }

        let mut effects = Vec::new();

        for id in thumbnail_ids {
            let Some(attachment) = attachments
                .iter()
                .find(|attachment| attachment.id == id.to_string())
            else {
                continue;
            };

            let key = crate::attachments::image_key(&issue.key, &attachment.id);
            if self.requested_images.insert(key.clone()) {
                effects.push(Effect::Worker(Command::LoadImage {
                    key,
                    url: attachment.preview_url().to_owned(),
                }));
            }
        }

        for id in text_ids {
            let Some(attachment) = attachments
                .iter()
                .find(|attachment| attachment.id == id.to_string())
            else {
                continue;
            };

            let key = crate::attachments::full_image_key(&issue.key, &attachment.id);
            if self.requested_images.insert(key.clone()) {
                effects.push(Effect::Worker(Command::LoadImage {
                    key,
                    url: attachment.content_url.clone(),
                }));
            }
        }

        effects
    }

    /// Просит аватарку текущего пользователя, если она ещё не загружена.
    fn avatar_effects(&mut self) -> Vec<Effect> {
        let Some(url) = self
            .myself
            .as_ref()
            .and_then(|user| user.avatar_url.clone())
        else {
            return Vec::new();
        };

        let key = crate::attachments::avatar_key(&url);
        if !self.requested_images.insert(key.clone()) {
            return Vec::new();
        }

        vec![Effect::Worker(Command::LoadImage { key, url })]
    }

    /// Просит обложки, которые ещё не запрашивали.
    fn cover_effects(&mut self) -> Vec<Effect> {
        let Some(organization) = self.config.selected.clone() else {
            return Vec::new();
        };

        let mut effects = Vec::new();
        for issue in &self.issues {
            let Some(cover) = &issue.cover else { continue };
            let Some(url) = cover.display_url() else {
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

/// Идентификаторы пользователей, которым уйдёт уведомление о комментарии.
///
/// Это автор комментария, на который отвечают, и все, кого призвали через
/// `@login`. Идентификатор нужен Трекеру в `summonees`: одной разметки
/// в тексте для уведомления недостаточно.
fn comment_summonees(text: &str, reply: Option<&ReplyTarget>, users: &[User]) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(reply) = reply {
        if !reply.author_id.is_empty() {
            ids.push(reply.author_id.clone());
        }
    }

    let mentioned: Vec<String> = ft_core::mention::logins(text)
        .into_iter()
        .map(|login| login.to_lowercase())
        .collect();

    for user in users {
        let Some(login) = user.login.as_deref() else {
            continue;
        };
        if mentioned.contains(&login.to_lowercase()) && !ids.contains(&user.id) {
            ids.push(user.id.clone());
        }
    }

    ids
}

/// Цитата комментария для ответа: подпись автора и текст под `>`.
fn reply_quote(comment: &Comment) -> String {
    let mut quote = String::new();
    if let Some(author) = comment
        .author
        .as_ref()
        .filter(|author| !author.display.trim().is_empty())
    {
        quote.push_str(&format!("> **{}**:\n", author.display.trim()));
    }
    for line in comment.text.lines() {
        quote.push_str("> ");
        quote.push_str(line);
        quote.push('\n');
    }
    quote
}

/// Черновик, в который нужно вставить ссылку.
///
/// Поля проверяются на «редактор ещё открыт»: пока файл загружался, правку
/// могли отменить, и вставлять ссылку в очищенный черновик нельзя.
fn draft_mut<'a>(open: &'a mut OpenIssue, target: &DraftTarget) -> Option<&'a mut String> {
    match target {
        DraftTarget::Description => open
            .description_editing
            .then_some(&mut open.description_draft),
        DraftTarget::NewComment => Some(&mut open.comment_draft),
        DraftTarget::Comment(id) => (open.editing_comment.as_deref() == Some(id.as_str()))
            .then_some(&mut open.comment_edit_draft),
    }
}

/// Вставляет блок разметки в позицию каретки, разводя его пустыми строками.
///
/// Картинка и файл — отдельные абзацы: если приклеить их к слову, Трекер
/// покажет их внутри строки. `at` — позиция в символах, как её считает egui.
fn insert_block(text: &mut String, at: usize, block: &str) {
    let at = at.min(text.chars().count());
    let byte = text
        .char_indices()
        .nth(at)
        .map_or(text.len(), |(index, _)| index);

    let prefix = if byte == 0 || text[..byte].ends_with('\n') {
        ""
    } else {
        "\n\n"
    };
    let suffix = if byte == text.len() || text[byte..].starts_with('\n') {
        ""
    } else {
        "\n\n"
    };

    text.insert_str(byte, &format!("{prefix}{block}{suffix}"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_api::OrgKind;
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
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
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
        assert!(model.issues.is_empty(), "новая доска ещё не загружена");
    }

    #[test]
    fn mcp_created_issue_appears_on_board_immediately() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
            has_more: false,
        });

        let mut created = issue("A-2");
        created.board_ids = vec![5];

        model.on_event(Event::ExternalIssue {
            issue: Box::new(created),
            created: true,
        });

        assert!(
            model.issues.iter().any(|card| card.key == key("A-2")),
            "карточка созданной через MCP задачи видна сразу"
        );
    }

    #[test]
    fn mcp_created_issue_appears_on_an_empty_board() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: Vec::new(),
            has_more: false,
        });

        let created = issue("A-2");
        model.on_event(Event::ExternalIssue {
            issue: Box::new(created),
            created: true,
        });

        assert_eq!(model.issues.len(), 1);
        assert_eq!(model.issues[0].key, key("A-2"));
    }

    #[test]
    fn mcp_changed_issue_updates_its_card() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
            has_more: false,
        });

        let mut changed = issue("A-1");
        changed.summary = "Новый заголовок".to_owned();
        changed.status = EntityRef::new("2", "inProgress", "В работе");

        model.on_event(Event::ExternalIssue {
            issue: Box::new(changed),
            created: false,
        });

        assert_eq!(model.issues[0].summary, "Новый заголовок");
        assert_eq!(model.issues[0].status.key, "inProgress");
    }

    #[test]
    fn directory_organizations_are_added_to_the_list() {
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Yandex360, "Первая"));
        config.add_organization(SavedOrganization::new("bpf1", OrgKind::Cloud, "Облако"));
        config.select("1");
        let mut model = BoardModel::new(config);

        let effects = model.on_event(Event::Organizations(vec![
            FoundOrganization {
                id: "1".to_owned(),
                title: "Первое имя".to_owned(),
                kind: OrgKind::Yandex360,
            },
            FoundOrganization {
                id: "2".to_owned(),
                title: "Новая".to_owned(),
                kind: OrgKind::Yandex360,
            },
        ]));

        assert_eq!(effects, vec![Effect::Persist]);
        assert_eq!(model.config().organizations.len(), 3);
        assert_eq!(model.config().organizations[0].title, "Первое имя");
        assert_eq!(
            model.config().selected().map(|org| org.id.as_str()),
            Some("1"),
            "выбор пользователя не меняется"
        );
        assert!(model.organizations_error.is_none());
    }

    #[test]
    fn first_directory_organization_is_selected_when_nothing_chosen() {
        let mut model = BoardModel::new(Config::default());

        let effects = model.on_event(Event::Organizations(vec![FoundOrganization {
            id: "7730273".to_owned(),
            title: "Urban-ITMO".to_owned(),
            kind: OrgKind::Yandex360,
        }]));

        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Worker(Command::SwitchOrganization(_)),
                Effect::Worker(Command::LoadBoards),
                Effect::Worker(Command::LoadDictionaries),
                Effect::Persist
            ]
        ));
        assert_eq!(
            model.config().selected().map(|org| org.id.as_str()),
            Some("7730273")
        );
    }

    #[test]
    fn organizations_error_keeps_the_saved_list() {
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Yandex360, "Первая"));
        config.select("1");
        let mut model = BoardModel::new(config);

        model.on_event(Event::OrganizationsError(
            "нет права directory:read_organization".to_owned(),
        ));

        assert_eq!(model.config().organizations.len(), 1);
        assert_eq!(
            model.config().selected().map(|org| org.id.as_str()),
            Some("1"),
            "без списка организаций работа продолжается как раньше"
        );
        assert!(model.organizations_error.is_some());
    }

    #[test]
    fn cloud_organizations_keep_their_kind_and_name() {
        let mut model = BoardModel::new(Config::default());

        assert_eq!(
            model.find_cloud_organizations(),
            vec![Effect::Worker(Command::FindCloudOrganizations)]
        );
        assert!(model.cloud_searching);
        assert_eq!(
            model.notice.as_deref(),
            Some("Открываю вход в Yandex Cloud…")
        );
        assert!(
            model.find_cloud_organizations().is_empty(),
            "повторный запрос, пока идёт первый, не нужен"
        );

        model.on_event(Event::CloudOrganizations(vec![FoundOrganization {
            id: "bpf1".to_owned(),
            title: "Облачная".to_owned(),
            kind: OrgKind::Cloud,
        }]));

        assert!(!model.cloud_searching);
        assert!(model.cloud_error.is_none());
        assert_eq!(
            model.notice.as_deref(),
            Some("Облачные организации обновлены")
        );
        let saved = model
            .config()
            .selected()
            .expect("облачная организация выбрана");
        assert_eq!(saved.id, "bpf1");
        assert_eq!(saved.kind, OrgKind::Cloud);
        assert_eq!(saved.title, "Облачная");
    }

    #[test]
    fn cloud_search_error_stops_waiting_and_keeps_saved_list() {
        let mut config = Config::default();
        config.add_organization(SavedOrganization::new("1", OrgKind::Yandex360, "Первая"));
        config.select("1");
        let mut model = BoardModel::new(config);
        model.find_cloud_organizations();

        model.on_event(Event::CloudOrganizationsError("доступ не выдан".to_owned()));

        assert!(!model.cloud_searching);
        assert_eq!(model.cloud_error.as_deref(), Some("доступ не выдан"));
        assert_eq!(
            model.notice.as_deref(),
            Some("Облачные организации не получены")
        );
        assert_eq!(model.config().organizations.len(), 1);
        assert_eq!(
            model.config().selected().map(|org| org.id.as_str()),
            Some("1")
        );
    }

    #[test]
    fn startup_asks_for_organizations_without_a_selection() {
        let mut model = BoardModel::new(Config::default());
        assert_eq!(
            model.startup(),
            vec![
                Effect::Worker(Command::LoadOrganizations),
                Effect::Worker(Command::CheckUpdate),
            ]
        );
    }

    #[test]
    fn already_loaded_board_is_not_reloaded() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: Vec::new(),
            has_more: false,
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
    fn myself_asks_for_avatar_once_it_is_known() {
        let mut model = model(Some(5));
        let me = User::new("me", "Я");

        let effects = model.on_event(Event::Myself(Box::new(me)));
        assert!(effects.is_empty(), "аватарку ещё не принесли");

        let effects = model.on_event(Event::MyAvatar(Some(
            "https://avatars.yandex.net/get-yapic/1/islands-200".to_owned(),
        )));
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::LoadImage { .. })]
        ));

        let again = model.on_event(Event::MyAvatar(Some(
            "https://avatars.yandex.net/get-yapic/1/islands-200".to_owned(),
        )));
        assert!(again.is_empty(), "ту же аватарку второй раз не просим");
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
            has_more: false,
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
            has_more: false,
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
            has_more: false,
        });
        model.open_issue(key("A-2"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-2")),
            cached: false,
        });

        model.on_event(Event::BoardRefreshed {
            board_id: 5,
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
            has_more: false,
        });
        model.open_issue(key("A-1"));

        model.on_event(Event::Board {
            board: board(8, "Восемь"),
            issues: Vec::new(),
            has_more: false,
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
            has_more: false,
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
            [Effect::Worker(Command::LoadIssue { .. }), Effect::Persist]
        ));
    }

    #[test]
    fn fresh_issue_fills_description_and_stops_validating() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
            has_more: false,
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
            has_more: false,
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
            has_more: false,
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
            has_more: false,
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
            has_more: false,
        });
        model.open_issue(key("A-1"));
        model.config.last_watch = Some("2026-12-09 10:00:00".to_owned());
        model.config.watch_version = WATCH_SNAPSHOT_VERSION;
        model.apply_watch(vec![issue("A-1")]);
        assert!(
            !model.notifications.is_empty(),
            "у старой организации было уведомление"
        );

        let effects = model.switch_organization(SavedOrganization::new(
            "bpf1",
            ft_api::OrgKind::Cloud,
            "Другая",
        ));

        assert!(model.board.is_none());
        assert!(model.issues.is_empty());
        assert!(model.open.is_none());
        assert_eq!(model.organization(), Some("bpf1"));
        assert!(
            model.config.open_issue.is_none(),
            "после перезапуска старая задача не откроется в новой организации"
        );
        assert!(model.config.watch.is_empty());
        assert!(model.config.last_watch.is_none());
        assert!(model.notifications.is_empty());
        model.apply_watch(vec![issue("A-1")]);
        assert!(
            model.notifications.is_empty(),
            "первый снимок новой организации не сравнивается с чужим"
        );
        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Worker(Command::SwitchOrganization(_)),
                Effect::Worker(Command::LoadBoards),
                Effect::Worker(Command::LoadDictionaries),
                Effect::Persist
            ]
        ));
    }

    #[test]
    fn saving_title_waits_for_confirmation() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: vec![issue("A-1")],
            has_more: false,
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
        assert!(
            open.title_editing,
            "редактор закрывается только по ответу сервера"
        );
        assert_eq!(open.title_draft, "Новый заголовок");
        assert_eq!(open.title_state, FieldState::Saving);

        // Второе нажатие, пока запрос в пути, второй запрос не отправляет.
        assert!(model.save_title("Новый заголовок".to_owned()).is_empty());

        let mut saved = issue("A-1");
        saved.summary = "Новый заголовок".to_owned();
        model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Title,
            issue: Box::new(saved),
        });

        let open = model.open.as_ref().expect("открыта");
        assert!(!open.title_editing);
        assert!(open.title_draft.is_empty());
        assert_eq!(open.title_state, FieldState::Idle);
        assert_eq!(
            model.issues[0].summary, "Новый заголовок",
            "карточка на доске тоже обновилась"
        );
    }

    #[test]
    fn failed_title_save_keeps_the_text() {
        let mut model = opened_issue();
        model.start_title_edit();

        model.save_title("Новый заголовок".to_owned());
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Title,
            message: "сетевая ошибка".to_owned(),
        });

        let open = model.open.as_ref().expect("открыта");
        assert!(open.title_editing, "редактор не закрывается при ошибке");
        assert_eq!(open.title_draft, "Новый заголовок", "текст не потерян");
        assert_eq!(
            open.title_state,
            FieldState::Failed("сетевая ошибка".to_owned())
        );
        assert_eq!(model.status, Status::Failed("сетевая ошибка".to_owned()));
        assert!(
            model.status_line().starts_with("Ошибка:"),
            "провал виден в нижней строке"
        );
    }

    #[test]
    fn typing_during_save_keeps_the_editor_open() {
        let mut model = opened_issue();
        model.start_title_edit();
        model.save_title("Новый заголовок".to_owned());

        // Пока запрос в пути, текст дополнили: сервер этой версии не видел.
        model.open.as_mut().expect("открыта").title_draft = "Новый заголовок, дописан".to_owned();

        let mut saved = issue("A-1");
        saved.summary = "Новый заголовок".to_owned();
        model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Title,
            issue: Box::new(saved),
        });

        let open = model.open.as_ref().expect("открыта");
        assert!(open.title_editing, "дописанное нельзя выбрасывать");
        assert_eq!(open.title_draft, "Новый заголовок, дописан");
        assert_eq!(open.title_state, FieldState::Idle);
        assert!(matches!(&model.notice, Some(text) if text.contains("не отправлен")));
    }

    #[test]
    fn successful_retry_clears_the_error() {
        let mut model = opened_issue();
        model.start_title_edit();
        model.save_title("Новый заголовок".to_owned());
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Title,
            message: "нет сети".to_owned(),
        });

        // Повторяем ту же правку: текст остался, запрос уходит снова.
        let effects = model.save_title("Новый заголовок".to_owned());
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::SetSummary { .. })]
        ));

        let mut saved = issue("A-1");
        saved.summary = "Новый заголовок".to_owned();
        model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Title,
            issue: Box::new(saved),
        });

        assert_eq!(
            model.status,
            Status::Ready,
            "прошлая ошибка не занимает нижнюю строку"
        );
        assert!(!model.status_line().starts_with("Ошибка:"));
    }

    #[test]
    fn closing_panel_keeps_the_draft_and_restores_it() {
        let mut model = opened_issue();
        model.start_title_edit();
        model.save_title("Новый заголовок".to_owned());
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Title,
            message: "нет сети".to_owned(),
        });

        model.close_issue();
        assert!(model.open.is_none());

        model.open_issue(key("A-1"));

        let open = model.open.as_ref().expect("открыта");
        assert!(open.title_editing, "черновик снова в редакторе");
        assert_eq!(open.title_draft, "Новый заголовок");
        assert_eq!(
            open.title_state.error().map(str::to_owned),
            Some(UNSAVED_DRAFT.to_owned())
        );
    }

    #[test]
    fn closed_editor_without_changes_makes_no_draft() {
        let mut model = opened_issue();
        model.start_title_edit();
        model.close_issue();
        model.open_issue(key("A-1"));

        {
            let open = model.open.as_ref().expect("открыта");
            assert!(!open.title_editing, "нечего восстанавливать");
        }
        assert!(model.drafts.is_empty());
    }

    #[test]
    fn cancelling_drops_the_stored_draft() {
        let mut model = opened_issue();
        model.start_title_edit();
        model.save_title("Новый заголовок".to_owned());
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Title,
            message: "нет сети".to_owned(),
        });

        model.cancel_title_edit();
        model.close_issue();
        model.open_issue(key("A-1"));

        let open = model.open.as_ref().expect("открыта");
        assert!(!open.title_editing, "отменённый черновик не возвращается");
        assert_eq!(open.title_draft, "");
    }

    #[test]
    fn cancel_returns_to_the_server_text() {
        let mut model = opened_issue();
        model.start_description_edit();
        model.save_description();
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Description,
            message: "нет сети".to_owned(),
        });

        model.cancel_description_edit();
        model.start_description_edit();

        let open = model.open.as_ref().expect("открыта");
        assert_eq!(open.description_draft, "Описание");
        assert_eq!(open.description_state, FieldState::Idle);
    }

    #[test]
    fn error_wins_over_a_previous_notice() {
        let mut model = model(Some(5));
        model.notice = Some("Ссылка скопирована".to_owned());
        model.status = Status::Failed("сетевая ошибка".to_owned());

        assert_eq!(model.status_line(), "Ошибка: сетевая ошибка");
    }

    #[test]
    fn notice_is_shown_when_nothing_failed() {
        let mut model = model(Some(5));
        model.status = Status::Ready;
        model.notice = Some("Задача создана".to_owned());

        assert_eq!(model.status_line(), "Задача создана");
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
    fn reload_repeats_current_board_and_dictionaries() {
        let mut model = model(Some(5));
        model.on_event(Event::Board {
            board: board(5, "Пять"),
            issues: Vec::new(),
            has_more: false,
        });

        let effects = model.reload();

        assert!(matches!(
            effects.as_slice(),
            [
                Effect::Worker(Command::LoadBoard { board_id: 5, .. }),
                Effect::Worker(Command::LoadDictionaries)
            ]
        ));
    }

    #[test]
    fn reload_refreshes_open_issue_and_repeats_search() {
        let mut model = board_with_issue();
        model.open_issue(key("A-1"));
        model.search("релиз");

        let effects = model.reload();

        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::LoadIssue { key: reloaded }) if reloaded == &key("A-1")
            )),
            "доска приносит только карточку: открытую задачу нужно перечитать отдельно"
        );
        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::SearchBoard { text, .. }) if text == "релиз"
            )),
            "результаты поиска тоже должны обновиться"
        );
    }

    #[test]
    fn reload_keeps_open_issue_drafts() {
        let mut model = board_with_issue();
        model.open_issue(key("A-1"));
        if let Some(open) = model.open.as_mut() {
            open.comment_draft = "не отправленный комментарий".to_owned();
        }

        model.reload();

        assert_eq!(
            model.open.as_ref().map(|open| open.comment_draft.as_str()),
            Some("не отправленный комментарий"),
            "F5 не должен стирать набранный текст"
        );
    }

    #[test]
    fn reload_without_board_does_nothing() {
        let mut model = model(None);

        assert!(model.reload().is_empty());
    }

    fn column(id: &str, name: &str, status_key: &str, status_display: &str) -> BoardColumn {
        BoardColumn {
            id: id.to_owned(),
            name: name.to_owned(),
            statuses: vec![EntityRef::new("1", status_key, status_display)],
        }
    }

    /// Доска с двумя колонками и задачей в первой.
    fn board_with_issue() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);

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
            has_more: false,
        });
        model
    }

    /// Доска с открытой задачей: панель уже показывает её текст.
    fn opened_issue() -> BoardModel {
        let mut model = board_with_issue();
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });
        model
    }

    /// Панель задачи предлагает статусы доски в порядке колонок.
    #[test]
    fn board_statuses_follow_columns() {
        let model = board_with_issue();
        let statuses = model.board_statuses();
        let keys: Vec<&str> = statuses.iter().map(|status| status.key.as_str()).collect();

        assert_eq!(keys, ["open", "inProgress"]);
    }

    /// Статус можно сменить из панели и у задачи, которой нет на доске.
    #[test]
    fn panel_move_works_without_board_card() {
        let mut model = board_with_issue();
        model.open_issue(key("A-2"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-2")),
            cached: false,
        });

        let effects = model.move_issue_to_status(&key("A-2"), "inProgress");

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::MoveIssue { to_status, .. })] if to_status == "inProgress"
        ));
        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.issue.as_ref().map(|issue| issue.status.key.as_str()),
            Some("inProgress"),
            "панель сразу показывает выбранный статус"
        );

        model.on_event(Event::MoveFailed {
            key: key("A-2"),
            message: "нет прав".to_owned(),
        });
        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.issue.as_ref().map(|issue| issue.status.key.as_str()),
            Some("open"),
            "при отказе статус возвращается и в панели"
        );
    }

    #[test]
    fn drag_moves_card_immediately() {
        let mut model = board_with_issue();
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
        let mut model = board_with_issue();
        let effects = model.move_issue_to_status(&key("A-1"), "open");

        assert!(effects.is_empty());
        assert_eq!(model.issues[0].status.key, "open");
    }

    #[test]
    fn drag_into_unknown_column_does_nothing() {
        let mut model = board_with_issue();
        let effects = model.move_issue_to_status(&key("A-1"), "нет-такой");

        assert!(effects.is_empty());
        assert_eq!(model.issues[0].status.key, "open");
    }

    #[test]
    fn failed_move_returns_card_to_previous_column() {
        let mut model = board_with_issue();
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
        let mut model = board_with_issue();
        model.move_issue_to_status(&key("A-1"), "inProgress");

        model.on_event(Event::IssueMoved { key: key("A-1") });

        assert_eq!(model.issues[0].status.key, "inProgress");
        assert!(
            model.pending_moves.is_empty(),
            "подтверждённое перемещение больше не ждёт ответа"
        );
    }

    fn need_info_field() -> TransitionField {
        TransitionField {
            key: "pendingReplyFrom".to_owned(),
            label: "Нужен ответ пользователя".to_owned(),
            kind: TransitionFieldKind::Users,
        }
    }

    fn stand_field() -> TransitionField {
        TransitionField {
            key: "testStand".to_owned(),
            label: "Стенд для тестирования".to_owned(),
            kind: TransitionFieldKind::Choice(vec!["exp2".to_owned(), "dev".to_owned()]),
        }
    }

    fn move_waiting_for_fields(fields: Vec<TransitionField>) -> BoardModel {
        let mut model = board_with_issue();
        model.move_issue_to_status(&key("A-1"), "inProgress");
        model.on_event(Event::MoveNeedsFields {
            key: key("A-1"),
            to_status: "inProgress".to_owned(),
            fields,
        });
        model
    }

    #[test]
    fn transition_with_required_fields_opens_form_and_keeps_target_pending() {
        let model = move_waiting_for_fields(vec![need_info_field()]);
        let form = model.move_form.as_ref().expect("форма открыта");

        assert_eq!(form.key.as_str(), "A-1");
        assert_eq!(form.target.key, "inProgress");
        assert_eq!(form.target.display, "В работе");
        assert_eq!(form.previous.key, "open");
        assert_eq!(form.fields.len(), 1);
        assert_eq!(form.fields[0].field.key, "pendingReplyFrom");
        assert!(!form.is_complete());
        assert_eq!(
            model.issues[0].status.key, "inProgress",
            "карточка ждёт заполнения в целевой колонке"
        );
        assert!(model.pending_moves.contains_key(&key("A-1")));
    }

    #[test]
    fn cancelling_move_form_restores_previous_status_and_display() {
        let mut model = move_waiting_for_fields(vec![need_info_field()]);

        model.cancel_move_form();

        assert!(model.move_form.is_none());
        assert!(model.pending_moves.is_empty());
        assert_eq!(model.issues[0].status.key, "open");
        assert_eq!(
            model.issues[0].status.display, "Открыт",
            "возвращается не только ключ, но и название статуса"
        );
    }

    #[test]
    fn stale_fields_event_does_not_reopen_cancelled_form() {
        let mut model = move_waiting_for_fields(vec![need_info_field()]);
        model.cancel_move_form();

        model.on_event(Event::MoveNeedsFields {
            key: key("A-1"),
            to_status: "inProgress".to_owned(),
            fields: vec![need_info_field()],
        });

        assert!(model.move_form.is_none());
        assert_eq!(model.issues[0].status.key, "open");
    }

    #[test]
    fn background_refresh_does_not_undo_a_move_waiting_for_fields() {
        let mut model = board_with_issue();
        model.move_issue_to_status(&key("A-1"), "inProgress");

        // Снимок доски, прочитанный до выполнения перехода, приносит старый
        // статус, но карточка уже ждёт форму в целевой колонке.
        model.on_event(Event::BoardRefreshed {
            board_id: 5,
            issues: vec![issue("A-1")],
        });
        assert_eq!(model.issues[0].status.key, "inProgress");

        model.on_event(Event::MoveNeedsFields {
            key: key("A-1"),
            to_status: "inProgress".to_owned(),
            fields: vec![need_info_field()],
        });
        assert!(
            model.move_form.is_some(),
            "форма всё равно открывается после фонового обновления"
        );
    }

    #[test]
    fn empty_required_fields_do_not_send_a_move() {
        let mut model = move_waiting_for_fields(vec![need_info_field()]);

        let effects = model.submit_move_form();

        assert!(effects.is_empty());
        let form = model.move_form.as_ref().expect("форма осталась");
        assert!(!form.busy);
        assert_eq!(form.error.as_deref(), Some("Заполните обязательные поля"));
    }

    #[test]
    fn submitting_user_field_sends_identifier_array_and_closes_on_success() {
        let mut model = move_waiting_for_fields(vec![need_info_field()]);
        let form = model.move_form.as_mut().expect("форма открыта");
        form.fields[0].toggle_user("8000000000000008");
        assert!(form.is_complete());

        let effects = model.submit_move_form();

        assert!(
            matches!(
                effects.as_slice(),
                [Effect::Worker(Command::MoveIssue { to_status, fields: Some(fields), .. })]
                    if to_status == "inProgress"
                        && fields == &serde_json::json!({
                            "pendingReplyFrom": ["8000000000000008"]
                        })
            ),
            "переход уходит с массивом идентификаторов пользователей: {effects:?}"
        );
        assert!(model.move_form.as_ref().expect("форма открыта").busy);
        assert!(
            model.submit_move_form().is_empty(),
            "повторное нажатие, пока запрос в пути, второй переход не шлёт"
        );

        model.on_event(Event::IssueMoved { key: key("A-1") });
        assert!(model.move_form.is_none());
        assert!(model.pending_moves.is_empty());
        assert_eq!(model.issues[0].status.key, "inProgress");
    }

    #[test]
    fn choice_field_is_sent_as_the_selected_string() {
        let mut model = move_waiting_for_fields(vec![stand_field()]);
        let form = model.move_form.as_mut().expect("форма открыта");
        form.fields[0].value = MoveFieldValue::Choice(Some("exp2".to_owned()));

        let effects = model.submit_move_form();

        assert!(
            matches!(
                effects.as_slice(),
                [Effect::Worker(Command::MoveIssue { fields: Some(fields), .. })]
                    if fields == &serde_json::json!({ "testStand": "exp2" })
            ),
            "выбор стенда уходит строкой: {effects:?}"
        );
    }

    #[test]
    fn failed_form_submit_keeps_entered_value_and_lets_user_retry() {
        let mut model = move_waiting_for_fields(vec![need_info_field()]);
        let form = model.move_form.as_mut().expect("форма открыта");
        form.fields[0].toggle_user("8000000000000008");
        model.submit_move_form();

        model.on_event(Event::MoveFailed {
            key: key("A-1"),
            message: "Трекер отклонил запрос".to_owned(),
        });

        let form = model.move_form.as_ref().expect("форма не теряется");
        assert!(!form.busy);
        assert_eq!(form.error.as_deref(), Some("Трекер отклонил запрос"));
        assert_eq!(
            form.fields[0].value,
            MoveFieldValue::Users(vec!["8000000000000008".to_owned()]),
            "введённый пользователь остаётся в форме"
        );
        assert_eq!(model.issues[0].status.key, "open");
        assert!(model.pending_moves.is_empty());

        let retry = model.submit_move_form();
        assert!(matches!(
            retry.as_slice(),
            [Effect::Worker(Command::MoveIssue {
                fields: Some(_),
                ..
            })]
        ));
        assert_eq!(model.issues[0].status.key, "inProgress");
        assert!(model.pending_moves.contains_key(&key("A-1")));
    }

    #[test]
    fn single_user_field_replaces_selection_and_sends_a_string() {
        let mut draft = MoveFieldDraft::new(TransitionField {
            key: "assignee".to_owned(),
            label: "Исполнитель".to_owned(),
            kind: TransitionFieldKind::User,
        });
        draft.toggle_user("1");
        draft.toggle_user("2");
        assert_eq!(draft.value, MoveFieldValue::Users(vec!["2".to_owned()]));
        assert_eq!(draft.json_value(), serde_json::json!("2"));

        draft.toggle_user("2");
        assert!(!draft.is_filled());
    }

    #[test]
    fn drag_updates_open_panel_status() {
        let mut model = board_with_issue();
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
            has_more: false,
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

#[cfg(test)]
mod write_tests {
    use super::*;
    use ft_core::EntityRef;

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
    }

    fn issue(text: &str) -> Issue {
        Issue {
            key: key(text),
            summary: format!("Задача {text}"),
            description: "Старое описание".to_owned(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: Some(EntityRef::new("1", "ARCHGAN", "Генератор")),
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn board() -> Board {
        Board {
            id: 5,
            name: "Пять".to_owned(),
            columns: Vec::new(),
            use_ranking: false,
        }
    }

    /// Модель с открытой задачей и разрешённой записью в ARCHGAN.
    fn ready() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);

        let mut model = BoardModel::new(config);
        model.on_event(Event::Board {
            board: board(),
            issues: vec![issue("A-1")],
            has_more: false,
        });
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });
        model
    }

    #[test]
    fn new_issue_form_starts_with_allowed_queue() {
        let mut model = ready();
        model.open_new_issue();

        assert!(model.form.visible);
        assert_eq!(model.form.queue, "ARCHGAN");
    }

    /// Типы в форме — только из выбранной очереди. Если очередь сменилась на
    /// другую, недопустимый тип сбрасывается, а не уходит в API.
    #[test]
    fn new_issue_types_follow_the_selected_queue() {
        let mut model = ready();
        model.on_event(Event::Dictionaries {
            users: Vec::new(),
            priorities: Vec::new(),
            issue_types: vec![
                EntityRef::new("1", "task", "Задача"),
                EntityRef::new("2", "bug", "Ошибка"),
                EntityRef::new("3", "epic", "Эпик"),
            ],
            queues: vec![
                Queue::new(
                    "9",
                    "ARCHGAN",
                    "Генератор",
                    vec![
                        EntityRef::new("1", "task", "Задача"),
                        EntityRef::new("2", "bug", "Ошибка"),
                    ],
                ),
                Queue::new(
                    "21",
                    "BACKEND",
                    "Backend",
                    vec![EntityRef::new("1", "task", "Задача")],
                ),
            ],
        });
        model.open_new_issue();

        let keys: Vec<&str> = model
            .form_issue_types()
            .iter()
            .map(|kind| kind.key.as_str())
            .collect();
        assert_eq!(keys, ["task", "bug"], "эпика в ARCHGAN нет");

        model.form.issue_type = "bug".to_owned();
        model.form.queue = "backend".to_owned();
        model.clear_unavailable_form_type();
        assert!(
            model.form.issue_type.is_empty(),
            "после смены очереди ошибка не должна остаться выбранной"
        );

        model.form.issue_type = "epic".to_owned();
        model.form.summary = "Задача".to_owned();
        assert!(
            model.submit_new_issue().is_empty(),
            "недопустимый тип не отправляем"
        );
        assert!(matches!(&model.notice, Some(text) if text.contains("недоступен")));
    }

    #[test]
    fn new_issue_needs_a_summary() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "   ".to_owned();

        let effects = model.submit_new_issue();

        assert!(effects.is_empty());
        assert!(model.form.visible, "форма не закрывается до ответа сервера");
        assert!(matches!(&model.notice, Some(text) if text.contains("заголовок")));
    }

    #[test]
    fn new_issue_emits_create_command() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "  Новая задача  ".to_owned();
        model.form.description = "Описание".to_owned();

        let effects = model.submit_new_issue();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::CreateIssue { draft })]
                if draft.queue() == "ARCHGAN" && draft.summary() == "Новая задача"
        ));
    }

    #[test]
    fn new_issue_carries_every_filled_field() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "С полями".to_owned();
        model.form.issue_type = "bug".to_owned();
        model.form.priority = "critical".to_owned();
        model.form.assignee = "larvatus".to_owned();
        model.form.deadline = " 2026-12-31 ".to_owned();

        let effects = model.submit_new_issue();
        let [Effect::Worker(Command::CreateIssue { draft })] = effects.as_slice() else {
            panic!("ожидали команду создания");
        };

        let value = draft.to_value();
        assert_eq!(value["type"], "bug");
        assert_eq!(value["priority"], "critical");
        assert_eq!(value["assignee"], "larvatus");
        assert_eq!(value["deadline"], "2026-12-31");
    }

    #[test]
    fn new_issue_skips_empty_fields() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "Только заголовок".to_owned();

        let effects = model.submit_new_issue();
        let [Effect::Worker(Command::CreateIssue { draft })] = effects.as_slice() else {
            panic!("ожидали команду создания");
        };

        let value = draft.to_value();
        assert!(value.get("type").is_none(), "пустой тип не отправляем");
        assert!(value.get("deadline").is_none());
        assert!(value.get("assignee").is_none());
    }

    #[test]
    fn created_issue_appears_on_board_immediately() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "Новая".to_owned();

        let effects = model.on_event(Event::IssueCreated(Some(Box::new(issue("A-7")))));

        assert!(!model.form.visible);
        assert!(matches!(&model.notice, Some(text) if text.contains("A-7")));
        assert_eq!(
            model.issues[0].key.as_str(),
            "A-7",
            "карточка показывается сразу, не дожидаясь индекса доски"
        );
        assert!(
            effects.is_empty(),
            "сверку с сервером делает поток, а не модель"
        );
    }

    #[test]
    fn created_issue_from_another_queue_is_not_inserted() {
        let mut model = ready();
        let mut created = issue("B-1");
        // Как в ответе на создание: доски не заполнены.
        created.board_ids = Vec::new();
        created.queue = Some(EntityRef::new("2", "APARTMENTS", "Квартиры"));

        model.on_event(Event::IssueCreated(Some(Box::new(created))));

        assert!(
            model.issues.iter().all(|known| known.key.as_str() != "B-1"),
            "чужая очередь на эту доску не попадает"
        );
    }

    #[test]
    fn unparsed_creation_response_still_closes_the_form() {
        let mut model = ready();
        model.open_new_issue();
        model.form.summary = "Новая".to_owned();

        let effects = model.on_event(Event::IssueCreated(None));

        assert!(!model.form.visible, "форма закрывается: задача создана");
        assert_eq!(model.notice.as_deref(), Some("Задача создана"));
        assert!(effects.is_empty());
    }

    #[test]
    fn comment_is_sent() {
        let mut model = ready();
        model.open.as_mut().expect("задача открыта").comment_draft = "  Проверил  ".to_owned();

        let effects = model.submit_comment();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::AddComment { text, .. })] if text == "Проверил"
        ));
    }

    #[test]
    fn empty_comment_is_not_sent() {
        let mut model = ready();
        model.open.as_mut().expect("задача открыта").comment_draft = "   ".to_owned();

        assert!(model.submit_comment().is_empty());
    }

    #[test]
    fn added_comment_appears_and_counter_grows() {
        let mut model = ready();
        model.open.as_mut().expect("задача открыта").comment_draft = "Текст".to_owned();

        model.on_event(Event::CommentAdded {
            key: key("A-1"),
            comment: Comment {
                id: "1".to_owned(),
                long_id: None,
                text: "Текст".to_owned(),
                author: None,
                created_at: None,
            },
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(open.comments.as_ref().map(Vec::len), Some(1));
        assert!(
            open.comment_draft.is_empty(),
            "поле очищается после отправки"
        );
        assert_eq!(model.issues[0].comments_count, 1);
    }

    #[test]
    fn description_save_waits_for_confirmation() {
        let mut model = ready();
        model.start_description_edit();

        let open = model.open.as_mut().expect("задача открыта");
        assert!(open.description_editing);
        assert_eq!(open.description_draft, "Старое описание");
        open.description_draft = "Новое описание".to_owned();

        let effects = model.save_description();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::SetDescription { description, .. })]
                if description == "Новое описание"
        ));
        let open = model.open.as_ref().expect("задача открыта");
        assert!(open.description_editing, "редактор ждёт ответа сервера");
        assert_eq!(open.description_state, FieldState::Saving);

        let mut saved = issue("A-1");
        saved.description = "Новое описание".to_owned();
        model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Description,
            issue: Box::new(saved),
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert!(!open.description_editing);
        assert!(open.description_draft.is_empty());
        assert_eq!(open.description_state, FieldState::Idle);
    }

    #[test]
    fn saved_description_asks_for_its_new_images() {
        let mut model = ready();
        // Список вложений уже загружен: без него адрес картинки неизвестен.
        model.open.as_mut().expect("задача открыта").attachments = Some(vec![Attachment {
            id: "11".to_owned(),
            name: "схема.png".to_owned(),
            mime_type: "image/png".to_owned(),
            size: 1024,
            content_url: "https://api.tracker.yandex.net/v3/issues/A-1/attachments/11".to_owned(),
            thumbnail_url: Some(
                "https://api.tracker.yandex.net/v3/issues/A-1/thumbnails/11".to_owned(),
            ),
            width: None,
            height: None,
            comment_id: None,
        }]);

        let text = "![схема](/ajax/v2/attachments/11?inline=true)";
        model.start_description_edit();
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .description_draft = text.to_owned();
        model.save_description();

        let mut saved = issue("A-1");
        saved.description = text.to_owned();
        let effects = model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Description,
            issue: Box::new(saved),
        });

        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::LoadImage { url, .. })
                    if url.ends_with("/attachments/11")
            )),
            "картинку из сохранённого описания нужно загрузить целиком"
        );
        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::LoadImage { url, .. })
                    if url.ends_with("/thumbnails/11")
            )),
            "плитке вложения всё ещё нужна миниатюра"
        );
    }

    #[test]
    fn failed_description_save_keeps_the_text() {
        let mut model = ready();
        model.start_description_edit();
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .description_draft = "Новое описание".to_owned();

        model.save_description();
        model.on_event(Event::SaveFailed {
            key: key("A-1"),
            field: SavedField::Description,
            message: "сетевая ошибка".to_owned(),
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert!(open.description_editing, "редактор остаётся открытым");
        assert_eq!(open.description_draft, "Новое описание");
        assert_eq!(
            open.description_state,
            FieldState::Failed("сетевая ошибка".to_owned())
        );
    }

    #[test]
    fn description_edit_can_be_cancelled() {
        let mut model = ready();
        model.start_description_edit();
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .description_draft = "Новое".to_owned();

        model.cancel_description_edit();

        let open = model.open.as_ref().expect("задача открыта");
        assert!(!open.description_editing);
        assert!(open.description_draft.is_empty());
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;
    use ft_api::FieldValue;
    use ft_core::EntityRef;

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
    }

    fn issue() -> Issue {
        Issue {
            key: key("A-1"),
            summary: "Задача".to_owned(),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: Some(EntityRef::new("2", "task", "Задача")),
            priority: Some(EntityRef::new("3", "normal", "Средний")),
            queue: Some(EntityRef::new("1", "ARCHGAN", "Генератор")),
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn ready() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);

        let mut model = BoardModel::new(config);
        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: Vec::new(),
                use_ranking: false,
            },
            issues: vec![issue()],
            has_more: false,
        });
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue()),
            cached: false,
        });
        model
    }

    fn patch_of(effects: &[Effect]) -> &IssuePatch {
        match effects {
            [Effect::Worker(Command::PatchIssue { patch, .. })] => patch,
            other => panic!("ожидалась правка полей, получено {other:?}"),
        }
    }

    #[test]
    fn assignee_is_set_by_login() {
        let mut model = ready();
        let effects = model.set_assignee(Some("larvatus".to_owned()));

        assert_eq!(
            patch_of(&effects).assignee,
            Some(FieldValue::Set("larvatus".to_owned()))
        );
    }

    #[test]
    fn assignee_can_be_cleared() {
        let mut model = ready();
        let effects = model.set_assignee(None);

        assert_eq!(patch_of(&effects).assignee, Some(FieldValue::Clear));
    }

    #[test]
    fn assign_to_me_patches_the_card_by_login() {
        let mut model = ready();
        let mut me = User::new("42", "Егор");
        me.login = Some("egor".to_owned());
        model.myself = Some(me);

        let effects = model.assign_to_me(&key("BACKEND-7"));

        match effects.as_slice() {
            [Effect::Worker(Command::PatchIssue {
                key: patched,
                patch,
            })] => {
                assert_eq!(patched.as_str(), "BACKEND-7");
                assert_eq!(patch.assignee, Some(FieldValue::Set("egor".to_owned())));
            }
            other => panic!("ожидалась правка полей, получено {other:?}"),
        }
    }

    #[test]
    fn assign_to_me_without_login_does_nothing() {
        let mut model = ready();

        let effects = model.assign_to_me(&key("BACKEND-7"));

        assert!(effects.is_empty(), "запрос не отправляется");
        assert!(matches!(&model.notice, Some(text) if text.contains("логин")));
    }

    #[test]
    fn opening_an_issue_remembers_it_for_next_run() {
        let mut model = ready();

        let effects = model.open_issue(key("A-1"));

        assert!(effects.contains(&Effect::Persist), "{effects:?}");
        assert_eq!(model.config().open_issue.as_deref(), Some("A-1"));
    }

    #[test]
    fn closing_an_issue_forgets_it() {
        let mut model = ready();
        assert_eq!(model.config().open_issue.as_deref(), Some("A-1"));

        let effects = model.close_issue();

        assert_eq!(effects, vec![Effect::Persist]);
        assert!(model.config().open_issue.is_none());
        assert!(model.open.is_none());
    }

    #[test]
    fn closing_closed_panel_does_not_touch_settings() {
        let mut model = ready();
        model.close_issue();

        assert!(model.close_issue().is_empty(), "нечего сохранять");
    }

    #[test]
    fn priority_and_type_are_set_by_key() {
        let mut model = ready();

        let priority = model.set_priority("critical".to_owned());
        assert_eq!(patch_of(&priority).priority.as_deref(), Some("critical"));

        let kind = model.set_issue_type("bug".to_owned());
        assert_eq!(patch_of(&kind).issue_type.as_deref(), Some("bug"));
    }

    #[test]
    fn deadline_is_accepted_in_iso_format() {
        let mut model = ready();
        let effects = model.set_deadline(" 2026-12-31 ");

        assert_eq!(
            patch_of(&effects).deadline,
            Some(FieldValue::Set("2026-12-31".to_owned()))
        );
    }

    #[test]
    fn deadline_with_wrong_format_is_refused_before_request() {
        let mut model = ready();
        let effects = model.set_deadline("31.12.2026");

        assert!(effects.is_empty(), "запрос не отправляется");
        assert!(matches!(&model.notice, Some(text) if text.contains("ГГГГ-ММ-ДД")));
    }

    #[test]
    fn empty_deadline_clears_the_field() {
        let mut model = ready();
        let effects = model.set_deadline("   ");

        assert_eq!(patch_of(&effects).deadline, Some(FieldValue::Clear));
    }

    #[test]
    fn dictionaries_fill_from_event() {
        let mut model = ready();
        model.on_event(Event::Dictionaries {
            users: vec![User {
                id: "1".to_owned(),
                login: Some("larvatus".to_owned()),
                display: "Alexander Savichev".to_owned(),
                email: None,
                avatar_url: None,
            }],
            priorities: vec![EntityRef::new("3", "normal", "Средний")],
            issue_types: vec![EntityRef::new("2", "task", "Задача")],
            queues: Vec::new(),
        });

        assert!(model.dictionaries.loaded);
        assert_eq!(model.dictionaries.users.len(), 1);
        assert_eq!(model.dictionaries.priorities.len(), 1);
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use ft_core::{EntityRef, Link, LinkDirection};

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
    }

    fn issue(text: &str) -> Issue {
        Issue {
            key: key(text),
            summary: format!("Задача {text}"),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: Some(EntityRef::new("1", "ARCHGAN", "Генератор")),
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn board() -> Board {
        Board {
            id: 5,
            name: "Пять".to_owned(),
            columns: Vec::new(),
            use_ranking: false,
        }
    }

    fn ready() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);

        let mut model = BoardModel::new(config);
        model.on_event(Event::Board {
            board: board(),
            issues: vec![issue("A-1")],
            has_more: true,
        });
        model
    }

    #[test]
    fn first_page_knows_there_is_more() {
        let model = ready();
        assert_eq!(model.page, 1);
        assert!(model.has_more);
    }

    #[test]
    fn load_more_asks_for_next_page() {
        let mut model = ready();
        let effects = model.load_more();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::LoadMore {
                board_id: 5,
                page: 2
            })]
        ));
    }

    #[test]
    fn loaded_page_is_appended_without_duplicates() {
        let mut model = ready();
        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-1"), issue("A-2")],
            has_more: false,
        });

        assert_eq!(model.issues.len(), 2, "повтор не добавился");
        assert_eq!(model.page, 2);
        assert!(!model.has_more);
    }

    #[test]
    fn loaded_page_finishes_the_loading_state() {
        let mut model = ready();
        model.load_more();
        assert_eq!(model.status, Status::Loading);

        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-2")],
            has_more: true,
        });

        assert_eq!(model.status, Status::Ready);
        assert_ne!(model.status_line(), "Загрузка…");
    }

    #[test]
    fn duplicate_page_is_ignored() {
        let mut model = ready();
        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-2")],
            has_more: true,
        });

        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-3")],
            has_more: true,
        });

        assert_eq!(model.page, 2, "счётчик страниц не должен ехать");
        assert!(model.issues.iter().all(|issue| issue.key.as_str() != "A-3"));
    }

    #[test]
    fn last_page_stops_the_button() {
        let mut model = ready();
        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-2")],
            has_more: false,
        });

        assert!(model.load_more().is_empty(), "догружать больше нечего");
    }

    #[test]
    fn refresh_after_paging_keeps_all_issues() {
        let mut model = ready();
        model.on_event(Event::BoardPage {
            board_id: 5,
            page: 2,
            issues: vec![issue("A-2")],
            has_more: false,
        });

        model.on_event(Event::BoardRefreshed {
            board_id: 5,
            issues: vec![issue("A-1"), issue("A-2")],
        });

        assert_eq!(model.issues.len(), 2);
    }

    #[test]
    fn links_fill_the_panel() {
        let mut model = ready();
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });

        model.on_event(Event::Links {
            key: key("A-1"),
            links: vec![Link {
                id: "7".to_owned(),
                direction: LinkDirection::Outward,
                link_type: "relates".to_owned(),
                label: "Связана с".to_owned(),
                target_key: key("A-2"),
                target_summary: "Вторая задача".to_owned(),
                target_status: None,
                target_status_category: None,
                target_assignee: None,
            }],
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(open.links.as_ref().map(Vec::len), Some(1));
        assert_eq!(open.links.as_ref().expect("связи")[0].label, "Связана с");
    }

    #[test]
    fn removing_link_emits_command() {
        let mut model = ready();
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });

        let effects = model.remove_link("7".to_owned());

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::RemoveLink { link_id, .. })] if link_id == "7"
        ));
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;

    fn key(value: &str) -> IssueKey {
        IssueKey::parse(value).expect("ключ корректен")
    }

    fn issue(key_value: &str, summary: &str, description: &str, assignee: Option<&str>) -> Issue {
        Issue {
            key: key(key_value),
            summary: summary.to_owned(),
            description: description.to_owned(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: Some(EntityRef::new("1", "ARCHGAN", "Генератор")),
            assignee: assignee.map(|name| User::new("1", name)),
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 0,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn model() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);

        let mut model = BoardModel::new(config);
        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: vec![
                    ft_core::BoardColumn {
                        id: "10".to_owned(),
                        name: "Открыто".to_owned(),
                        statuses: vec![EntityRef::new("1", "open", "Открыт")],
                    },
                    ft_core::BoardColumn {
                        id: "11".to_owned(),
                        name: "В работе".to_owned(),
                        statuses: vec![EntityRef::new("2", "inProgress", "В работе")],
                    },
                ],
                use_ranking: false,
            },
            issues: vec![issue("A-1", "Рельеф участка", "", None)],
            has_more: false,
        });
        model
    }

    #[test]
    fn empty_search_does_not_touch_the_board() {
        let mut model = model();
        model.search_text = "   ".to_owned();

        let effects = model.search("   ");

        assert!(effects.is_empty(), "пустой запрос не уходит на сервер");
        assert!(!model.is_searching());
        assert_eq!(model.issues.len(), 1);
    }

    #[test]
    fn search_asks_the_server_and_keeps_the_board() {
        let mut model = model();

        let effects = model.search("рельеф");

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::SearchBoard { board_id: 5, text, request_id: 2, .. })] if text == "рельеф"
        ));
        assert!(model.is_searching());
    }

    #[test]
    fn number_search_is_resolved_to_the_full_key() {
        let mut model = model();
        model.on_event(Event::BoardRefreshed {
            board_id: 5,
            issues: vec![
                issue("A-1", "Рельеф участка", "", None),
                issue("BACKEND-1362", "Не хватает локализации моделей", "", None),
            ],
        });

        let effects = model.search("1362");

        assert!(
            matches!(
                effects.as_slice(),
                [Effect::Worker(Command::SearchBoard { text, keys, .. })]
                    if text == "1362"
                        && keys.len() == 1
                        && keys[0].as_str() == "BACKEND-1362"
            ),
            "номер ключа должен разрешиться по загруженной доске: {effects:?}"
        );
    }

    #[test]
    fn key_match_ranks_above_comment_matches() {
        let mut model = model();
        model.search("1362");

        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![
                issue("A-1", "Ничего", "", None),
                issue("BACKEND-1362", "Не хватает локализации моделей", "", None),
            ],
        });

        assert_eq!(
            model.issues[0].key.as_str(),
            "BACKEND-1362",
            "задача, найденная по ключу, стоит первой"
        );
    }

    #[test]
    fn key_answer_accepts_the_full_key_and_its_number() {
        assert!(key_answers(&key("BACKEND-1362"), "backend-1362"));
        assert!(key_answers(&key("BACKEND-1362"), "1362"));
        assert!(!key_answers(&key("BACKEND-1362"), "1363"));
        assert!(!key_answers(&key("BACKEND-1362"), ""));
    }

    #[test]
    fn results_are_ranked_by_where_the_match_is() {
        let mut model = model();
        model.search("рельеф");

        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![
                issue("A-4", "Ничего", "", Some("Пётр Рельефов")),
                issue("A-3", "Ничего", "", None),
                issue("A-2", "Ничего", "Про рельеф участка", None),
                issue("A-1", "Рельеф участка", "", None),
            ],
        });

        let keys: Vec<&str> = model
            .issues
            .iter()
            .map(|issue| issue.key.as_str())
            .collect();
        assert_eq!(
            keys,
            ["A-1", "A-2", "A-3", "A-4"],
            "сначала заголовок, затем описание, затем комментарии, затем исполнитель"
        );
    }

    #[test]
    fn stale_search_answer_does_not_poison_the_board() {
        let mut model = model();
        model.search("рельеф");
        // Пока ответ едет, строку очистили — доска вернулась.
        model.search("");

        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-9", "Рельеф", "", None)],
        });

        assert!(!model.is_searching());
        assert_eq!(
            model.issues[0].key.as_str(),
            "A-1",
            "ответ на отменённый поиск не затирает доску"
        );
        assert_eq!(model.issues.len(), 1);
    }

    #[test]
    fn refresh_of_another_board_is_ignored() {
        let mut model = model();

        model.on_event(Event::BoardRefreshed {
            board_id: 7,
            issues: vec![issue("A-7", "Чужая доска", "", None)],
        });

        assert_eq!(model.issues[0].key.as_str(), "A-1");
        assert_eq!(model.issues.len(), 1);
    }

    #[test]
    fn clearing_search_returns_the_whole_board() {
        let mut model = model();
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-9", "Рельеф", "", None)],
        });
        assert_eq!(model.issues.len(), 1);

        model.search("");

        assert!(!model.is_searching());
        assert_eq!(model.issues.len(), 1, "доска вернулась");
        assert_eq!(model.issues[0].key.as_str(), "A-1");
    }

    #[test]
    fn board_reload_does_not_erase_search_results() {
        let mut model = model();
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-9", "Рельеф", "", None)],
        });

        model.on_event(Event::BoardRefreshed {
            board_id: 5,
            issues: vec![issue("A-1", "Рельеф участка", "", None)],
        });

        assert_eq!(
            model.issues[0].key.as_str(),
            "A-9",
            "результаты поиска остаются на месте"
        );
    }

    #[test]
    fn new_issue_during_search_goes_to_the_board_not_the_results() {
        let mut model = model();
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-9", "Рельеф", "", None)],
        });

        let mut created = issue("A-10", "Новая задача", "", None);
        created.comments_count = 0;
        model.on_event(Event::IssueCreated(Some(Box::new(created))));

        assert!(model.is_searching());
        assert_eq!(
            model
                .issues
                .iter()
                .map(|card| card.key.as_str())
                .collect::<Vec<_>>(),
            ["A-9"],
            "новая задача не подмешивается в результаты чужого запроса"
        );
        assert!(
            model
                .board_issues
                .iter()
                .any(|card| card.key.as_str() == "A-10"),
            "новая задача сразу попадает в полный список доски"
        );

        model.search("");

        assert!(!model.is_searching());
        assert_eq!(model.issues[0].key.as_str(), "A-10");
        assert!(model.issues.iter().any(|card| card.key.as_str() == "A-1"));
    }

    #[test]
    fn linked_issue_during_search_goes_to_the_board_not_the_results() {
        let mut model = model();
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-9", "Рельеф", "", None)],
        });

        model.on_event(Event::LinkedIssueCreated {
            key: key("A-1"),
            issue: Box::new(issue("A-11", "Связанная", "", None)),
            link: Err("связь не добавилась".to_owned()),
        });

        assert_eq!(model.issues.len(), 1, "результаты поиска не изменились");
        assert!(model
            .board_issues
            .iter()
            .any(|card| card.key.as_str() == "A-11"));
        model.search("");
        assert!(model.issues.iter().any(|card| card.key.as_str() == "A-11"));
    }

    #[test]
    fn saved_title_during_search_stays_updated_after_clearing_it() {
        let mut model = model();
        model.open_issue(key("A-1"));
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-1", "Рельеф участка", "", None)],
        });

        model.start_title_edit();
        model.save_title("Новое название".to_owned());
        model.on_event(Event::Saved {
            key: key("A-1"),
            field: SavedField::Title,
            issue: Box::new(issue("A-1", "Новое название", "", None)),
        });

        assert_eq!(
            model.issues[0].summary, "Новое название",
            "видимая карточка обновлена сразу"
        );
        model.search("");
        assert_eq!(
            model.issues[0].summary, "Новое название",
            "после возврата к доске сохранённый заголовок не откатывается"
        );
    }

    #[test]
    fn moved_card_during_search_keeps_its_status_after_clearing_it() {
        let mut model = model();
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-1", "Рельеф участка", "", None)],
        });

        let effects = model.move_issue_to_status(&key("A-1"), "inProgress");
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::MoveIssue { to_status, .. })] if to_status == "inProgress"
        ));
        model.on_event(Event::IssueMoved { key: key("A-1") });

        model.search("");
        assert_eq!(
            model.issues[0].status.key, "inProgress",
            "перенос не откатывается после очистки поиска"
        );
    }

    #[test]
    fn comment_added_during_search_updates_the_board_counter() {
        let mut model = model();
        model.open_issue(key("A-1"));
        model.search("рельеф");
        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id: 2,
            issues: vec![issue("A-1", "Рельеф участка", "", None)],
        });

        model.on_event(Event::CommentAdded {
            key: key("A-1"),
            comment: Comment {
                id: "7".to_owned(),
                long_id: None,
                text: "Новый комментарий".to_owned(),
                author: None,
                created_at: None,
            },
        });

        model.search("");
        assert_eq!(
            model.issues[0].comments_count, 1,
            "счётчик комментариев сохраняется и на карточке доски"
        );
    }
}

#[cfg(test)]
mod panel_tests {
    use super::*;
    use ft_core::{HistoryChange, HistoryKind};

    fn key(value: &str) -> IssueKey {
        IssueKey::parse(value).expect("ключ корректен")
    }

    fn comment(id: &str, text: &str) -> Comment {
        Comment {
            id: id.to_owned(),
            long_id: None,
            text: text.to_owned(),
            author: Some(User::new("1", "Иван Петров")),
            created_at: None,
        }
    }

    /// Модель с открытой задачей и одним комментарием.
    fn model() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        let mut model = BoardModel::new(config);

        // Доска загружена до открытия задачи: так карточки новой задачи
        // проверяются на принадлежность доске.
        model.on_event(Event::Board {
            board: board(),
            issues: vec![issue_with_key("A-1")],
            has_more: false,
        });

        let issue = issue_with_key("A-1");
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue),
            cached: false,
        });
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: vec![comment("7", "Старый текст")],
            attachments: Vec::new(),
            cached: false,
        });
        model
    }

    fn board() -> Board {
        Board {
            id: 5,
            name: "Пять".to_owned(),
            columns: Vec::new(),
            use_ranking: false,
        }
    }

    fn issue_with_key(value: &str) -> Issue {
        Issue {
            key: key(value),
            summary: "Задача".to_owned(),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: Some(EntityRef::new("1", "ARCHGAN", "Генератор")),
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
            comments_count: 1,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    /// Найденная задача: заголовок и описание важны расстановке.
    fn found(value: &str, summary: &str, description: &str) -> Issue {
        Issue {
            summary: summary.to_owned(),
            description: description.to_owned(),
            ..issue_with_key(value)
        }
    }

    #[test]
    fn markdown_is_parsed_when_issue_and_comments_arrive() {
        let model = model();
        let open = model.open.as_ref().expect("задача открыта");

        assert!(
            open.description_doc.is_some(),
            "описание разобрано при загрузке"
        );
        assert!(
            open.comment_docs.contains_key("7"),
            "комментарий разобран при загрузке"
        );
    }

    fn history_event() -> HistoryEntry {
        HistoryEntry {
            id: "event-1".to_owned(),
            author: Some(User::new("1", "Егор Смирнов")),
            at: None,
            kind: HistoryKind::Updated,
            changes: vec![HistoryChange {
                title: "Статус".to_owned(),
                before: Some("Новый".to_owned()),
                after: Some("В работе".to_owned()),
                removed: false,
            }],
        }
    }

    #[test]
    fn bottom_tab_defaults_to_comments_and_resets_on_reopen() {
        let mut model = model();
        assert_eq!(
            model.open.as_ref().expect("задача открыта").bottom_tab,
            IssueTab::Comments
        );

        model.open.as_mut().expect("задача открыта").bottom_tab = IssueTab::History;
        model.open_issue(key("A-2"));

        assert_eq!(
            model.open.as_ref().expect("задача открыта").bottom_tab,
            IssueTab::Comments,
            "при открытии другой задачи снова показываются комментарии"
        );
    }

    #[test]
    fn history_event_populates_only_the_matching_open_issue() {
        let mut model = model();
        assert!(model
            .open
            .as_ref()
            .expect("задача открыта")
            .history
            .is_none());

        let effects = model.on_event(Event::IssueHistory {
            key: key("A-1"),
            history: Ok(vec![history_event()]),
        });
        assert!(effects.is_empty());
        let stored = model
            .open
            .as_ref()
            .expect("задача открыта")
            .history
            .as_ref()
            .expect("история пришла")
            .as_ref()
            .expect("история разобрана");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].kind.label(), "задача обновлена");

        model.on_event(Event::IssueHistory {
            key: key("A-2"),
            history: Ok(Vec::new()),
        });
        assert_eq!(
            model
                .open
                .as_ref()
                .expect("задача открыта")
                .history
                .as_ref()
                .expect("история на месте")
                .as_ref()
                .expect("успешная история")
                .len(),
            1,
            "запоздавший ответ другой задачи не затирает открытую"
        );
    }

    #[test]
    fn history_load_error_is_available_to_the_tab() {
        let mut model = model();
        model.on_event(Event::IssueHistory {
            key: key("A-1"),
            history: Err("нет доступа к истории".to_owned()),
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(open.history, Some(Err("нет доступа к истории".to_owned())));
        assert_eq!(open.bottom_tab, IssueTab::Comments);
    }

    #[test]
    fn parsed_description_is_reused_when_only_status_changes() {
        let mut model = model();
        let first = model
            .open
            .as_ref()
            .and_then(|open| open.description_doc.clone())
            .expect("описание разобрано");

        let mut updated = issue_with_key("A-1");
        updated.status = EntityRef::new("2", "inProgress", "В работе");
        model.on_event(Event::IssueOpened {
            issue: Box::new(updated),
            cached: false,
        });

        let second = model
            .open
            .as_ref()
            .and_then(|open| open.description_doc.clone())
            .expect("описание разобрано");
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "при том же описании дерево не разбирается заново"
        );
    }

    #[test]
    fn edited_comment_gets_a_fresh_parsed_document() {
        let mut model = model();
        let first = model
            .open
            .as_ref()
            .and_then(|open| open.comment_docs.get("7").cloned())
            .expect("комментарий разобран");

        model.on_event(Event::CommentUpdated {
            key: key("A-1"),
            comment: comment("7", "**Новый** текст"),
        });

        let second = model
            .open
            .as_ref()
            .and_then(|open| open.comment_docs.get("7").cloned())
            .expect("комментарий разобран");
        assert!(
            !std::sync::Arc::ptr_eq(&first, &second),
            "изменённый комментарий разбирается заново"
        );
    }

    #[test]
    fn comment_edit_sends_new_text() {
        let mut model = model();
        model.start_comment_edit("7", "Старый текст");
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .comment_edit_draft = "  Новый текст  ".to_owned();

        let effects = model.save_comment_edit();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::EditComment {
                key,
                comment_id,
                text,
                ..
            })]
                if key.as_str() == "A-1" && comment_id == "7" && text == "Новый текст"
        ));
    }

    #[test]
    fn empty_comment_edit_is_refused_before_request() {
        let mut model = model();
        model.start_comment_edit("7", "Старый текст");
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .comment_edit_draft = "   ".to_owned();

        let effects = model.save_comment_edit();

        assert!(effects.is_empty(), "запрос не отправляется");
        assert!(matches!(&model.notice, Some(text) if text.contains("пустым")));
    }

    #[test]
    fn comment_update_replaces_text_and_closes_the_editor() {
        let mut model = model();
        model.start_comment_edit("7", "Старый текст");

        model.on_event(Event::CommentUpdated {
            key: key("A-1"),
            comment: comment("7", "Новый текст"),
        });

        let open = model.open.as_ref().expect("задача открыта");
        let comments = open.comments.as_ref().expect("комментарии есть");
        assert_eq!(comments[0].text, "Новый текст");
        assert!(open.editing_comment.is_none());
    }

    #[test]
    fn link_is_added_from_the_panel() {
        let mut model = model();
        model.open_link_dialog();
        model.pick_link_issue(&key("ARCHGAN-9"));

        let effects = model.submit_link_find();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::AddLink { key, relationship, target })]
                if key.as_str() == "A-1" && relationship == "relates"
                    && target == "ARCHGAN-9"
        ));
    }

    fn image_attachment(id: &str) -> Attachment {
        Attachment {
            id: id.to_owned(),
            name: "screenshot.png".to_owned(),
            mime_type: "image/png".to_owned(),
            size: 2048,
            content_url: format!("https://api/tracker/attachments/{id}"),
            thumbnail_url: Some(format!("https://api/tracker/attachments/{id}/thumb")),
            width: Some(800),
            height: Some(600),
            comment_id: None,
        }
    }

    fn file_attachment(id: &str) -> Attachment {
        Attachment {
            name: "spec.pdf".to_owned(),
            mime_type: "application/pdf".to_owned(),
            ..image_attachment(id)
        }
    }

    #[test]
    fn clicking_an_attachment_opens_preview_and_loads_the_full_image() {
        let mut model = model();
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: vec![image_attachment("11")],
            cached: false,
        });

        let effects = model.open_preview(&image_attachment("11"));

        assert_eq!(
            model
                .preview
                .as_ref()
                .map(|preview| preview.attachment.id.as_str()),
            Some("11")
        );
        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::LoadImage { url, .. }) if url.ends_with("/attachments/11")
            )),
            "просим полную картинку: {effects:?}"
        );

        model.close_preview();
        assert!(model.preview.is_none());
    }

    #[test]
    fn file_preview_does_not_ask_for_an_image() {
        let mut model = model();
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: vec![file_attachment("12")],
            cached: false,
        });

        let effects = model.open_preview(&file_attachment("12"));

        assert!(effects.is_empty(), "для pdf картинку не грузим");
        assert!(model.preview.is_some());
    }

    #[test]
    fn removal_asks_and_then_deletes() {
        let mut model = model();
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: vec![file_attachment("12")],
            cached: false,
        });

        model.ask_remove_attachment(&file_attachment("12"));
        assert!(model.confirm_remove.is_some());

        let effects = model.remove_attachment();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::RemoveAttachment { attachment_id, .. })]
                if attachment_id == "12"
        ));
        assert!(model.confirm_remove.is_none(), "подтверждение сброшено");
    }

    #[test]
    fn removed_attachment_disappears_from_the_panel() {
        let mut model = model();
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: vec![file_attachment("12")],
            cached: false,
        });
        model.open_preview(&file_attachment("12"));

        model.on_event(Event::AttachmentRemoved {
            key: key("A-1"),
            attachment_id: "12".to_owned(),
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert!(open.attachments.as_ref().expect("вложения").is_empty());
        assert!(model.preview.is_none(), "превью закрылось");
    }

    #[test]
    fn saved_attachment_is_reported_with_its_path() {
        let mut model = model();

        model.on_event(Event::AttachmentSaved {
            name: "spec.pdf".to_owned(),
            path: std::path::PathBuf::from(r"C:\Temp\spec.pdf"),
        });

        assert!(matches!(&model.notice, Some(text) if text.contains("spec.pdf")));
    }

    #[test]
    fn image_attachment_gets_a_thumbnail_even_without_text() {
        let mut model = model();

        let effects = model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: vec![image_attachment("15")],
            cached: false,
        });

        assert!(
            effects.iter().any(|effect| matches!(
                effect,
                Effect::Worker(Command::LoadImage { url, .. }) if url.ends_with("/thumb")
            )),
            "миниатюра для плитки: {effects:?}"
        );
    }

    #[test]
    fn link_dialog_searches_across_issues() {
        let mut model = model();
        model.open_link_dialog();

        let effects = model.search_for_link("рельеф");

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::SearchIssues { text, .. })] if text == "рельеф"
        ));
        assert!(model.link_dialog.results.is_none(), "пока идёт поиск");
    }

    #[test]
    fn link_search_resolves_a_number_to_the_full_key() {
        let mut model = model();
        model.on_event(Event::BoardRefreshed {
            board_id: 5,
            issues: vec![
                found("A-1", "Рельеф участка", ""),
                found("BACKEND-1380", "Сделать поддержку рельефа", ""),
            ],
        });
        model.open_link_dialog();

        let effects = model.search_for_link("1380");

        assert!(
            matches!(
                effects.as_slice(),
                [Effect::Worker(Command::SearchIssues { text, keys, .. })]
                    if text == "1380"
                        && keys.len() == 1
                        && keys[0].as_str() == "BACKEND-1380"
            ),
            "номер ключа должен разрешиться так же, как в поиске над доской: {effects:?}"
        );
    }

    #[test]
    fn link_search_ranks_the_same_way_as_the_board() {
        let mut model = model();
        model.open_link_dialog();
        model.search_for_link("рельеф");
        let request_id = model.link_dialog.search_request;

        model.on_event(Event::IssueSearch {
            request_id,
            issues: vec![
                found("A-2", "Ничего", "Рельеф упомянут в описании"),
                found("BACKEND-1380", "Рельеф участка", ""),
            ],
        });

        let results = model
            .link_dialog
            .results
            .as_ref()
            .expect("результаты пришли");
        assert_eq!(
            results[0].key.as_str(),
            "BACKEND-1380",
            "совпадение в заголовке важнее совпадения в описании"
        );
    }

    #[test]
    fn stale_link_search_is_ignored() {
        let mut model = model();
        model.open_link_dialog();
        model.search_for_link("рельеф");

        model.on_event(Event::IssueSearch {
            request_id: model.link_dialog.search_request + 1,
            issues: vec![issue_with_key("A-9")],
        });

        assert!(
            model.link_dialog.results.is_none(),
            "ответ на прежний запрос не должен показываться"
        );
    }

    #[test]
    fn picked_issue_is_linked() {
        let mut model = model();
        model.open_link_dialog();
        let request_id = model.link_dialog.search_request;
        model.on_event(Event::IssueSearch {
            request_id,
            issues: vec![issue_with_key("ARCHGAN-9")],
        });
        model.pick_link_issue(&key("ARCHGAN-9"));
        model.link_dialog.relationship = "is dependent by".to_owned();

        let effects = model.submit_link_find();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::AddLink { target, relationship, .. })]
                if target == "ARCHGAN-9" && relationship == "is dependent by"
        ));
        assert!(model.link_dialog.busy, "второй запрос не отправить");
    }

    #[test]
    fn link_without_picked_issue_is_refused() {
        let mut model = model();
        model.open_link_dialog();

        let effects = model.submit_link_find();

        assert!(effects.is_empty());
        assert!(
            matches!(&model.link_dialog.error, Some(text) if text.contains("Выберите")),
            "ошибка видна в самом диалоге"
        );
        assert!(!model.link_dialog.busy);
    }

    #[test]
    fn link_failure_is_shown_in_the_dialog_and_unlocks_it() {
        let mut model = model();
        model.open_link_dialog();
        let request_id = model.link_dialog.search_request;
        model.on_event(Event::IssueSearch {
            request_id,
            issues: vec![issue_with_key("ARCHGAN-9")],
        });
        model.pick_link_issue(&key("ARCHGAN-9"));
        model.submit_link_find();

        model.on_event(Event::LinkFailed("Трекер отклонил связь".to_owned()));

        assert_eq!(
            model.link_dialog.error.as_deref(),
            Some("Трекер отклонил связь")
        );
        assert!(!model.link_dialog.busy, "после ошибки можно повторить");
        assert!(model.link_dialog.visible, "набранное не теряется");
    }

    #[test]
    fn new_issue_can_be_created_and_linked() {
        let mut model = model();
        model.open_link_dialog();
        model.link_dialog.tab = LinkTab::Create;
        model.link_dialog.queue = "ARCHGAN".to_owned();
        model.link_dialog.summary = "  Новая по связи  ".to_owned();

        let effects = model.submit_link_create();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::CreateLinkedIssue { queue, summary, .. })]
                if queue == "ARCHGAN" && summary == "Новая по связи"
        ));
        assert!(model.link_dialog.busy);
    }

    #[test]
    fn created_link_issue_appears_on_the_board() {
        let mut model = model();
        model.open.as_mut().expect("задача открыта").links = Some(Vec::new());
        model.open_link_dialog();

        model.on_event(Event::LinkedIssueCreated {
            key: key("A-1"),
            issue: Box::new(issue_with_key("A-7")),
            link: Ok(Link {
                id: "3".to_owned(),
                direction: ft_core::LinkDirection::Outward,
                link_type: "relates".to_owned(),
                label: "связана с".to_owned(),
                target_key: key("A-7"),
                target_summary: "Новая по связи".to_owned(),
                target_status: None,
                target_status_category: None,
                target_assignee: None,
            }),
        });

        assert!(!model.link_dialog.visible, "диалог закрылся");
        assert!(
            model.issues.iter().any(|issue| issue.key.as_str() == "A-7"),
            "карточка новой задачи видна сразу"
        );
        assert_eq!(
            model
                .open
                .as_ref()
                .and_then(|open| open.links.as_ref())
                .map(Vec::len),
            Some(1),
            "связь добавлена в панель"
        );
    }

    #[test]
    fn created_issue_without_link_reports_both_halves() {
        let mut model = model();
        model.open_link_dialog();

        model.on_event(Event::LinkedIssueCreated {
            key: key("A-1"),
            issue: Box::new(issue_with_key("A-7")),
            link: Err("Трекер отклонил связь".to_owned()),
        });

        assert!(!model.link_dialog.visible, "повтор создал бы дубль");
        assert!(model.issues.iter().any(|issue| issue.key.as_str() == "A-7"));
        assert!(
            matches!(&model.status, Status::Failed(text) if text.contains("A-7") && text.contains("связь не добавлена")),
            "видно, что задача создана, а связи нет: {:?}",
            model.status
        );
    }

    #[test]
    fn closing_the_issue_closes_the_link_dialog() {
        let mut model = model();
        model.open_link_dialog();

        model.close_issue();

        assert!(
            !model.link_dialog.visible,
            "без открытой задачи диалог связывать нечего"
        );
    }

    #[test]
    fn link_type_change_recreates_the_link() {
        let mut model = model();
        model.open.as_mut().expect("задача открыта").links = Some(Vec::new());
        model.on_event(Event::LinkAdded {
            key: key("A-1"),
            link: Link {
                id: "3".to_owned(),
                direction: ft_core::LinkDirection::Outward,
                link_type: "relates".to_owned(),
                label: "связана с".to_owned(),
                target_key: key("A-9"),
                target_summary: "Другая".to_owned(),
                target_status: None,
                target_status_category: None,
                target_assignee: None,
            },
        });

        let links = model
            .open
            .as_ref()
            .expect("открыта")
            .links
            .clone()
            .expect("есть");
        let effects = model.change_link_type(&links[0], "blocks");

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::ChangeLinkType { link_id, target, relationship, .. })]
                if link_id == "3" && target == "A-9" && relationship == "blocks"
        ));

        model.on_event(Event::LinkReplaced {
            key: key("A-1"),
            old_id: "3".to_owned(),
            link: Link {
                id: "4".to_owned(),
                direction: ft_core::LinkDirection::Outward,
                link_type: "blocks".to_owned(),
                label: "блокирует".to_owned(),
                target_key: key("A-9"),
                target_summary: "Другая".to_owned(),
                target_status: None,
                target_status_category: None,
                target_assignee: None,
            },
        });

        let links = model
            .open
            .as_ref()
            .expect("открыта")
            .links
            .clone()
            .expect("есть");
        assert_eq!(links.len(), 1, "связь заменена, а не добавлена");
        assert_eq!(links[0].link_type, "blocks");
    }

    #[test]
    fn added_link_appears_in_the_panel() {
        let mut model = model();
        model.open.as_mut().expect("задача открыта").links = Some(Vec::new());

        model.on_event(Event::LinkAdded {
            key: key("A-1"),
            link: Link {
                id: "3".to_owned(),
                direction: ft_core::LinkDirection::Outward,
                link_type: "relates".to_owned(),
                label: "связана с".to_owned(),
                target_key: key("A-9"),
                target_summary: "Другая".to_owned(),
                target_status: None,
                target_status_category: None,
                target_assignee: None,
            },
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(open.links.as_ref().expect("связи есть").len(), 1);
        assert!(!model.link_dialog.visible, "диалог закрылся");
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;

    fn key(value: &str) -> IssueKey {
        IssueKey::parse(value).expect("ключ корректен")
    }

    fn issue(value: &str, status: (&str, &str), comments: u32, assignee: Option<&str>) -> Issue {
        Issue {
            key: key(value),
            summary: format!("Задача {value}"),
            description: String::new(),
            status: EntityRef::new("1", status.0, status.1),
            issue_type: None,
            priority: None,
            queue: None,
            assignee: assignee.map(|id| User::new(id, format!("Сотрудник {id}"))),
            created_at: None,
            updated_at: None,
            board_ids: Vec::new(),
            comments_count: comments,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn model() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        let mut model = BoardModel::new(config);
        model.myself = Some(User::new("me", "Я"));
        model
    }

    /// Тексты сегодняшних уведомлений: по ним видно, каким вышел вид события.
    fn texts(model: &BoardModel) -> Vec<&str> {
        model
            .notifications
            .iter()
            .map(|item| item.text.as_str())
            .collect()
    }

    fn with_priority(mut issue: Issue, title: &str) -> Issue {
        issue.priority = Some(EntityRef::new("3", "normal", title));
        issue
    }

    fn with_deadline(mut issue: Issue, date: (i32, u32, u32)) -> Issue {
        issue.deadline = chrono::NaiveDate::from_ymd_opt(date.0, date.1, date.2);
        issue
    }

    #[test]
    fn first_check_only_remembers_state() {
        let mut model = model();

        let effects = model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        assert!(model.notifications.is_empty(), "первый раз не шумим");
        assert_eq!(model.config.watch.len(), 1);
        assert_eq!(
            model.config.watch_version,
            crate::config::WATCH_SNAPSHOT_VERSION,
            "формат снимка записан"
        );
        assert!(model.config.last_watch.is_some());
        assert!(matches!(effects.as_slice(), [Effect::Persist]));
    }

    #[test]
    fn new_comment_and_status_change_are_reported() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 1, Some("me"))]);

        model.apply_watch(vec![issue(
            "A-1",
            ("inProgress", "В работе"),
            2,
            Some("me"),
        )]);

        let texts = texts(&model).to_vec();
        assert!(
            texts.contains(&"Новый комментарий"),
            "комментарий: {texts:?}"
        );
        assert!(
            texts.contains(&"Статус: Открыт → В работе"),
            "статус: {texts:?}"
        );
        assert_eq!(model.unread_notifications(), 2);
    }

    /// Главная причина жалобы «на любое обновление пишет, что назначили
    /// задачу»: ответ проверки содержит только изменившиеся задачи, поэтому
    /// задача, которую правили после паузы в опросе, приходила как новая.
    #[test]
    fn change_after_a_gap_keeps_its_kind() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        // Проверка, в ответ которой задача не попала: за последние 10 минут
        // её не меняли, и снимок прошлой версии её бы потерял.
        model.apply_watch(Vec::new());
        assert_eq!(model.config.watch.len(), 1, "снимок переживает проверку");

        model.apply_watch(vec![issue(
            "A-1",
            ("inProgress", "В работе"),
            0,
            Some("me"),
        )]);

        assert_eq!(
            texts(&model),
            vec!["Статус: Открыт → В работе"],
            "изменение статуса не должно выглядеть назначением"
        );
    }

    #[test]
    fn assignment_to_me_is_named() {
        let mut model = model();

        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("other"))]);
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        assert_eq!(
            texts(&model),
            vec!["Вам назначили задачу"],
            "смена исполнителя на себя"
        );
    }

    #[test]
    fn task_taken_off_me_is_reported() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("other"))]);

        assert_eq!(texts(&model), vec!["Задачу сняли с вас"]);
    }

    #[test]
    fn new_issue_assigned_to_me_is_reported() {
        let mut model = model();
        model.apply_watch(Vec::new());

        model.apply_watch(vec![issue("A-2", ("open", "Открыт"), 0, Some("me"))]);

        assert_eq!(
            model.notifications.first().map(|item| item.text.as_str()),
            Some("Вам назначили задачу")
        );
    }

    /// Задача из наблюдения впервые попала в ответ: что именно изменилось,
    /// Трекер не рассказывает, поэтому вид события честно общий.
    #[test]
    fn first_sight_of_a_followed_issue_is_a_generic_change() {
        let mut model = model();
        model.apply_watch(Vec::new());

        model.apply_watch(vec![issue("A-2", ("open", "Открыт"), 3, Some("other"))]);

        assert_eq!(texts(&model), vec!["Изменения в задаче"]);
    }

    #[test]
    fn priority_deadline_and_title_changes_are_reported() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        let mut renamed =
            with_priority(issue("A-1", ("open", "Открыт"), 0, Some("me")), "Критичный");
        renamed.summary = "Другое название".to_owned();
        model.apply_watch(vec![with_deadline(renamed, (2026, 12, 20))]);

        let texts = texts(&model).to_vec();
        assert!(
            texts.contains(&"Приоритет: без приоритета → Критичный"),
            "приоритет: {texts:?}"
        );
        assert!(texts.contains(&"Срок: 20.12.2026"), "срок: {texts:?}");
        assert!(texts.contains(&"Заголовок изменён"), "заголовок: {texts:?}");
    }

    #[test]
    fn deadline_removal_is_reported() {
        let mut model = model();
        model.apply_watch(vec![with_deadline(
            issue("A-1", ("open", "Открыт"), 0, Some("me")),
            (2026, 12, 20),
        )]);

        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);

        assert_eq!(texts(&model), vec!["Срок снят"]);
    }

    #[test]
    fn several_new_comments_are_counted() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 1, Some("me"))]);

        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 4, Some("me"))]);

        assert_eq!(texts(&model), vec!["Новых комментариев: 3"]);
    }

    #[test]
    fn nothing_changed_gives_no_notifications() {
        let mut model = model();
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 1, Some("me"))]);

        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 1, Some("me"))]);

        assert!(model.notifications.is_empty());
    }

    /// Снимок старого формата не знает о новых полях: по нему любое изменение
    /// приоритета или срока выглядело бы настоящим.
    #[test]
    fn old_snapshot_format_is_only_remembered() {
        let mut model = model();
        model.config.last_watch = Some("2026-12-09 10:00:00".to_owned());
        model.config.watch_version = 1;
        model.config.watch = vec![
            WatchedIssue {
                key: "A-1".to_owned(),
                status: "open".to_owned(),
                status_display: "Открыт".to_owned(),
                assignee: Some("me".to_owned()),
                comments: 0,
                ..WatchedIssue::default()
            },
            WatchedIssue {
                key: "A-2".to_owned(),
                status: "open".to_owned(),
                status_display: "Открыт".to_owned(),
                assignee: Some("me".to_owned()),
                comments: 0,
                ..WatchedIssue::default()
            },
        ];

        model.apply_watch(vec![with_priority(
            with_deadline(
                issue("A-1", ("inProgress", "В работе"), 1, Some("me")),
                (2026, 12, 20),
            ),
            "Критичный",
        )]);

        assert!(
            model.notifications.is_empty(),
            "после обновления не шумим: {:?}",
            texts(&model)
        );
        assert_eq!(
            model.config.watch_version,
            crate::config::WATCH_SNAPSHOT_VERSION
        );
        assert_eq!(
            model.config.watch.len(),
            1,
            "старый снимок заменён, а не дополнен: у его записей нет новых полей"
        );
        let saved = &model.config.watch[0];
        assert_eq!(saved.key, "A-1");
        assert_eq!(saved.status, "inProgress");
        assert_eq!(saved.priority.as_deref(), Some("normal"));
        assert_eq!(saved.deadline.as_deref(), Some("2026-12-20"));
    }

    /// Снимок не растёт бесконечно: давно не попадавшиеся задачи уходят.
    #[test]
    fn snapshot_is_capped() {
        let mut model = model();
        let watched = WATCH_SNAPSHOT_LIMIT - 100;
        let first: Vec<Issue> = (0..watched)
            .map(|index| issue(&format!("A-{index}"), ("open", "Открыт"), 0, Some("me")))
            .collect();
        model.apply_watch(first);
        assert_eq!(model.config.watch.len(), watched);

        // Вторая проверка приносит столько же новых задач: вместе их больше
        // предела, и уходят как раз давно не попадавшиеся.
        let fresh: Vec<Issue> = (0..watched)
            .map(|index| issue(&format!("B-{index}"), ("open", "Открыт"), 0, Some("me")))
            .collect();
        model.apply_watch(fresh);

        assert_eq!(model.config.watch.len(), WATCH_SNAPSHOT_LIMIT);
        let keys: Vec<&str> = model
            .config
            .watch
            .iter()
            .map(|item| item.key.as_str())
            .collect();
        let newest = format!("B-{}", watched - 1);
        assert!(keys.contains(&newest.as_str()), "свежие задачи остаются");
        assert!(
            keys.contains(&"A-0"),
            "старые уходят только при переполнении"
        );
        assert!(
            !keys.contains(&"A-199"),
            "давно не попадавшиеся задачи вытеснены"
        );
    }

    #[test]
    fn read_clears_the_counter() {
        let mut model = model();
        model.apply_watch(Vec::new());
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);
        assert_eq!(model.unread_notifications(), 1);

        model.read_notifications();

        assert_eq!(model.unread_notifications(), 0);
        assert_eq!(model.notifications.len(), 1, "сами уведомления остаются");
    }

    #[test]
    fn clear_removes_notifications_and_unread_counter() {
        let mut model = model();
        model.apply_watch(Vec::new());
        model.apply_watch(vec![issue("A-1", ("open", "Открыт"), 0, Some("me"))]);
        assert_eq!(model.unread_notifications(), 1);

        model.clear_notifications();

        assert!(model.notifications.is_empty());
        assert_eq!(model.unread_notifications(), 0);
    }

    #[test]
    fn checking_uses_the_saved_moment() {
        let mut model = model();
        model.config.last_watch = Some("2026-12-09 10:00:00".to_owned());

        let effects = model.check_watch();

        assert!(matches!(
            effects.as_slice(),
            [Effect::Worker(Command::CheckWatch { since })] if since == "2026-12-09 10:00:00"
        ));
    }
}

#[cfg(test)]
mod sort_tests {
    use super::*;
    use chrono::TimeZone;

    fn key(value: &str) -> IssueKey {
        IssueKey::parse(value).expect("ключ корректен")
    }

    fn moment(day: u32) -> chrono::DateTime<chrono::FixedOffset> {
        chrono::FixedOffset::east_opt(3 * 3600)
            .expect("часовой пояс")
            .with_ymd_and_hms(2026, 12, day, 10, 0, 0)
            .single()
            .expect("момент существует")
    }

    fn issue(value: &str, created: u32, updated: u32, priority: Option<&str>) -> Issue {
        Issue {
            key: key(value),
            summary: format!("Задача {value}"),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: priority.map(|key| EntityRef::new("1", key, key)),
            queue: None,
            assignee: None,
            created_at: Some(moment(created)),
            updated_at: Some(moment(updated)),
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

    fn model() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        let mut model = BoardModel::new(config);
        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: Vec::new(),
                use_ranking: false,
            },
            issues: vec![
                issue("A-2", 2, 9, Some("trivial")),
                issue("A-3", 3, 8, Some("critical")),
                issue("A-1", 1, 7, Some("normal")),
            ],
            has_more: false,
        });
        model
    }

    fn keys(model: &BoardModel) -> Vec<String> {
        model
            .sorted_issues()
            .iter()
            .map(|issue| issue.key.as_str().to_owned())
            .collect()
    }

    /// Порядок карточек на экране: так доска показывает задачи в кадре.
    fn displayed(model: &BoardModel) -> Vec<String> {
        model
            .displayed_issues()
            .iter()
            .map(|issue| issue.key.as_str().to_owned())
            .collect()
    }

    #[test]
    fn default_order_is_oldest_first() {
        let model = model();
        assert_eq!(keys(&model), ["A-1", "A-2", "A-3"]);
    }

    #[test]
    fn direction_toggles_and_newest_goes_first() {
        let mut model = model();
        model.set_sort(SortKey::Created);
        assert!(model.sort.descending);
        assert_eq!(keys(&model), ["A-3", "A-2", "A-1"]);

        model.toggle_sort_direction();
        assert_eq!(keys(&model), ["A-1", "A-2", "A-3"]);
    }

    #[test]
    fn sorting_by_update_and_priority() {
        let mut model = model();
        model.set_sort(SortKey::Updated);
        assert_eq!(keys(&model), ["A-1", "A-3", "A-2"], "по времени изменения");

        model.set_sort(SortKey::Priority);
        assert_eq!(keys(&model), ["A-3", "A-1", "A-2"], "важные выше");
    }

    #[test]
    fn board_shows_issues_in_the_chosen_order() {
        let mut model = model();
        assert_eq!(
            displayed(&model),
            ["A-1", "A-2", "A-3"],
            "по умолчанию старые сверху"
        );

        model.toggle_sort_direction();
        assert_eq!(displayed(&model), ["A-3", "A-2", "A-1"]);
    }

    #[test]
    fn issues_without_a_date_stay_at_the_end() {
        let mut model = model();
        let mut undated = issue("A-9", 1, 1, None);
        undated.created_at = None;

        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: Vec::new(),
                use_ranking: false,
            },
            issues: vec![undated, issue("A-1", 1, 1, None), issue("A-3", 3, 3, None)],
            has_more: false,
        });

        assert_eq!(
            displayed(&model),
            ["A-1", "A-3", "A-9"],
            "старые сверху, задача без даты в конце"
        );

        model.toggle_sort_direction();
        assert_eq!(
            displayed(&model),
            ["A-3", "A-1", "A-9"],
            "новые сверху, задача без даты всё равно в конце"
        );
    }

    #[test]
    fn search_results_keep_the_order_of_matches() {
        let mut model = model();
        // Сортировка включена, но к результатам поиска она не применяется:
        // иначе лучшее совпадение утонуло бы среди прочих.
        model.set_sort(SortKey::Priority);

        let effects = model.search("рельеф");
        let request_id = match effects.as_slice() {
            [Effect::Worker(Command::SearchBoard { request_id, .. })] => *request_id,
            other => panic!("неожиданные эффекты: {other:?}"),
        };

        let mut title_match = issue("A-4", 5, 1, Some("trivial"));
        title_match.summary = "Рельеф участка".to_owned();
        let mut text_match = issue("A-9", 1, 5, Some("critical"));
        text_match.summary = "Другое".to_owned();
        text_match.description = "Про рельеф участка".to_owned();

        model.on_event(Event::BoardSearch {
            board_id: 5,
            request_id,
            issues: vec![text_match, title_match],
        });

        assert_eq!(
            displayed(&model),
            ["A-4", "A-9"],
            "первым идёт совпадение в заголовке, хотя по приоритету и дате оно хуже"
        );
    }

    #[test]
    fn active_users_come_from_the_board() {
        let mut model = model();

        assert!(model.active_users().is_empty(), "исполнителей нет");

        let mut assigned = issue("A-1", 1, 1, None);
        assigned.assignee = Some(User::new("42", "Иван"));
        model.on_event(Event::Board {
            board: Board {
                id: 5,
                name: "Пять".to_owned(),
                columns: Vec::new(),
                use_ranking: false,
            },
            issues: vec![assigned],
            has_more: false,
        });

        assert!(model.active_users().contains("42"));
    }
}

/// Состояние отображения доски: порядок карточек и свёрнутые колонки
/// переживают перезапуск, потому что хранятся в настройках.
#[cfg(test)]
mod board_view_tests {
    use super::*;
    use ft_api::OrgKind;

    fn config_with_views(views: Vec<SavedBoardView>) -> Config {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        for view in views {
            config.remember_board_view(view);
        }
        config
    }

    fn saved(
        board: u64,
        sort: SavedSortKey,
        descending: bool,
        collapsed: &[&str],
    ) -> SavedBoardView {
        SavedBoardView {
            organization: "7730273".to_owned(),
            board,
            sort,
            descending,
            collapsed: collapsed.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    fn plain_board(id: u64, name: &str) -> Board {
        Board {
            id,
            name: name.to_owned(),
            columns: Vec::new(),
            use_ranking: false,
        }
    }

    #[test]
    fn board_opens_in_saved_order_with_collapsed_columns() {
        let model = BoardModel::new(config_with_views(vec![saved(
            5,
            SavedSortKey::Updated,
            true,
            &["2", "4"],
        )]));

        assert_eq!(
            model.sort,
            BoardSort {
                key: SortKey::Updated,
                descending: true,
            }
        );
        assert_eq!(model.collapsed.len(), 2);
        assert!(model.collapsed.contains("2"));
        assert!(model.collapsed.contains("4"));
    }

    #[test]
    fn without_saved_view_board_opens_in_default_order() {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        let model = BoardModel::new(config);

        assert_eq!(model.sort, BoardSort::default());
        assert!(model.collapsed.is_empty());
    }

    #[test]
    fn changing_sort_is_saved_for_the_board() {
        let mut model = BoardModel::new(config_with_views(Vec::new()));

        let effects = model.set_sort(SortKey::Priority);
        assert!(effects.contains(&Effect::Persist), "изменение сохраняется");
        let view = model.config().board_view("7730273", 5);
        assert_eq!(view.sort, SavedSortKey::Priority);
        assert!(!view.descending);

        let effects = model.toggle_sort_direction();
        assert!(effects.contains(&Effect::Persist));
        assert!(model.config().board_view("7730273", 5).descending);
        assert_eq!(model.sort.key, SortKey::Priority, "критерий не сбился");
    }

    #[test]
    fn collapsing_a_column_is_saved_and_not_duplicated() {
        let mut model = BoardModel::new(config_with_views(Vec::new()));

        assert!(model
            .set_column_collapsed("3", true)
            .contains(&Effect::Persist));
        assert_eq!(model.config().board_view("7730273", 5).collapsed, ["3"]);
        assert!(model.collapsed.contains("3"));

        assert!(
            model.set_column_collapsed("3", true).is_empty(),
            "повторный клик ничего не меняет и не пишет файл"
        );
        assert_eq!(model.config().board_view("7730273", 5).collapsed, ["3"]);

        assert!(
            model
                .set_column_collapsed("3", false)
                .contains(&Effect::Persist),
            "разворачивание тоже сохраняется"
        );
        assert!(model.collapsed.is_empty());
        assert!(model.config().board_view("7730273", 5).collapsed.is_empty());
    }

    #[test]
    fn sorting_keeps_collapsed_columns_of_the_same_board() {
        let mut model = BoardModel::new(config_with_views(Vec::new()));
        model.set_column_collapsed("2", true);

        model.set_sort(SortKey::Updated);

        let view = model.config().board_view("7730273", 5);
        assert_eq!(view.sort, SavedSortKey::Updated);
        assert_eq!(view.collapsed, ["2"], "сортировка не затирает колонки");
    }

    #[test]
    fn switching_board_restores_its_own_view() {
        let mut model = BoardModel::new(config_with_views(vec![
            saved(5, SavedSortKey::Updated, false, &["1"]),
            saved(7, SavedSortKey::Priority, true, &["2"]),
        ]));

        model.on_event(Event::Board {
            board: plain_board(5, "Пять"),
            issues: Vec::new(),
            has_more: false,
        });

        let effects = model.switch_board(7, "Семь".to_owned());
        assert!(effects.contains(&Effect::Persist));
        model.on_event(Event::Board {
            board: plain_board(7, "Семь"),
            issues: Vec::new(),
            has_more: false,
        });
        assert_eq!(
            model.sort,
            BoardSort {
                key: SortKey::Priority,
                descending: true,
            }
        );
        assert!(model.collapsed.contains("2"));
        assert!(!model.collapsed.contains("1"));

        model.switch_board(5, "Пять".to_owned());
        model.on_event(Event::Board {
            board: plain_board(5, "Пять"),
            issues: Vec::new(),
            has_more: false,
        });
        assert_eq!(
            model.sort,
            BoardSort {
                key: SortKey::Updated,
                descending: false,
            }
        );
        assert!(model.collapsed.contains("1"));
        assert!(!model.collapsed.contains("2"));
    }

    #[test]
    fn switching_organization_forgets_board_view() {
        let mut model = BoardModel::new(config_with_views(vec![saved(
            5,
            SavedSortKey::Priority,
            true,
            &["2"],
        )]));

        let effects =
            model.switch_organization(SavedOrganization::new("bpf1", OrgKind::Cloud, "Облако"));

        assert!(effects.contains(&Effect::Persist));
        assert_eq!(model.sort, BoardSort::default());
        assert!(model.collapsed.is_empty());
        assert_eq!(
            model.config().board_view("7730273", 5).collapsed,
            ["2"],
            "состояние прежней организации не стёрто"
        );
    }
}

#[cfg(test)]
mod update_tests {
    use super::*;

    fn model() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        BoardModel::new(config)
    }

    #[test]
    fn startup_checks_for_updates() {
        let mut model = model();
        let effects = model.startup();

        assert!(
            effects.contains(&Effect::Worker(Command::CheckUpdate)),
            "версию проверяем сразу после запуска"
        );
    }

    #[test]
    fn check_sends_one_request_at_a_time() {
        let mut model = model();

        let effects = model.check_updates();
        assert_eq!(effects, [Effect::Worker(Command::CheckUpdate)]);
        assert_eq!(model.update, UpdateState::Checking);

        assert!(
            model.check_updates().is_empty(),
            "повторное нажатие во время проверки второй запрос не шлёт"
        );
    }

    #[test]
    fn available_update_is_visible_without_opening_about() {
        let mut model = model();
        model.check_updates();

        model.on_event(Event::UpdateAvailable {
            version: "0.2.0".to_owned(),
        });

        assert_eq!(model.update, UpdateState::Available("0.2.0".to_owned()));
        assert!(
            model
                .notice
                .as_deref()
                .is_some_and(|notice| notice.contains("0.2.0")),
            "пользователь должен узнать о версии из строки состояния"
        );
    }

    #[test]
    fn install_saves_settings_before_restart() {
        let mut model = model();
        model.on_event(Event::UpdateAvailable {
            version: "0.2.0".to_owned(),
        });

        let effects = model.install_update();

        assert_eq!(
            effects,
            [Effect::Persist, Effect::Worker(Command::InstallUpdate)],
            "установка перезапускает приложение, сохранить надо до неё"
        );
        assert_eq!(model.update, UpdateState::Downloading("0.2.0".to_owned()));
    }

    #[test]
    fn install_without_a_known_version_does_nothing() {
        let mut model = model();

        assert!(model.install_update().is_empty());
        assert_eq!(model.update, UpdateState::Idle);
    }

    #[test]
    fn explicit_check_without_updates_says_so() {
        let mut model = model();
        model.check_updates();

        model.on_event(Event::UpdateNotAvailable);

        assert_eq!(model.update, UpdateState::Idle);
        assert_eq!(model.notice.as_deref(), Some("Обновлений нет"));
    }

    #[test]
    fn automatic_check_without_updates_stays_silent() {
        let mut model = model();

        model.on_event(Event::UpdateNotAvailable);

        assert!(model.notice.is_none(), "фоновую проверку не анонсируем");
    }

    #[test]
    fn failed_install_keeps_the_reason() {
        let mut model = model();
        model.on_event(Event::UpdateAvailable {
            version: "0.2.0".to_owned(),
        });
        model.install_update();

        model.on_event(Event::UpdateFailed {
            message: "нет сети".to_owned(),
        });

        assert_eq!(model.update, UpdateState::Failed("нет сети".to_owned()));
        assert!(model
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("нет сети")));
    }

    #[test]
    fn copy_without_installer_is_not_an_error() {
        let mut model = model();

        model.on_event(Event::UpdateUnavailable {
            reason: "запущено не из установленной копии".to_owned(),
        });

        assert_eq!(
            model.update,
            UpdateState::Unavailable("запущено не из установленной копии".to_owned())
        );
        assert!(model.notice.is_none(), "из исходников это обычное дело");
    }
}

/// Вставка из буфера обмена: загрузка, ожидание и место ссылки.
#[cfg(test)]
mod paste_tests {
    use std::path::PathBuf;

    use super::*;
    use crate::clipboard::Paste;
    use crate::config::Config;

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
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
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn attachment(id: &str, name: &str, mime: &str) -> Attachment {
        Attachment {
            id: id.to_owned(),
            name: name.to_owned(),
            mime_type: mime.to_owned(),
            size: 1,
            content_url: String::new(),
            thumbnail_url: None,
            width: None,
            height: None,
            comment_id: None,
        }
    }

    fn opened() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        let mut model = BoardModel::new(config);
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });
        model
    }

    fn file() -> Paste {
        Paste::Files(vec![PathBuf::from("C:/tmp/лог.txt")])
    }

    #[test]
    fn paste_starts_upload_and_remembers_the_caret() {
        let mut model = opened();
        model.start_description_edit();

        let effects = model.paste_into(DraftTarget::Description, 3, file());

        match effects.as_slice() {
            [Effect::Worker(Command::UploadPaste {
                request,
                key: effect_key,
                ..
            })] => {
                assert_eq!(*request, 1);
                assert_eq!(effect_key, &key("A-1"));
            }
            other => panic!("не та команда: {other:?}"),
        }

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.uploads,
            vec![PendingPaste {
                request: 1,
                target: DraftTarget::Description,
                at: 3,
            }]
        );
        assert!(open.is_uploading(&DraftTarget::Description));
        assert!(!open.is_uploading(&DraftTarget::NewComment));
    }

    #[test]
    fn uploaded_image_is_inserted_at_the_saved_caret() {
        let mut model = opened();
        model.start_description_edit();
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .description_draft = "До\n\nПосле".to_owned();
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments: Vec::new(),
            attachments: Vec::new(),
            cached: false,
        });

        model.paste_into(DraftTarget::Description, 2, file());
        model.on_event(Event::Pasted {
            request: 1,
            key: key("A-1"),
            attachments: vec![attachment("7", "снимок.png", "image/png")],
            failures: Vec::new(),
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.description_draft,
            "До\n\n![снимок.png](/ajax/v2/attachments/7?inline=true)\n\nПосле"
        );
        assert!(open.uploads.is_empty(), "загрузка закончена");
        assert_eq!(
            open.attachments.as_deref().map(|list| list.len()),
            Some(1),
            "вложение видно в списке сразу"
        );
        assert_eq!(model.notice.as_deref(), Some("Вложение добавлено"));
    }

    #[test]
    fn failed_upload_keeps_the_text_and_clears_the_wait() {
        let mut model = opened();
        model.start_description_edit();
        let before = model
            .open
            .as_ref()
            .expect("задача открыта")
            .description_draft
            .clone();

        model.paste_into(DraftTarget::Description, 0, file());
        model.on_event(Event::Pasted {
            request: 1,
            key: key("A-1"),
            attachments: Vec::new(),
            failures: vec!["лог.txt: нет сети".to_owned()],
        });

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(open.description_draft, before);
        assert!(open.uploads.is_empty());
        assert!(model
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("нет сети")));
    }

    #[test]
    fn save_waits_for_the_upload() {
        let mut model = opened();
        model.start_description_edit();
        model.paste_into(DraftTarget::Description, 0, file());

        let effects = model.save_description();

        assert!(effects.is_empty(), "сохранять пока нельзя");
        assert_eq!(model.notice.as_deref(), Some("Дождитесь загрузки вложения"));
        assert!(
            !model
                .open
                .as_ref()
                .expect("задача открыта")
                .description_state
                .is_saving(),
            "запрос не отправлен"
        );
    }

    #[test]
    fn new_comment_gets_the_file_role() {
        let mut model = opened();
        model.open.as_mut().expect("задача открыта").comment_draft = "Смотри".to_owned();

        model.paste_into(DraftTarget::NewComment, 6, file());
        model.on_event(Event::Pasted {
            request: 1,
            key: key("A-1"),
            attachments: vec![attachment("77", "лог.txt", "text/plain")],
            failures: Vec::new(),
        });

        assert_eq!(
            model.open.as_ref().expect("задача открыта").comment_draft,
            "Смотри\n\n:file[лог.txt](/ajax/v2/attachments/77?inline=true){type=\"text/plain\"}"
        );
    }

    #[test]
    fn comment_edit_cannot_be_cancelled_while_uploading() {
        let mut model = opened();
        model.start_comment_edit("c1", "Текст");
        model.paste_into(
            DraftTarget::Comment("c1".to_owned()),
            0,
            Paste::Files(vec![PathBuf::from("C:/tmp/a.txt")]),
        );

        model.cancel_comment_edit();

        assert_eq!(
            model.open.as_ref().expect("задача открыта").editing_comment,
            Some("c1".to_owned()),
            "правка не закрылась: ссылка ещё едет"
        );
    }

    #[test]
    fn insert_block_separates_block_from_words() {
        let mut text = "До\n\nПосле".to_owned();
        insert_block(&mut text, 2, "X");
        assert_eq!(text, "До\n\nX\n\nПосле");

        let mut text = "До".to_owned();
        insert_block(&mut text, 2, "X");
        assert_eq!(text, "До\n\nX");

        let mut text = String::new();
        insert_block(&mut text, 0, "X");
        assert_eq!(text, "X");

        let mut text = "До".to_owned();
        insert_block(&mut text, 0, "X");
        assert_eq!(text, "X\n\nДо");

        let mut text = "До\n".to_owned();
        insert_block(&mut text, 3, "X");
        assert_eq!(text, "До\nX");
    }

    #[test]
    fn insert_block_clamps_position_to_char_boundary() {
        let mut text = "До".to_owned();
        insert_block(&mut text, 100, "X");
        assert_eq!(text, "До\n\nX");
    }
}

/// Ответы на комментарии и призыв пользователей.
#[cfg(test)]
mod reply_tests {
    use super::*;
    use crate::config::Config;

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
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
            deadline: None,
            status_category: None,
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn user(id: &str, login: &str, display: &str) -> User {
        let mut user = User::new(id, display);
        user.login = Some(login.to_owned());
        user
    }

    fn comment(id: &str, text: &str, author: Option<User>) -> Comment {
        Comment {
            id: id.to_owned(),
            long_id: None,
            text: text.to_owned(),
            author,
            created_at: None,
        }
    }

    fn opened() -> BoardModel {
        let mut config = Config::default();
        config.select("7730273");
        config.board = Some(5);
        let mut model = BoardModel::new(config);
        model.open_issue(key("A-1"));
        model.on_event(Event::IssueOpened {
            issue: Box::new(issue("A-1")),
            cached: false,
        });
        model
    }

    fn with_comments(model: &mut BoardModel, comments: Vec<Comment>) {
        model.on_event(Event::IssueExtras {
            key: key("A-1"),
            comments,
            attachments: Vec::new(),
            cached: false,
        });
    }

    #[test]
    fn reply_quotes_the_comment_and_remembers_the_author() {
        let mut model = opened();
        with_comments(
            &mut model,
            vec![comment(
                "c1",
                "Первая строка\nВторая строка",
                Some(user("2", "petrov", "Иван Петров")),
            )],
        );

        model.reply_to_comment("c1");

        let open = model.open.as_ref().expect("задача открыта");
        assert_eq!(
            open.comment_draft,
            "> **Иван Петров**:\n> Первая строка\n> Вторая строка\n\n"
        );
        assert_eq!(
            open.reply_to.as_ref().map(|reply| reply.author_id.as_str()),
            Some("2")
        );
        assert!(open.focus_comment, "фокус должен уйти в поле ответа");
    }

    #[test]
    fn submit_summons_reply_author_and_mentioned_user() {
        let mut model = opened();
        with_comments(
            &mut model,
            vec![comment(
                "c1",
                "Исходный",
                Some(user("2", "petrov", "Иван Петров")),
            )],
        );
        model.dictionaries.users = vec![user("5", "ivan", "Иван Иванов")];

        model.reply_to_comment("c1");
        let open = model.open.as_mut().expect("задача открыта");
        open.comment_draft.push_str("@ivan смотри");

        let effects = model.submit_comment();

        match effects.as_slice() {
            [Effect::Worker(Command::AddComment {
                summonees, text, ..
            })] => {
                assert!(text.contains("@ivan"), "{text}");
                assert_eq!(summonees, &["2".to_owned(), "5".to_owned()]);
            }
            other => panic!("не та команда: {other:?}"),
        }
    }

    #[test]
    fn editing_a_comment_summons_mentioned_users() {
        let mut model = opened();
        with_comments(
            &mut model,
            vec![comment(
                "c1",
                "Исходный",
                Some(user("2", "petrov", "Иван Петров")),
            )],
        );
        model.dictionaries.users = vec![user("5", "ivan", "Иван Иванов")];
        model.start_comment_edit("c1", "Текст");
        model
            .open
            .as_mut()
            .expect("задача открыта")
            .comment_edit_draft = "@ivan проверь".to_owned();

        let effects = model.save_comment_edit();

        match effects.as_slice() {
            [Effect::Worker(Command::EditComment { summonees, .. })] => {
                assert_eq!(summonees, &["5".to_owned()]);
            }
            other => panic!("не та команда: {other:?}"),
        }
    }

    #[test]
    fn unknown_mention_is_not_summoned() {
        let mut model = opened();
        model.dictionaries.users = vec![user("5", "ivan", "Иван Иванов")];
        let open = model.open.as_mut().expect("задача открыта");
        open.comment_draft = "@nobody проверь".to_owned();

        let effects = model.submit_comment();

        match effects.as_slice() {
            [Effect::Worker(Command::AddComment { summonees, .. })] => {
                assert!(summonees.is_empty());
            }
            other => panic!("не та команда: {other:?}"),
        }
    }
}
