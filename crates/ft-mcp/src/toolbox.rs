//! Инструменты MCP и правила, которые они соблюдают.
//!
//! Здесь нет ни HTTP, ни окна: всё сводится к [`Api`] и [`AppLink`], поэтому
//! поведение проверяется тестами без сети и без интерфейса.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Local};
use ft_api::{AttachmentUpload, IssuePatch, NewIssue};
use ft_core::{Attachment, Board, Comment, EntityRef, IssueKey, LinkType, Transition, User};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::api::{Api, IssuesQuery};
use crate::format::{self, DictionaryView, TaskView};
use crate::link::{AppLink, Change};
use crate::{refs, scan};

/// Больше этой стороны картинку не отдаём: скриншот 4K иначе съедает
/// контекст целиком.
const MAX_IMAGE_SIDE: u32 = 1600;
/// Картинки крупнее этого размера пережимаем, даже если сторона меньше.
const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024;
/// Сколько символов текстового файла отдаём.
const MAX_FILE_CHARS: usize = 128_000;
/// Сколько записей журнала храним для окна.
const LOG_CAPACITY: usize = 50;
/// Сколько файлов можно приложить одним вызовом.
const MAX_FILES: usize = 10;
/// Предел на один файл. Трекер примет и больше, но 50 МБ — разумная граница
/// для одного вызова: файл целиком читается в память и уходит одним запросом.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Предел на все файлы одного вызова.
const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

/// Параметры инструмента `tasks`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TasksArgs {
    /// Колонка доски: имя или id. Без неё — все задачи.
    pub column: Option<String>,
    /// Текст для поиска по заголовку, описанию и комментариям.
    pub query: Option<String>,
    /// Сколько задач вернуть: от 1 до 100, по умолчанию 50.
    pub limit: Option<u32>,
    /// Номер страницы, начиная с 1.
    pub page: Option<u32>,
}

/// Параметры инструментов, которым нужна одна задача.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct TaskArgs {
    /// Ключ задачи, например ARCHGAN-142.
    pub key: String,
}

/// Ссылка на вложение или картинку из текста задачи.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ReferenceArgs {
    /// Ссылка вида ARCHGAN-142/att-1638, ARCHGAN-142/inline-1 или ARCHGAN-142/file-1.
    pub reference: String,
}

/// Параметры инструмента `update_task`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct UpdateTaskArgs {
    /// Ключ задачи.
    pub key: String,
    /// Новый заголовок. Не передавайте, если заголовок менять не нужно.
    pub summary: Option<String>,
    /// Новое описание целиком, в разметке YFM. Пустая строка очищает описание.
    pub description: Option<String>,
    /// Исполнитель: логин или отображаемое имя, например «Егор Смирнов».
    /// Пустая строка снимает исполнителя.
    pub assignee: Option<String>,
    /// Приоритет: ключ или название, например «Критичный».
    /// Снять приоритет нельзя: API такого не умеет.
    pub priority: Option<String>,
    /// Тип задачи: ключ или название, например «Ошибка».
    /// Снять тип нельзя: API такого не умеет.
    pub issue_type: Option<String>,
    /// Срок в формате ГГГГ-ММ-ДД. Пустая строка снимает срок.
    pub deadline: Option<String>,
    /// Родительская задача: полный ключ, например ARCHGAN-5.
    /// Пустая строка снимает родителя.
    pub parent: Option<String>,
    /// Значение строки «Версия» из task: защита от затирания чужой правки.
    pub if_updated: Option<String>,
}

/// Параметры инструмента `move`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct MoveArgs {
    /// Ключ задачи.
    pub key: String,
    /// Колонка, в которую нужно перевести: имя или id с доски.
    pub column: String,
}

/// Параметры инструмента `comment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct CommentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Текст комментария в разметке YFM. Можно не передавать, если есть файлы.
    pub text: Option<String>,
    /// Абсолютные пути к файлам, которые нужно приложить к комментарию.
    /// Каждый файл загружается в задачу, а в текст добавляется ссылка.
    pub files: Option<Vec<String>>,
}

/// Параметры инструмента `create_task`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct CreateTaskArgs {
    /// Очередь, например ARCHGAN.
    pub queue: String,
    /// Заголовок задачи.
    pub summary: String,
    /// Описание в разметке YFM. Файлы добавляются ссылками в конец.
    pub description: Option<String>,
    /// Абсолютные пути к файлам: они появятся во вложениях и в описании.
    pub files: Option<Vec<String>>,
    /// Исполнитель: логин или отображаемое имя.
    pub assignee: Option<String>,
    /// Приоритет: ключ или название.
    pub priority: Option<String>,
    /// Тип задачи: ключ или название.
    pub issue_type: Option<String>,
    /// Срок в формате ГГГГ-ММ-ДД.
    pub deadline: Option<String>,
    /// Родительская задача: полный ключ, например ARCHGAN-5.
    pub parent: Option<String>,
}

/// Параметры инструмента `dictionaries`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct DictionariesArgs {
    /// Что показать: users, priorities, issue_types, queues, link_types
    /// или all. По умолчанию all.
    pub kind: Option<String>,
    /// Фильтр по названию, ключу или логину.
    pub query: Option<String>,
    /// Сколько строк показать в каждом разделе: от 1 до 200, по умолчанию 50.
    pub limit: Option<u32>,
}

/// Параметры инструмента `add_link`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AddLinkArgs {
    /// Ключ задачи, от которой ставится связь.
    pub key: String,
    /// Тип связи: ключ или название из dictionaries (kind="link_types"),
    /// например relates, depends on или «зависит от».
    pub relationship: String,
    /// Ключ второй задачи, например ARCHGAN-7.
    pub target: String,
}

/// Параметры инструмента `remove_link`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RemoveLinkArgs {
    /// Ключ задачи.
    pub key: String,
    /// Связь: её id из task («5» или «link-5») либо ключ второй задачи.
    pub link: String,
}

/// Параметры инструмента `attach`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct AttachArgs {
    /// Ключ задачи.
    pub key: String,
    /// Абсолютные пути к файлам.
    pub files: Vec<String>,
    /// Комментарий, к которому добавить ссылки: id из task (например, 1791).
    /// Без него ссылки добавляются в описание задачи.
    pub comment_id: Option<String>,
}

/// Параметры инструмента `remove_attachment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct RemoveAttachmentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Вложение: «att-1638» или номер «1638» из ответа task.
    pub attachment: String,
}

/// Параметры инструмента `replace_attachment`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
pub struct ReplaceAttachmentArgs {
    /// Ключ задачи.
    pub key: String,
    /// Старое вложение: «att-1638» или номер.
    pub attachment: String,
    /// Абсолютный путь к новому файлу.
    pub file: String,
}

/// Что вернул инструмент.
#[derive(Debug, Default)]
pub struct ToolOutcome {
    pub text: String,
    pub images: Vec<ToolImage>,
}

impl ToolOutcome {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            images: Vec::new(),
        }
    }
}

/// Картинка в ответе инструмента.
#[derive(Debug)]
pub struct ToolImage {
    pub data: Vec<u8>,
    pub mime: String,
}

/// Ошибка инструмента: её увидит модель, поэтому текст должен быть понятным.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<String> for ToolError {
    fn from(message: String) -> Self {
        Self { message }
    }
}

/// Запись журнала вызовов: окно показывает её в настройках MCP.
#[derive(Clone, Debug)]
pub struct CallRecord {
    pub at: DateTime<Local>,
    pub tool: String,
    pub target: String,
    pub ok: bool,
    pub note: String,
}

/// Состояние, общее для всех запросов сервера.
///
/// Каждый HTTP-запрос получает свой [`Toolbox`], но журнал и очередь записи
/// должны быть одни: иначе два агента не увидят друг друга.
#[derive(Debug, Default)]
pub struct Shared {
    log: Mutex<VecDeque<CallRecord>>,
    writes: Mutex<()>,
}

impl Shared {
    pub fn new() -> Self {
        Self::default()
    }

    /// Последние вызовы, новые сверху.
    pub fn records(&self) -> Vec<CallRecord> {
        let log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.iter().rev().cloned().collect()
    }

    /// Сколько вызовов было с запуска сервера.
    pub fn len(&self) -> usize {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn record(&self, tool: &str, target: String, ok: bool, note: String) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        log.push_back(CallRecord {
            at: Local::now(),
            tool: tool.to_owned(),
            target,
            ok,
            note,
        });
        while log.len() > LOG_CAPACITY {
            log.pop_front();
        }
    }
}

/// Настройки инструментов.
#[derive(Clone, Debug)]
pub struct ToolOptions {
    /// Запретить правку задач, оставив только чтение.
    pub read_only: bool,
    /// Куда сохранять двоичные вложения, которые нельзя отдать текстом.
    pub download_dir: PathBuf,
}

/// Инструменты одного запроса.
pub struct Toolbox {
    link: Arc<dyn AppLink>,
    api: Arc<dyn Api>,
    options: ToolOptions,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Toolbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Toolbox")
            .field("read_only", &self.options.read_only)
            .finish_non_exhaustive()
    }
}

impl Toolbox {
    pub fn new(
        link: Arc<dyn AppLink>,
        api: Arc<dyn Api>,
        options: ToolOptions,
        shared: Arc<Shared>,
    ) -> Self {
        Self {
            link,
            api,
            options,
            shared,
        }
    }

    /// Текущая доска: колонки и их статусы.
    pub fn board(&self) -> Result<ToolOutcome, ToolError> {
        self.run("board", "текущая доска", || {
            let view = self.board_view()?;
            Ok(ToolOutcome::text(format::board(
                &view,
                self.options.read_only,
            )))
        })
    }

    /// Задачи доски: страница, поиск, фильтр по колонке.
    pub fn tasks(&self, args: &TasksArgs) -> Result<ToolOutcome, ToolError> {
        let page = args.page.unwrap_or(1).max(1);
        let limit = args.limit.unwrap_or(50).clamp(1, 100);
        let target = args
            .query
            .clone()
            .or_else(|| args.column.clone())
            .unwrap_or_else(|| "доска".to_owned());

        self.run("tasks", target, || {
            let view = self.board_view()?;
            let issues = self.api.issues(&IssuesQuery {
                board_id: view.board.id,
                text: args.query.clone(),
                page,
                limit,
            })?;

            let issues = match args.column.as_deref().map(str::trim) {
                Some(name) if !name.is_empty() => {
                    let column = find_column(&view.board, name)
                        .ok_or_else(|| ToolError::new(unknown_column(&view.board, name)))?;
                    let statuses: Vec<&str> = column
                        .statuses
                        .iter()
                        .map(|status| status.key.as_str())
                        .collect();
                    issues
                        .into_iter()
                        .filter(|issue| statuses.contains(&issue.status.key.as_str()))
                        .collect()
                }
                _ => issues,
            };

            Ok(ToolOutcome::text(format::tasks(
                &view,
                &issues,
                page,
                limit,
                args.column.as_deref(),
            )))
        })
    }

    /// Кто работает под учётной записью приложения.
    pub fn me(&self) -> Result<ToolOutcome, ToolError> {
        self.run("me", "текущий пользователь", || {
            let user = self.api.me()?;
            let organization = self
                .link
                .credentials()
                .map(|credentials| credentials.organization.id);
            Ok(ToolOutcome::text(format::me(
                &user,
                organization.as_deref(),
            )))
        })
    }

    /// Справочники организации.
    pub fn dictionaries(&self, args: &DictionariesArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.kind.clone().unwrap_or_else(|| "все".to_owned());
        self.run("dictionaries", target, || {
            let kind = DictionaryKind::parse(args.kind.as_deref())?;
            let limit = usize::try_from(args.limit.unwrap_or(50).clamp(1, 200)).unwrap_or(200);
            let filter = non_empty(args.query.as_deref());

            let users = if kind.users {
                Some(self.api.users()?)
            } else {
                None
            };
            let priorities = if kind.priorities {
                Some(self.api.priorities()?)
            } else {
                None
            };
            let issue_types = if kind.issue_types {
                Some(self.api.issue_types()?)
            } else {
                None
            };
            let queues = if kind.queues {
                Some(self.api.queues()?)
            } else {
                None
            };
            let (link_types, link_types_note) = if kind.link_types {
                (Some(link_relationships()), None::<String>)
            } else {
                (None, None)
            };

            Ok(ToolOutcome::text(format::dictionaries(&DictionaryView {
                users: users.as_deref(),
                priorities: priorities.as_deref(),
                issue_types: issue_types.as_deref(),
                queues: queues.as_deref(),
                link_types: link_types.as_deref(),
                link_types_note: link_types_note.as_deref(),
                filter,
                limit,
            })))
        })
    }

    /// Добавляет связь между задачами.
    pub fn add_link(&self, args: &AddLinkArgs) -> Result<ToolOutcome, ToolError> {
        let target = format!("{} → {}", args.key, args.target);
        self.run("add_link", target, || self.add_link_impl(args))
    }

    /// Удаляет связь между задачами.
    pub fn remove_link(&self, args: &RemoveLinkArgs) -> Result<ToolOutcome, ToolError> {
        let target = format!("{} / {}", args.key, args.link);
        self.run("remove_link", target, || self.remove_link_impl(args))
    }

    /// Прикладывает файлы к описанию или существующему комментарию.
    pub fn attach(&self, args: &AttachArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.key.clone();
        self.run("attach", target, || self.attach_impl(args))
    }

    /// Удаляет вложение и ссылки на него.
    pub fn remove_attachment(&self, args: &RemoveAttachmentArgs) -> Result<ToolOutcome, ToolError> {
        let target = format!("{} / {}", args.key, args.attachment);
        self.run("remove_attachment", target, || {
            self.remove_attachment_impl(args)
        })
    }

    /// Заменяет вложение, сохраняя ссылки в тексте.
    pub fn replace_attachment(
        &self,
        args: &ReplaceAttachmentArgs,
    ) -> Result<ToolOutcome, ToolError> {
        let target = format!("{} / {}", args.key, args.attachment);
        self.run("replace_attachment", target, || {
            self.replace_attachment_impl(args)
        })
    }

    /// Задача целиком: поля, описание, комментарии, вложения, связи.
    pub fn task(&self, args: &TaskArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.key.clone();
        self.run("task", target, || {
            let key = parse_key(&args.key)?;
            let issue = self.api.issue(&key)?;
            let comments = self.api.comments(&key)?;
            let attachments = self.api.attachments(&key)?;
            let transitions = self.api.transitions(&key)?;
            let links = self.api.links(&key)?;
            let images = scan::images(&issue.description, &comments);
            let files = scan::files(&issue.description, &comments);
            let view = self.link.board();

            Ok(ToolOutcome::text(format::task(&TaskView {
                issue: &issue,
                board: view.as_ref().map(|view| &view.board),
                comments: &comments,
                attachments: &attachments,
                transitions: &transitions,
                links: &links,
                images: &images,
                files: &files,
            })))
        })
    }

    /// Картинка задачи: вложение или картинка из текста.
    pub fn image(&self, args: &ReferenceArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.reference.clone();
        self.run("image", target, || self.image_impl(&args.reference))
    }

    /// Текст вложения. Двоичный файл скачивается в кеш и отдаётся путём.
    pub fn file(&self, args: &ReferenceArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.reference.clone();
        self.run("file", target, || self.file_impl(&args.reference))
    }

    /// Правка заголовка и описания.
    /// Правка любых полей задачи: текст, исполнитель, приоритет, тип, срок.
    pub fn update_task(&self, args: &UpdateTaskArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.key.clone();
        self.run("update_task", target, || self.update_task_impl(args))
    }

    /// Перевод задачи в другую колонку.
    pub fn move_task(&self, args: &MoveArgs) -> Result<ToolOutcome, ToolError> {
        let target = format!("{} → {}", args.key, args.column);
        self.run("move", target, || self.move_impl(args))
    }

    /// Новая задача, при необходимости с файлами в описании.
    pub fn create_task(&self, args: &CreateTaskArgs) -> Result<ToolOutcome, ToolError> {
        let target = format!("{}: {}", args.queue, args.summary);
        self.run("create_task", target, || self.create_task_impl(args))
    }

    /// Новый комментарий к задаче.
    pub fn comment(&self, args: &CommentArgs) -> Result<ToolOutcome, ToolError> {
        let target = args.key.clone();
        self.run("comment", target, || self.comment_impl(args))
    }

    fn board_view(&self) -> Result<crate::link::BoardView, ToolError> {
        self.link.board().ok_or_else(|| {
            ToolError::new(
                "доска не выбрана: откройте нужную доску в FastTracker и повторите вызов",
            )
        })
    }

    fn require_write(&self) -> Result<(), ToolError> {
        if self.options.read_only {
            return Err(ToolError::new(
                "MCP работает только на чтение: включите правку в настройках MCP в FastTracker",
            ));
        }
        Ok(())
    }

    /// Адрес для скачивания вложения.
    ///
    /// Картинки из текста Трекер отдаёт относительными адресами
    /// (`/ajax/v2/attachments/1311`), по которым скачать нельзя. Тогда
    /// берём адрес из списка вложений задачи — он подписанный и полный.
    fn download_url(
        &self,
        key: &IssueKey,
        attachment_id: Option<&str>,
        fallback: &str,
    ) -> Result<String, ToolError> {
        let Some(id) = attachment_id else {
            return Ok(fallback.to_owned());
        };

        let attachments = self.api.attachments(key)?;
        Ok(attachments
            .into_iter()
            .find(|attachment| attachment.id == id)
            .map(|attachment| attachment.content_url)
            .unwrap_or_else(|| fallback.to_owned()))
    }

    fn image_impl(&self, reference: &str) -> Result<ToolOutcome, ToolError> {
        let reference = Reference::parse(reference)?;
        let key = reference.key;

        let (url, caption, attachment_id) = match reference.kind {
            RefKind::Attachment(id) => {
                let attachments = self.api.attachments(&key)?;
                let attachment = attachments
                    .into_iter()
                    .find(|attachment| attachment.id == id)
                    .ok_or_else(|| {
                        ToolError::new(format!("у задачи {key} нет вложения att-{id}"))
                    })?;
                let caption = format!(
                    "{key}, вложение att-{}: {} ({}, {})",
                    attachment.id,
                    attachment.name,
                    dimensions(&attachment),
                    format::human_size(attachment.size)
                );
                (attachment.content_url, caption, None)
            }
            RefKind::Inline(index) => {
                let issue = self.api.issue(&key)?;
                let comments = self.api.comments(&key)?;
                let images = scan::images(&issue.description, &comments);
                let image = images
                    .into_iter()
                    .find(|image| image.index == index)
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "у задачи {key} нет картинки inline-{index}: перечитайте task"
                        ))
                    })?;
                let caption = format!("{key}, картинка inline-{index} — {}", image.context);
                (image.url, caption, image.attachment_id)
            }
            RefKind::File(_) => {
                return Err(ToolError::new(
                    "image принимает att- или inline-; для файла из текста используйте file",
                ));
            }
        };

        let url = self.download_url(&key, attachment_id.as_deref(), &url)?;
        let bytes = self.api.download(&url)?;
        let prepared = prepare_image(&bytes, mime_hint(&url))?;
        let text = format!(
            "{caption}. Размер: {}×{}, {}.",
            prepared.width,
            prepared.height,
            format::human_size(prepared.image.data.len() as u64)
        );

        Ok(ToolOutcome {
            text,
            images: vec![prepared.image],
        })
    }

    fn file_impl(&self, reference: &str) -> Result<ToolOutcome, ToolError> {
        let reference = Reference::parse(reference)?;
        let key = reference.key;

        let (url, name, attachment_id) = match reference.kind {
            RefKind::Attachment(id) => {
                let attachments = self.api.attachments(&key)?;
                let attachment = attachments
                    .into_iter()
                    .find(|attachment| attachment.id == id)
                    .ok_or_else(|| {
                        ToolError::new(format!("у задачи {key} нет вложения att-{id}"))
                    })?;
                let name = attachment.name.clone();
                (attachment.content_url, name, None)
            }
            RefKind::File(index) => {
                let issue = self.api.issue(&key)?;
                let comments = self.api.comments(&key)?;
                let files = scan::files(&issue.description, &comments);
                let file = files
                    .into_iter()
                    .find(|file| file.index == index)
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "у задачи {key} нет файла file-{index}: перечитайте task"
                        ))
                    })?;
                (file.url, file.name, file.attachment_id)
            }
            RefKind::Inline(_) => {
                return Err(ToolError::new(
                    "file принимает att- или file-; для картинки используйте image",
                ));
            }
        };

        let url = self.download_url(&key, attachment_id.as_deref(), &url)?;
        let bytes = self.api.download(&url)?;
        if is_text(&name) {
            let text = String::from_utf8_lossy(&bytes);
            return Ok(ToolOutcome::text(format!(
                "{name} ({}):\n{}",
                format::human_size(bytes.len() as u64),
                clip_file(&text)
            )));
        }

        std::fs::create_dir_all(&self.options.download_dir).map_err(|error| {
            ToolError::new(format!(
                "не удалось создать каталог для файлов {}: {error}",
                self.options.download_dir.display()
            ))
        })?;
        let path = self
            .options
            .download_dir
            .join(format!("{key}-{}", safe_name(&name)));
        std::fs::write(&path, &bytes).map_err(|error| {
            ToolError::new(format!(
                "не удалось сохранить файл {}: {error}",
                path.display()
            ))
        })?;

        Ok(ToolOutcome::text(format!(
            "{name} — двоичный файл ({}). Сохранён: {}",
            format::human_size(bytes.len() as u64),
            path.display()
        )))
    }

    fn update_task_impl(&self, args: &UpdateTaskArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let issue = self.api.issue(&key)?;

        if let Some(expected) = args.if_updated.as_deref() {
            let expected = DateTime::parse_from_rfc3339(expected.trim()).map_err(|_| {
                ToolError::new(
                    "if_updated должен быть строкой «Версия» из task, например \
                     2026-12-09T14:02:05+03:00",
                )
            })?;
            if let Some(actual) = issue.updated_at {
                if actual != expected {
                    return Err(ToolError::new(format!(
                        "задачу изменили: версия {} вместо {}. Перечитайте task и повторите",
                        actual.to_rfc3339(),
                        expected.to_rfc3339()
                    )));
                }
            }
        }

        let mut patch = IssuePatch::new();
        let mut changed = Vec::new();

        if let Some(summary) = args.summary.as_deref() {
            let summary = summary.trim();
            if summary.is_empty() {
                return Err(ToolError::new(
                    "заголовок не может быть пустым: не передавайте summary, если его не нужно менять",
                ));
            }
            patch = patch.summary(summary);
            changed.push("заголовок".to_owned());
        }
        if let Some(description) = args.description.as_deref() {
            patch = patch.description(description);
            changed.push("описание".to_owned());
        }
        if let Some(assignee) = args.assignee.as_deref() {
            let assignee = assignee.trim();
            if assignee.is_empty() {
                patch = patch.clear_assignee();
                changed.push("исполнитель снят".to_owned());
            } else {
                let (login, display) = self.resolve_assignee(assignee)?;
                patch = patch.assignee(login);
                changed.push(format!("исполнитель → {display}"));
            }
        }
        if let Some(priority) = args.priority.as_deref() {
            let priority = priority.trim();
            if priority.is_empty() {
                return Err(ToolError::new(
                    "приоритет нельзя снять через API: укажите значение, например «Критичный»",
                ));
            }
            let found = resolve_entity("приоритет", &self.api.priorities()?, priority)?;
            patch = patch.priority(found.key.clone());
            changed.push(format!("приоритет → {}", found.display));
        }
        if let Some(issue_type) = args.issue_type.as_deref() {
            let issue_type = issue_type.trim();
            if issue_type.is_empty() {
                return Err(ToolError::new(
                    "тип задачи нельзя снять через API: укажите значение, например «Ошибка»",
                ));
            }
            let found = resolve_entity("тип задачи", &self.api.issue_types()?, issue_type)?;
            patch = patch.issue_type(found.key.clone());
            changed.push(format!("тип → {}", found.display));
        }
        if let Some(deadline) = args.deadline.as_deref() {
            let deadline = deadline.trim();
            if deadline.is_empty() {
                patch = patch.clear_deadline();
                changed.push("срок снят".to_owned());
            } else {
                patch = patch.deadline(parse_deadline(deadline)?);
                changed.push(format!("срок → {deadline}"));
            }
        }
        if let Some(parent) = args.parent.as_deref() {
            let parent = parent.trim();
            if parent.is_empty() {
                patch = patch.clear_parent();
                changed.push("родитель снят".to_owned());
            } else {
                let parent = parse_parent(&key, parent)?;
                patch = patch.parent(parent.as_str());
                changed.push(format!("родитель → {parent}"));
            }
        }
        if changed.is_empty() {
            return Err(ToolError::new(
                "нечего менять: передайте хотя бы одно из полей summary, description, \
                 assignee, priority, issue_type, deadline, parent",
            ));
        }

        let updated = {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.update(&key, &patch)?
        };

        let action = if args.summary.is_some() || args.description.is_some() {
            "текст"
        } else {
            "поля"
        };
        self.link.changed(Change {
            key: key.clone(),
            action: action.to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: изменено — {}.\nЗаголовок: «{}»\nОписание: {} символов.\n\
             Исполнитель: {} · Приоритет: {} · Тип: {} · Срок: {}\nРодитель: {}",
            changed.join(", "),
            updated.summary,
            updated.description.chars().count(),
            updated
                .assignee
                .as_ref()
                .map(|user| user.display.as_str())
                .unwrap_or("не назначен"),
            updated
                .priority
                .as_ref()
                .map(|priority| priority.display.as_str())
                .unwrap_or("—"),
            updated
                .issue_type
                .as_ref()
                .map(|issue_type| issue_type.display.as_str())
                .unwrap_or("—"),
            updated
                .deadline
                .map(|deadline| deadline.format("%d.%m.%Y").to_string())
                .unwrap_or_else(|| "—".to_owned()),
            updated
                .parent
                .as_ref()
                .map(|parent| format!("{} ({})", parent.key, parent.display))
                .unwrap_or_else(|| "нет".to_owned())
        )))
    }

    fn move_impl(&self, args: &MoveArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let view = self.board_view()?;
        let column = find_column(&view.board, &args.column)
            .ok_or_else(|| ToolError::new(unknown_column(&view.board, &args.column)))?;

        let issue = self.api.issue(&key)?;
        if column
            .statuses
            .iter()
            .any(|status| status.key == issue.status.key)
        {
            return Ok(ToolOutcome::text(format!(
                "{key} уже в колонке «{}» ({}), переводить не нужно",
                column.name, issue.status.display
            )));
        }

        let target = column
            .statuses
            .first()
            .ok_or_else(|| ToolError::new(format!("в колонке «{}» нет статусов", column.name)))?;

        let transitions = self.api.transitions(&key)?;
        let transition = transitions
            .iter()
            .find(|transition| transition.to_status_key == target.key)
            .ok_or_else(|| {
                ToolError::new(format!(
                    "нельзя перевести {key} в «{}». Доступные переходы: {}",
                    column.name,
                    available(&transitions)
                ))
            })?;

        {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.execute_transition(&key, &transition.id)?;
        }

        self.link.changed(Change {
            key: key.clone(),
            action: "статус".to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: {} → {} (колонка «{}»)",
            issue.status.display, transition.to_status_display, column.name
        )))
    }

    fn create_task_impl(&self, args: &CreateTaskArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;

        let queue = args.queue.trim();
        if queue.is_empty() {
            return Err(ToolError::new("нужна очередь, например ARCHGAN"));
        }
        let summary = args.summary.trim();
        if summary.is_empty() {
            return Err(ToolError::new("нужен заголовок задачи"));
        }

        // Файлы читаем до создания задачи: иначе из-за опечатки в пути
        // останется пустая задача, которую придётся убирать вручную.
        let files = read_files(args.files.as_deref().unwrap_or(&[]))?;

        let mut draft = NewIssue::new(queue, summary);
        if let Some(description) = args
            .description
            .as_deref()
            .filter(|text| !text.trim().is_empty())
        {
            draft = draft.description(description);
        }
        if let Some(assignee) = non_empty(args.assignee.as_deref()) {
            let (login, _) = self.resolve_assignee(assignee)?;
            draft = draft.assignee(login);
        }
        if let Some(priority) = non_empty(args.priority.as_deref()) {
            let found = resolve_entity("приоритет", &self.api.priorities()?, priority)?;
            draft = draft.priority(found.key);
        }
        if let Some(issue_type) = non_empty(args.issue_type.as_deref()) {
            let found = resolve_entity("тип задачи", &self.api.issue_types()?, issue_type)?;
            draft = draft.issue_type(found.key);
        }
        if let Some(deadline) = non_empty(args.deadline.as_deref()) {
            draft = draft.deadline(parse_deadline(deadline)?);
        }
        if let Some(parent) = non_empty(args.parent.as_deref()) {
            draft = draft.parent(parse_parent_key(parent)?.as_str());
        }

        let created = self.api.create_issue(&draft)?;

        let batch = self.upload_files(&created.key, files);

        if !batch.uploaded.is_empty() {
            let references = attachment_references(&batch.uploaded);
            let base = args.description.clone().unwrap_or_default();
            let description = if base.trim().is_empty() {
                references
            } else {
                format!("{}\n\n{references}", base.trim_end())
            };
            if let Err(error) = self
                .api
                .update(&created.key, &IssuePatch::new().description(description))
            {
                let problems = self.rollback_uploads(&created.key, &batch.uploaded);
                self.link.changed(Change {
                    key: created.key.clone(),
                    action: "создана".to_owned(),
                });
                return Err(ToolError::new(format!(
                    "задача {} создана, но ссылки в описание не добавлены: {error}{}. \
                     Задача осталась без файлов",
                    created.key,
                    rollback_note(&problems)
                )));
            }
        }

        self.link.changed(Change {
            key: created.key.clone(),
            action: "создана".to_owned(),
        });

        let mut text = format!(
            "{}: задача создана — «{}».\nСсылка: {}\nОчередь: {queue}",
            created.key,
            created.summary,
            created.web_url()
        );
        if let Some(parent) = &created.parent {
            text.push_str(&format!("\nРодитель: {} ({})", parent.key, parent.display));
        }
        if !batch.uploaded.is_empty() {
            text.push_str(&format!(
                "\nФайлов: {}. В описание добавлены ссылки:\n",
                batch.uploaded.len()
            ));
            text.push_str(&uploaded_lines(&batch.uploaded));
            text.push('\n');
        }
        text.push_str(&batch.failure_note());
        Ok(ToolOutcome::text(text))
    }

    fn comment_impl(&self, args: &CommentArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;

        let files = read_files(args.files.as_deref().unwrap_or(&[]))?;
        let text = args.text.as_deref().unwrap_or_default().trim();
        if text.is_empty() && files.is_empty() {
            return Err(ToolError::new(
                "комментарий пустой: добавьте текст или файлы",
            ));
        }
        if text.chars().count() > 10_000 {
            return Err(ToolError::new(
                "комментарий длиннее 10 000 символов: сократите текст",
            ));
        }

        let batch = self.upload_files(&key, files);

        // Если текста нет и ни один файл не загрузился, комментировать нечего.
        if batch.uploaded.is_empty() && !batch.failed.is_empty() && text.is_empty() {
            return Err(ToolError::new(format!(
                "комментарий не добавлен: ни один файл не загрузился{}",
                batch.failure_note()
            )));
        }

        let mut body = text.to_owned();
        if !batch.uploaded.is_empty() {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&attachment_references(&batch.uploaded));
        }

        let comment = match self.api.add_comment(&key, &body) {
            Ok(comment) => comment,
            Err(error) => {
                let note = if batch.uploaded.is_empty() {
                    String::new()
                } else {
                    let problems = self.rollback_uploads(&key, &batch.uploaded);
                    rollback_note(&problems)
                };
                return Err(ToolError::new(format!(
                    "комментарий не добавлен: {error}{note}"
                )));
            }
        };

        self.link.changed(Change {
            key: key.clone(),
            action: "комментарий".to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: комментарий добавлен (id {}), файлов: {}{}",
            comment.id,
            batch.uploaded.len(),
            batch.failure_note()
        )))
    }

    fn upload_files(&self, key: &IssueKey, files: Vec<PreparedFile>) -> UploadBatch {
        let mut batch = UploadBatch::default();
        for file in files {
            let PreparedFile { name, mime, bytes } = file;
            let size = bytes.len() as u64;
            match self
                .api
                .upload(key, &AttachmentUpload::new(name.clone(), mime, bytes))
            {
                Ok(attachment) => batch.uploaded.push(attachment),
                Err(error) => batch.failed.push(UploadFailure { name, size, error }),
            }
        }
        batch
    }

    /// Удаляет уже загруженные файлы, если операция не может их использовать.
    ///
    /// Возвращает описания тех вложений, которые удалить не удалось: оставить
    /// их молча нельзя, иначе в задаче повиснут файлы без пояснения.
    fn rollback_uploads(&self, key: &IssueKey, uploaded: &[Attachment]) -> Vec<String> {
        let mut problems = Vec::new();
        for attachment in uploaded {
            if let Err(error) = self.api.remove_attachment(key, &attachment.id) {
                problems.push(format!(
                    "att-{} «{}»: {error}",
                    attachment.id, attachment.name
                ));
            }
        }
        problems
    }

    fn resolve_assignee(&self, input: &str) -> Result<(String, String), ToolError> {
        if is_me(input) {
            return login_of(&self.api.me()?);
        }
        resolve_user(&self.api.users()?, input)
    }

    fn add_link_impl(&self, args: &AddLinkArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let target = parse_key(&args.target)?;
        if key == target {
            return Err(ToolError::new("нельзя связать задачу с самой собой"));
        }

        let relationship = resolve_relationship(&args.relationship)?;

        let link = {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.add_link(&key, &relationship, target.as_str())?
        };

        self.link.changed(Change {
            key: key.clone(),
            action: "связь".to_owned(),
        });

        let kind = if link.label.trim().is_empty() {
            relationship
        } else {
            link.label
        };
        Ok(ToolOutcome::text(format!(
            "{key}: связь «{kind}» с {target} создана (id {})",
            link.id
        )))
    }

    fn remove_link_impl(&self, args: &RemoveLinkArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let links = self.api.links(&key)?;
        let input = args.link.trim().to_owned();

        let link = if let Some(link) = links.iter().find(|link| link.id == link_id(&input)) {
            link
        } else {
            let same: Vec<&ft_core::Link> = links
                .iter()
                .filter(|link| link.target_key.as_str() == input)
                .collect();
            match same.as_slice() {
                [one] => *one,
                [] => {
                    return Err(ToolError::new(format!(
                        "у задачи {key} нет связи «{input}». Есть: {}",
                        link_options(&links)
                    )));
                }
                many => {
                    return Err(ToolError::new(format!(
                        "с {input} несколько связей: {}. Укажите id",
                        many.iter()
                            .map(|link| format!("{} («{}»)", link.id, link.label))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
            }
        };

        {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.remove_link(&key, &link.id)?;
        }

        self.link.changed(Change {
            key: key.clone(),
            action: "связь".to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: связь {} с {} удалена",
            link.id, link.target_key
        )))
    }

    fn attach_impl(&self, args: &AttachArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        if args.files.is_empty() {
            return Err(ToolError::new(
                "нечего прикладывать: передайте хотя бы один файл",
            ));
        }
        let files = read_files(&args.files)?;

        // Цель проверяем до загрузки: иначе файлы окажутся в задаче, а
        // приложить их будет некуда.
        enum Target {
            Description(String),
            Comment { id: String, text: String },
        }

        let target = match args.comment_id.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() => {
                let id = normalize_comment_id(raw)?;
                let comments = self.api.comments(&key)?;
                let Some(comment) = comments.iter().find(|comment| comment.id == id) else {
                    return Err(ToolError::new(format!(
                        "у задачи {key} нет комментария {id}. Есть: {}",
                        comment_options(&comments)
                    )));
                };
                Target::Comment {
                    id: comment.id.clone(),
                    text: comment.text.clone(),
                }
            }
            _ => Target::Description(self.api.issue(&key)?.description),
        };

        let batch = self.upload_files(&key, files);
        if batch.uploaded.is_empty() {
            return Err(ToolError::new(format!(
                "файлы не загрузились, ссылки не добавлены{}",
                batch.failure_note()
            )));
        }

        let references = attachment_references(&batch.uploaded);
        let where_to = match target {
            Target::Description(text) => {
                let body = append_references(&text, &references);
                let _guard = self
                    .shared
                    .writes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Err(error) = self.api.update(&key, &IssuePatch::new().description(body)) {
                    let problems = self.rollback_uploads(&key, &batch.uploaded);
                    return Err(ToolError::new(format!(
                        "{key}: ссылки в описание не добавлены: {error}{}. \
                         Файлы не приложены",
                        rollback_note(&problems)
                    )));
                }
                "описание".to_owned()
            }
            Target::Comment { id, text } => {
                let body = append_references(&text, &references);
                let _guard = self
                    .shared
                    .writes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Err(error) = self.api.update_comment(&key, &id, &body) {
                    let problems = self.rollback_uploads(&key, &batch.uploaded);
                    return Err(ToolError::new(format!(
                        "{key}: ссылки в комментарий {id} не добавлены: {error}{}. \
                         Файлы не приложены",
                        rollback_note(&problems)
                    )));
                }
                format!("комментарий {id}")
            }
        };

        self.link.changed(Change {
            key: key.clone(),
            action: "вложение".to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: файлов загружено: {}. Ссылки добавлены в {where_to}.\n{}{}",
            batch.uploaded.len(),
            uploaded_lines(&batch.uploaded),
            batch.failure_note()
        )))
    }

    fn remove_attachment_impl(
        &self,
        args: &RemoveAttachmentArgs,
    ) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let attachments = self.api.attachments(&key)?;
        let attachment = find_attachment(&key, &attachments, &args.attachment)?;

        {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.remove_attachment(&key, &attachment.id)?;
        }

        let mut cleaned = Vec::new();
        let mut failed = Vec::new();

        // Ссылки убираем после удаления: если их не получится поправить,
        // вложение всё равно уже удалено по просьбе агента, и об этом
        // честно сказано в ответе.
        match self.api.issue(&key) {
            Ok(issue) => {
                let (description, removed) = refs::remove(&issue.description, &attachment.id);
                if removed > 0 {
                    match self
                        .api
                        .update(&key, &IssuePatch::new().description(description))
                    {
                        Ok(_) => cleaned.push(format!("описание ({removed})")),
                        Err(error) => failed.push(format!("описание: {error}")),
                    }
                }
            }
            Err(error) => failed.push(format!("описание не прочитано: {error}")),
        }

        match self.api.comments(&key) {
            Ok(comments) => {
                for comment in comments {
                    let (text, removed) = refs::remove(&comment.text, &attachment.id);
                    if removed == 0 {
                        continue;
                    }
                    match self.api.update_comment(&key, &comment.id, &text) {
                        Ok(_) => cleaned.push(format!("комментарий {}", comment.id)),
                        Err(error) => {
                            failed.push(format!("комментарий {} не обновлён: {error}", comment.id))
                        }
                    }
                }
            }
            Err(error) => failed.push(format!("комментарии не прочитаны: {error}")),
        }

        self.link.changed(Change {
            key: key.clone(),
            action: "вложение".to_owned(),
        });

        let mut text = format!(
            "{key}: вложение att-{} «{}» удалено",
            attachment.id, attachment.name
        );
        if cleaned.is_empty() {
            text.push_str(". Ссылок на него в тексте не было");
        } else {
            text.push_str(&format!(". Ссылки убраны: {}", cleaned.join(", ")));
        }
        if !failed.is_empty() {
            text.push_str(&format!(
                ". Не удалось обновить: {} — в этих местах остались битые ссылки",
                failed.join("; ")
            ));
        }
        Ok(ToolOutcome::text(text))
    }

    fn replace_attachment_impl(
        &self,
        args: &ReplaceAttachmentArgs,
    ) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let files = read_files(std::slice::from_ref(&args.file))?;
        let file = files
            .into_iter()
            .next()
            .ok_or_else(|| ToolError::new("нужен файл для замены"))?;

        let attachments = self.api.attachments(&key)?;
        let old = find_attachment(&key, &attachments, &args.attachment)?;
        let issue = self.api.issue(&key)?;
        let comments = self.api.comments(&key)?;

        let fresh = self.api.upload(
            &key,
            &AttachmentUpload::new(file.name, file.mime, file.bytes),
        )?;
        let reference = attachment_reference(&fresh);

        let mut updated = Vec::new();
        let mut failed = Vec::new();

        let (description, in_description) = refs::replace(&issue.description, &old.id, &reference);
        if in_description > 0 {
            match self
                .api
                .update(&key, &IssuePatch::new().description(description))
            {
                Ok(_) => updated.push(format!("описание ({in_description})")),
                Err(error) => failed.push(format!("описание: {error}")),
            }
        }

        for comment in &comments {
            let (text, replaced) = refs::replace(&comment.text, &old.id, &reference);
            if replaced == 0 {
                continue;
            }
            match self.api.update_comment(&key, &comment.id, &text) {
                Ok(_) => updated.push(format!("комментарий {} ({replaced})", comment.id)),
                Err(error) => {
                    failed.push(format!("комментарий {} не обновлён: {error}", comment.id))
                }
            }
        }

        if !failed.is_empty() {
            // Новый файл удаляем, только если на него ещё никто не ссылается.
            // Если часть ссылок уже обновлена, он нужен: удаление оставило бы
            // битые ссылки, поэтому остаются оба вложения.
            let note = if updated.is_empty() {
                let problems = self.rollback_uploads(&key, std::slice::from_ref(&fresh));
                if problems.is_empty() {
                    ". Новый файл удалён, старое вложение оставлено".to_owned()
                } else {
                    format!(
                        ". Новый файл att-{} остался: {}; старое вложение att-{} тоже \
                         оставлено",
                        fresh.id,
                        problems.join("; "),
                        old.id
                    )
                }
            } else {
                format!(
                    ". Новый файл att-{} остался там, где ссылки обновились; старое \
                     вложение att-{} оставлено для остальных мест",
                    fresh.id, old.id
                )
            };
            return Err(ToolError::new(format!(
                "новый файл загружен как att-{}, но ссылки обновлены не все: {}{note}",
                fresh.id,
                failed.join("; ")
            )));
        }

        {
            let _guard = self
                .shared
                .writes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.api.remove_attachment(&key, &old.id)?;
        }

        self.link.changed(Change {
            key: key.clone(),
            action: "вложение".to_owned(),
        });

        let mut text = format!(
            "{key}: вложение att-{} «{}» заменено на att-{} «{}»",
            old.id, old.name, fresh.id, fresh.name
        );
        if updated.is_empty() {
            text.push_str(". В тексте ссылок на него не было");
        } else {
            text.push_str(&format!(". Ссылки обновлены: {}", updated.join(", ")));
        }
        Ok(ToolOutcome::text(text))
    }

    fn run<F>(
        &self,
        tool: &str,
        target: impl Into<String>,
        body: F,
    ) -> Result<ToolOutcome, ToolError>
    where
        F: FnOnce() -> Result<ToolOutcome, ToolError>,
    {
        let target = target.into();
        let result = body();
        match &result {
            Ok(outcome) => self
                .shared
                .record(tool, target, true, first_line(&outcome.text)),
            Err(error) => self
                .shared
                .record(tool, target, false, first_line(&error.message)),
        }
        result
    }
}

/// Ссылка на вложение внутри задачи.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Reference {
    key: IssueKey,
    kind: RefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RefKind {
    /// `att-1638` — вложение из списка задачи.
    Attachment(String),
    /// `inline-2` — картинка из текста.
    Inline(usize),
    /// `file-1` — файл из текста.
    File(usize),
}

impl Reference {
    fn parse(text: &str) -> Result<Self, ToolError> {
        let text = text.trim();
        let (key, rest) = text.split_once('/').ok_or_else(|| {
            ToolError::new(
                "ссылка должна быть вида ARCHGAN-142/att-1638, ARCHGAN-142/inline-1 \
                 или ARCHGAN-142/file-1",
            )
        })?;
        let key = parse_key(key)?;
        let rest = rest.trim();

        if let Some(id) = rest.strip_prefix("att-") {
            if id.is_empty() {
                return Err(ToolError::new("в ссылке не указан номер вложения"));
            }
            return Ok(Self {
                key,
                kind: RefKind::Attachment(id.to_owned()),
            });
        }
        for (prefix, file) in [("inline-", false), ("file-", true)] {
            if let Some(number) = rest.strip_prefix(prefix) {
                let number: usize = number.parse().map_err(|_| {
                    ToolError::new(format!("после {prefix} должен быть номер, а не «{number}»"))
                })?;
                if number == 0 {
                    return Err(ToolError::new("нумерация ссылок начинается с 1"));
                }
                return Ok(Self {
                    key,
                    kind: if file {
                        RefKind::File(number)
                    } else {
                        RefKind::Inline(number)
                    },
                });
            }
        }

        Err(ToolError::new(format!(
            "не понимаю ссылку «{rest}»: нужен att-<id>, inline-<номер> или file-<номер>"
        )))
    }
}

fn parse_key(text: &str) -> Result<IssueKey, ToolError> {
    IssueKey::parse(text).map_err(|_| {
        ToolError::new(format!(
            "некорректный ключ задачи «{text}»: нужен вид ARCHGAN-142"
        ))
    })
}

/// Родительская задача: в отличие от key, номер без очереди не принимается.
fn parse_parent_key(text: &str) -> Result<IssueKey, ToolError> {
    IssueKey::parse(text).map_err(|_| {
        ToolError::new(format!(
            "родитель «{text}» — не ключ задачи: нужен полный ключ, например ARCHGAN-5"
        ))
    })
}

fn parse_parent(child: &IssueKey, text: &str) -> Result<IssueKey, ToolError> {
    let parent = parse_parent_key(text)?;
    if *child == parent {
        return Err(ToolError::new("задача не может быть родителем самой себе"));
    }
    Ok(parent)
}

/// Что понимать под `@me` и «я» в поле исполнителя.
fn is_me(value: &str) -> bool {
    let value = value.trim().to_lowercase();
    value == "@me" || value == "я"
}

/// Какие справочники запросил инструмент.
#[derive(Clone, Copy, Debug, Default)]
struct DictionaryKind {
    users: bool,
    priorities: bool,
    issue_types: bool,
    queues: bool,
    link_types: bool,
}

impl DictionaryKind {
    fn all() -> Self {
        Self {
            users: true,
            priorities: true,
            issue_types: true,
            queues: true,
            link_types: true,
        }
    }

    fn parse(value: Option<&str>) -> Result<Self, ToolError> {
        let Some(value) = non_empty(value) else {
            return Ok(Self::all());
        };
        let kind = match value.to_lowercase().as_str() {
            "all" | "все" | "всё" | "справочники" => Self::all(),
            "users" | "user" | "сотрудники" | "пользователи" | "люди" => {
                Self {
                    users: true,
                    ..Self::default()
                }
            }
            "priorities" | "priority" | "приоритеты" => Self {
                priorities: true,
                ..Self::default()
            },
            "issue_types" | "types" | "типы" | "типы задач" => Self {
                issue_types: true,
                ..Self::default()
            },
            "queues" | "queue" | "очереди" | "очередь" => Self {
                queues: true,
                ..Self::default()
            },
            "link_types" | "links" | "связи" | "типы связей" => Self {
                link_types: true,
                ..Self::default()
            },
            _ => {
                return Err(ToolError::new(format!(
                    "не понимаю kind «{value}»: нужен users, priorities, issue_types, \
                     queues, link_types или all"
                )));
            }
        };
        Ok(kind)
    }
}

/// Значение `relationship`, которое принимает `POST /issues/{key}/links`.
///
/// Это английские фразы из документации API, а не id из `/linktypes`:
/// Трекер отвечает 400 на `depends`, но принимает `depends on`.
struct Relationship {
    key: &'static str,
    title: &'static str,
    aliases: &'static [&'static str],
}

const RELATIONSHIPS: [Relationship; 9] = [
    Relationship {
        key: "relates",
        title: "связана с",
        aliases: &["связана", "связь", "relates"],
    },
    Relationship {
        key: "is dependent by",
        title: "блокирует",
        aliases: &["блокирует", "блокирующая", "blocks", "block"],
    },
    Relationship {
        key: "depends on",
        title: "зависит от",
        aliases: &["зависит", "dependsOn", "depends", "depends on"],
    },
    Relationship {
        key: "is subtask for",
        title: "подзадача",
        aliases: &["подзадача", "subtask"],
    },
    Relationship {
        key: "is parent task for",
        title: "родительская задача",
        aliases: &["родительская", "родитель", "parent"],
    },
    Relationship {
        key: "duplicates",
        title: "дублирует",
        aliases: &["дублирует", "дублировать"],
    },
    Relationship {
        key: "is duplicated by",
        title: "дублируется",
        aliases: &["дублируется", "дубликат"],
    },
    Relationship {
        key: "is epic of",
        title: "эпик для",
        aliases: &["эпик", "epic"],
    },
    Relationship {
        key: "has epic",
        title: "входит в эпик",
        aliases: &["подэпик", "входит в эпик", "has epic"],
    },
];

/// Строки для `dictionaries`: ключ связи и её русское название.
fn link_relationships() -> Vec<LinkType> {
    RELATIONSHIPS
        .iter()
        .map(|relationship| LinkType {
            key: relationship.key.to_owned(),
            inward: relationship.title.to_owned(),
            outward: String::new(),
        })
        .collect()
}

fn resolve_relationship(input: &str) -> Result<String, ToolError> {
    let needle = input.trim().to_lowercase();
    if needle.is_empty() {
        return Err(ToolError::new(format!(
            "нужен тип связи. Есть: {}",
            relationship_options(&RELATIONSHIPS.iter().collect::<Vec<_>>())
        )));
    }

    let matches = |relationship: &Relationship| {
        relationship.key.to_lowercase() == needle
            || relationship.title.to_lowercase() == needle
            || relationship
                .aliases
                .iter()
                .any(|alias| alias.to_lowercase() == needle)
    };
    if let Some(found) = RELATIONSHIPS
        .iter()
        .find(|relationship| matches(relationship))
    {
        return Ok(found.key.to_owned());
    }

    let partial: Vec<&Relationship> = RELATIONSHIPS
        .iter()
        .filter(|relationship| {
            relationship.key.to_lowercase().contains(&needle)
                || relationship.title.to_lowercase().contains(&needle)
                || relationship
                    .aliases
                    .iter()
                    .any(|alias| alias.to_lowercase().contains(&needle))
        })
        .collect();
    match partial.as_slice() {
        [one] => Ok(one.key.to_owned()),
        [] => Err(ToolError::new(format!(
            "тип связи «{input}» не найден. Есть: {}",
            relationship_options(&RELATIONSHIPS.iter().collect::<Vec<_>>())
        ))),
        _ => Err(ToolError::new(format!(
            "тип связи «{input}» подходит к нескольким: {}. Уточните",
            relationship_options(&partial)
        ))),
    }
}

fn relationship_options(items: &[&Relationship]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(12)
        .map(|relationship| format!("{} («{}»)", relationship.key, relationship.title))
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}

fn link_id(input: &str) -> String {
    let text = input.trim();
    let text = text.strip_prefix("link-").unwrap_or(text);
    text.strip_prefix('#').unwrap_or(text).to_owned()
}

fn link_options(links: &[ft_core::Link]) -> String {
    if links.is_empty() {
        return "связей нет".to_owned();
    }
    links
        .iter()
        .map(|link| format!("{}: {} «{}»", link.id, link.label, link.target_key))
        .collect::<Vec<_>>()
        .join(", ")
}

fn normalize_comment_id(value: &str) -> Result<String, ToolError> {
    let text = value.trim();
    let text = text
        .strip_prefix('[')
        .and_then(|text| text.strip_suffix(']'))
        .unwrap_or(text);
    let text = text.strip_prefix("comment-").unwrap_or(text);
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.is_empty() || !text.chars().all(|character| character.is_ascii_digit()) {
        return Err(ToolError::new(format!(
            "comment_id «{value}» — не номер: нужен id из task, например 1791"
        )));
    }
    Ok(text.to_owned())
}

fn comment_options(comments: &[Comment]) -> String {
    if comments.is_empty() {
        return "комментариев нет".to_owned();
    }
    comments
        .iter()
        .take(10)
        .map(|comment| {
            format!(
                "{} («{}»)",
                comment.id,
                first_line(&comment.text)
                    .chars()
                    .take(40)
                    .collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ищет вложение по `att-1638` или `1638`.
fn find_attachment<'a>(
    key: &IssueKey,
    attachments: &'a [Attachment],
    input: &str,
) -> Result<&'a Attachment, ToolError> {
    let text = input.trim();
    let id = text.strip_prefix("att-").unwrap_or(text);
    attachments
        .iter()
        .find(|item| item.id == id)
        .ok_or_else(|| {
            let known = if attachments.is_empty() {
                "вложений нет".to_owned()
            } else {
                attachments
                    .iter()
                    .take(10)
                    .map(|item| format!("att-{} «{}»", item.id, item.name))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            ToolError::new(format!(
                "у задачи {key} нет вложения «{input}». Есть: {known}"
            ))
        })
}

fn attachment_references(items: &[Attachment]) -> String {
    items
        .iter()
        .map(attachment_reference)
        .collect::<Vec<_>>()
        .join("\n")
}

fn append_references(text: &str, references: &str) -> String {
    let text = text.trim_end();
    if text.trim().is_empty() {
        references.to_owned()
    } else {
        format!("{text}\n\n{references}")
    }
}

fn uploaded_lines(items: &[Attachment]) -> String {
    items
        .iter()
        .map(|item| format!("- {} (att-{})", item.name, item.id))
        .collect::<Vec<_>>()
        .join("\n")
}

fn rollback_note(problems: &[String]) -> String {
    if problems.is_empty() {
        ". Уже загруженные файлы удалены".to_owned()
    } else {
        format!(
            ". Уже загруженные файлы удалить не удалось: {} — они остались во \
             вложениях задачи",
            problems.join("; ")
        )
    }
}

/// Ищет значение справочника по ключу, названию или его части.
fn resolve_entity(kind: &str, items: &[EntityRef], input: &str) -> Result<EntityRef, ToolError> {
    let needle = input.trim().to_lowercase();
    if let Some(found) = items
        .iter()
        .find(|item| item.key.to_lowercase() == needle || item.display.to_lowercase() == needle)
    {
        return Ok(found.clone());
    }

    let partial: Vec<EntityRef> = items
        .iter()
        .filter(|item| item.display.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    match partial.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(ToolError::new(format!(
            "{kind} «{input}» не найден. Есть: {}",
            entity_options(items)
        ))),
        _ => Err(ToolError::new(format!(
            "{kind} «{input}» подходит к нескольким: {}. Уточните название",
            entity_options(&partial)
        ))),
    }
}

/// Ищет сотрудника по логину, имени, почте или части имени.
///
/// Возвращает логин для API и отображаемое имя для ответа.
fn resolve_user(items: &[User], input: &str) -> Result<(String, String), ToolError> {
    let needle = input.trim().to_lowercase();

    let exact: Vec<&User> = items
        .iter()
        .filter(|user| {
            user.login
                .as_deref()
                .is_some_and(|login| login.to_lowercase() == needle)
                || user.display.to_lowercase() == needle
                || user
                    .email
                    .as_deref()
                    .is_some_and(|email| email.to_lowercase() == needle)
        })
        .collect();
    match exact.as_slice() {
        [one] => return login_of(one),
        [] => {}
        _ => {
            return Err(ToolError::new(format!(
                "сотрудник «{input}» подходит к нескольким: {}. Уточните имя или логин",
                user_options_refs(&exact)
            )));
        }
    }

    let partial: Vec<&User> = items
        .iter()
        .filter(|user| {
            user.display.to_lowercase().contains(&needle)
                || user
                    .login
                    .as_deref()
                    .is_some_and(|login| login.to_lowercase().contains(&needle))
        })
        .collect();
    match partial.as_slice() {
        [one] => login_of(one),
        [] => Err(ToolError::new(format!(
            "сотрудник «{input}» не найден. Есть: {}",
            user_options(items)
        ))),
        _ => Err(ToolError::new(format!(
            "сотрудник «{input}» подходит к нескольким: {}. Уточните имя или логин",
            user_options_refs(&partial)
        ))),
    }
}

fn login_of(user: &User) -> Result<(String, String), ToolError> {
    let login = user.login.clone().ok_or_else(|| {
        ToolError::new(format!(
            "у сотрудника «{}» нет логина: назначить его нельзя",
            user.display
        ))
    })?;
    Ok((login, user.display.clone()))
}

fn entity_options(items: &[EntityRef]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(10)
        .map(|item| format!("{} ({})", item.display, item.key))
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}

fn user_options(items: &[User]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(10)
        .map(|user| match user.login.as_deref() {
            Some(login) => format!("{} ({login})", user.display),
            None => user.display.clone(),
        })
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}

fn user_options_refs(users: &[&User]) -> String {
    let mut names: Vec<String> = users
        .iter()
        .map(|user| match user.login.as_deref() {
            Some(login) => format!("{} ({login})", user.display),
            None => user.display.clone(),
        })
        .collect();
    if names.len() > 10 {
        names.truncate(10);
        names.push("…".to_owned());
    }
    names.join(", ")
}

fn parse_deadline(value: &str) -> Result<String, ToolError> {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| ToolError::new(format!("срок «{value}» не дата: нужен вид 2026-12-31")))
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Файл, прочитанный с диска и готовый к загрузке.
struct PreparedFile {
    name: String,
    mime: String,
    bytes: Vec<u8>,
}

/// Результат загрузки нескольких файлов.
///
/// Один неудачный файл не отменяет остальные: успешные получают ссылки,
/// а неудачные перечисляются в ответе — иначе загруженные вложения остались
/// бы без пояснения, кому они нужны.
#[derive(Default)]
struct UploadBatch {
    uploaded: Vec<Attachment>,
    failed: Vec<UploadFailure>,
}

struct UploadFailure {
    name: String,
    size: u64,
    error: String,
}

impl UploadBatch {
    fn failure_note(&self) -> String {
        if self.failed.is_empty() {
            return String::new();
        }
        let lines = self
            .failed
            .iter()
            .map(|failure| {
                format!(
                    "- «{}» — {}: {}",
                    failure.name,
                    size_and_bytes(failure.size),
                    failure.error
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("\nНе загрузились ({}):\n{lines}", self.failed.len())
    }
}

fn size_and_bytes(bytes: u64) -> String {
    format!("{} ({} Б)", format::human_size(bytes), bytes)
}

/// Читает файлы и проверяет ограничения до обращения к Трекеру.
fn read_files(paths: &[String]) -> Result<Vec<PreparedFile>, ToolError> {
    if paths.len() > MAX_FILES {
        return Err(ToolError::new(format!(
            "слишком много файлов: {} (не больше {MAX_FILES} за вызов)",
            paths.len()
        )));
    }

    let mut total = 0u64;
    let mut files = Vec::with_capacity(paths.len());

    for path in paths {
        let path = std::path::Path::new(path);
        if !path.is_absolute() {
            return Err(ToolError::new(format!(
                "нужен абсолютный путь к файлу: {}",
                path.display()
            )));
        }

        let metadata = std::fs::metadata(path).map_err(|error| {
            ToolError::new(format!("файл {} не читается: {error}", path.display()))
        })?;
        if !metadata.is_file() {
            return Err(ToolError::new(format!("{} — это не файл", path.display())));
        }
        if metadata.len() > MAX_FILE_BYTES {
            return Err(ToolError::new(format!(
                "файл «{}» — {}, а предел — {} на файл. Разбейте его или загрузите \
                 по частям",
                path.display(),
                size_and_bytes(metadata.len()),
                format::human_size(MAX_FILE_BYTES)
            )));
        }
        total += metadata.len();
        if total > MAX_TOTAL_BYTES {
            return Err(ToolError::new(format!(
                "файлы вместе — {}, а предел — {} за вызов. Загрузите их по частям",
                size_and_bytes(total),
                format::human_size(MAX_TOTAL_BYTES)
            )));
        }

        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| ToolError::new(format!("у файла {} нет имени", path.display())))?
            .to_owned();
        let bytes = std::fs::read(path).map_err(|error| {
            ToolError::new(format!("файл {} не читается: {error}", path.display()))
        })?;

        files.push(PreparedFile {
            mime: mime_for(&name).to_owned(),
            name,
            bytes,
        });
    }

    Ok(files)
}

/// Тип файла по расширению: Трекер показывает его в списке вложений.
fn mime_for(name: &str) -> &'static str {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => "application/octet-stream",
    }
}

/// Ссылка на вложение в разметке, которую понимает Трекер и сам клиент.
///
/// Адрес относительный (`/ajax/v2/attachments/…`), как его пишет веб-клиент;
/// абсолютный адрес API в браузере без токена не откроется.
fn attachment_reference(attachment: &Attachment) -> String {
    let label = yfm_label(&attachment.name);
    if attachment.is_image() {
        format!(
            "![{label}](/ajax/v2/attachments/{}?inline=true)",
            attachment.id
        )
    } else {
        format!(
            ":file[{label}](/ajax/v2/attachments/{}?inline=true){{type=\"{}\"}}",
            attachment.id, attachment.mime_type
        )
    }
}

fn yfm_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|character| match character {
            '[' | ']' | '\r' | '\n' => '_',
            other => other,
        })
        .collect();
    if label.trim().is_empty() {
        "файл".to_owned()
    } else {
        label
    }
}

fn find_column<'a>(board: &'a Board, name: &str) -> Option<&'a ft_core::BoardColumn> {
    let name = name.trim();
    let lowered = name.to_lowercase();
    board.columns.iter().find(|column| {
        column.id == name || column.name.to_lowercase() == lowered || column.name == name
    })
}

fn unknown_column(board: &Board, name: &str) -> String {
    let known = board
        .columns
        .iter()
        .map(|column| format!("{} (id {})", column.name, column.id))
        .collect::<Vec<_>>()
        .join(", ");
    if known.is_empty() {
        format!("у доски нет колонок, перевести в «{name}» нельзя")
    } else {
        format!("колонка «{name}» не найдена. Есть: {known}")
    }
}

fn available(transitions: &[Transition]) -> String {
    if transitions.is_empty() {
        return "нет доступных переходов".to_owned();
    }
    transitions
        .iter()
        .map(|transition| {
            format!(
                "{} ({})",
                transition.to_status_display, transition.to_status_key
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn dimensions(attachment: &Attachment) -> String {
    attachment
        .dimensions()
        .map(|(width, height)| format!("{width}×{height}"))
        .unwrap_or_else(|| "размер неизвестен".to_owned())
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    let total = line.chars().count();
    if total <= 100 {
        return line.to_owned();
    }
    let clipped: String = line.chars().take(100).collect();
    format!("{clipped}…")
}

fn clip_file(text: &str) -> String {
    let total = text.chars().count();
    if total <= MAX_FILE_CHARS {
        return text.to_owned();
    }
    let clipped: String = text.chars().take(MAX_FILE_CHARS).collect();
    format!("{clipped}\n… (обрезано: показано {MAX_FILE_CHARS} из {total} символов)")
}

fn is_text(name: &str) -> bool {
    const EXTENSIONS: [&str; 22] = [
        "txt", "log", "md", "json", "csv", "yml", "yaml", "xml", "ini", "toml", "rs", "js", "ts",
        "tsx", "jsx", "py", "java", "kt", "sql", "html", "css", "sh",
    ];
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_lowercase())
        .unwrap_or_default();
    EXTENSIONS.contains(&extension.as_str())
}

fn mime_hint(url: &str) -> Option<&str> {
    let name = url.rsplit('/').next().unwrap_or_default().to_lowercase();
    if name.ends_with(".png") {
        Some("image/png")
    } else if name.ends_with(".jpg") || name.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if name.ends_with(".webp") {
        Some("image/webp")
    } else if name.ends_with(".gif") {
        Some("image/gif")
    } else {
        None
    }
}

struct PreparedImage {
    image: ToolImage,
    width: u32,
    height: u32,
}

/// Готовит картинку к отправке: поддерживаемые форматы отдаём как есть,
/// крупные — уменьшаем и пережимаем в PNG.
fn prepare_image(bytes: &[u8], mime: Option<&str>) -> Result<PreparedImage, ToolError> {
    const SUPPORTED: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

    let decoded = image::load_from_memory(bytes).map_err(|error| {
        ToolError::new(format!(
            "не удалось разобрать картинку: {error}. Возможно, это не изображение"
        ))
    })?;
    let (width, height) = (decoded.width(), decoded.height());
    let long_side = width.max(height);

    if long_side <= MAX_IMAGE_SIDE
        && bytes.len() <= MAX_IMAGE_BYTES
        && mime.is_some_and(|mime| SUPPORTED.contains(&mime))
    {
        return Ok(PreparedImage {
            image: ToolImage {
                data: bytes.to_vec(),
                mime: mime.unwrap_or("image/png").to_owned(),
            },
            width,
            height,
        });
    }

    let resized = if long_side > MAX_IMAGE_SIDE {
        decoded.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let (width, height) = (resized.width(), resized.height());

    let mut png = Vec::new();
    resized
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| ToolError::new(format!("не удалось пережать картинку: {error}")))?;

    Ok(PreparedImage {
        image: ToolImage {
            data: png,
            mime: "image/png".to_owned(),
        },
        width,
        height,
    })
}

fn safe_name(name: &str) -> String {
    let name = name.trim();
    let mut safe = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_alphanumeric() || matches!(character, '.' | '-' | '_' | '(' | ')') {
            safe.push(character);
        } else {
            safe.push('_');
        }
    }
    if safe.is_empty() {
        "file".to_owned()
    } else {
        safe
    }
}

/// Заглушка API для тестов инструментов.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::testing::FakeLink;
    use crate::link::BoardView;
    use ft_api::Credentials;
    use ft_core::{BoardColumn, Comment, EntityRef, Issue, Link, LinkDirection, User};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn board() -> Board {
        Board {
            id: 42,
            name: "Разработка".into(),
            columns: vec![
                BoardColumn {
                    id: "1".into(),
                    name: "Открыт".into(),
                    statuses: vec![EntityRef::new("1", "open", "Открыт")],
                },
                BoardColumn {
                    id: "2".into(),
                    name: "В работе".into(),
                    statuses: vec![EntityRef::new("2", "inProgress", "В работе")],
                },
                BoardColumn {
                    id: "3".into(),
                    name: "На проверке".into(),
                    statuses: vec![EntityRef::new("3", "review", "На проверке")],
                },
            ],
            use_ranking: false,
        }
    }

    fn issue() -> Issue {
        Issue {
            key: IssueKey::parse("ARCHGAN-142").expect("ключ корректен"),
            summary: "Падает экспорт отчёта в XLSX".into(),
            description: "![скрин](https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1638/image.png)"
                .into(),
            status: EntityRef::new("2", "inProgress", "В работе"),
            priority: None,
            issue_type: None,
            queue: None,
            assignee: Some(User {
                id: "1".into(),
                login: None,
                display: "Егор Смирнов".into(),
                email: None,
                avatar_url: None,
            }),
            created_at: None,
            updated_at: Some(
                DateTime::parse_from_rfc3339("2026-12-09T14:02:05+03:00").expect("дата"),
            ),
            board_ids: vec![42],
            comments_count: 1,
            favorite: false,
            deadline: None,
            status_category: Some("inProgress".into()),
            status_start: None,
            parent: None,
            cover: None,
        }
    }

    fn png() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("png кодируется");
        out.into_inner()
    }

    fn file_attachment(id: &str, name: &str) -> Attachment {
        Attachment {
            id: id.to_owned(),
            name: name.to_owned(),
            mime_type: "text/plain".into(),
            size: 10,
            content_url: format!(
                "https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/{id}/{name}"
            ),
            thumbnail_url: None,
            width: None,
            height: None,
        }
    }

    /// Кладёт файл во временный каталог и возвращает абсолютный путь.
    fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let directory = temp_dir();
        let path = directory.join(name);
        std::fs::write(&path, bytes).expect("временный файл");
        path
    }

    /// Создаёт файл нужного размера, не занимая память под содержимое.
    fn sparse_file(name: &str, size: u64) -> std::path::PathBuf {
        let path = temp_dir().join(name);
        let file = std::fs::File::create(&path).expect("временный файл");
        file.set_len(size).expect("размер файла");
        path
    }

    fn temp_dir() -> std::path::PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "ft-mcp-files-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).expect("временный каталог");
        directory
    }

    #[derive(Default)]
    struct FakeApi {
        issues: Vec<Issue>,
        issue: Option<Issue>,
        comments: Vec<Comment>,
        attachments: Vec<Attachment>,
        transitions: Vec<Transition>,
        links: Vec<Link>,
        users: Vec<User>,
        priorities: Vec<EntityRef>,
        issue_types: Vec<EntityRef>,
        me: Option<User>,
        queues: Vec<EntityRef>,
        file: Vec<u8>,
        updates: Mutex<Vec<IssuePatch>>,
        comments_added: Mutex<Vec<String>>,
        comments_updated: Mutex<Vec<(String, String)>>,
        transitions_run: Mutex<Vec<String>>,
        downloads: AtomicUsize,
        created: Mutex<Vec<NewIssue>>,
        uploads: Mutex<Vec<(IssueKey, AttachmentUpload)>>,
        links_added: Mutex<Vec<(IssueKey, String, String)>>,
        links_removed: Mutex<Vec<(IssueKey, String)>>,
        attachments_removed: Mutex<Vec<(IssueKey, String)>>,
        /// id комментария, правку которого нужно смоделировать как отказ.
        comment_update_fail: Option<String>,
        /// Имя файла, загрузку которого нужно смоделировать как отказ.
        upload_fail_name: Option<String>,
        /// Создание комментария нужно смоделировать как отказ.
        add_comment_fail: bool,
        /// Правку описания нужно смоделировать как отказ.
        description_update_fail: bool,
        current: Mutex<Option<Issue>>,
        next_attachment: AtomicUsize,
    }

    impl Api for FakeApi {
        fn issues(&self, _query: &IssuesQuery) -> Result<Vec<Issue>, String> {
            Ok(self.issues.clone())
        }

        fn issue(&self, _key: &IssueKey) -> Result<Issue, String> {
            self.issue
                .clone()
                .or_else(|| self.current.lock().expect("задача не отравлена").clone())
                .ok_or_else(|| "нет задачи".to_owned())
        }

        fn comments(&self, _key: &IssueKey) -> Result<Vec<Comment>, String> {
            Ok(self.comments.clone())
        }

        fn attachments(&self, _key: &IssueKey) -> Result<Vec<Attachment>, String> {
            Ok(self.attachments.clone())
        }

        fn transitions(&self, _key: &IssueKey) -> Result<Vec<Transition>, String> {
            Ok(self.transitions.clone())
        }

        fn links(&self, _key: &IssueKey) -> Result<Vec<Link>, String> {
            Ok(self.links.clone())
        }

        fn download(&self, _url: &str) -> Result<Vec<u8>, String> {
            self.downloads.fetch_add(1, Ordering::Relaxed);
            Ok(self.file.clone())
        }

        fn users(&self) -> Result<Vec<User>, String> {
            Ok(self.users.clone())
        }

        fn me(&self) -> Result<User, String> {
            self.me
                .clone()
                .ok_or_else(|| "текущий пользователь неизвестен".to_owned())
        }

        fn priorities(&self) -> Result<Vec<EntityRef>, String> {
            Ok(self.priorities.clone())
        }

        fn issue_types(&self) -> Result<Vec<EntityRef>, String> {
            Ok(self.issue_types.clone())
        }

        fn queues(&self) -> Result<Vec<EntityRef>, String> {
            Ok(self.queues.clone())
        }

        fn create_issue(&self, draft: &NewIssue) -> Result<Issue, String> {
            self.created
                .lock()
                .expect("созданные не отравлены")
                .push(draft.clone());

            let value = draft.to_value();
            let mut issue = issue();
            issue.key = IssueKey::parse("ARCHGAN-200").expect("ключ");
            issue.summary = draft.summary().to_owned();
            issue.description = value
                .get("description")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_owned();
            issue.status = EntityRef::new("1", "open", "Открыт");
            if let Some(key) = value.get("priority").and_then(|value| value.as_str()) {
                issue.priority = self
                    .priorities
                    .iter()
                    .find(|priority| priority.key == key)
                    .cloned();
            }
            if let Some(key) = value.get("type").and_then(|value| value.as_str()) {
                issue.issue_type = self
                    .issue_types
                    .iter()
                    .find(|issue_type| issue_type.key == key)
                    .cloned();
            }
            if let Some(login) = value.get("assignee").and_then(|value| value.as_str()) {
                issue.assignee = self
                    .users
                    .iter()
                    .find(|user| user.login.as_deref() == Some(login))
                    .cloned();
            }
            if let Some(date) = value.get("deadline").and_then(|value| value.as_str()) {
                issue.deadline = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok();
            }
            issue.created_at = Some(Local::now().fixed_offset());
            issue.updated_at = issue.created_at;

            *self.current.lock().expect("задача не отравлена") = Some(issue.clone());
            Ok(issue)
        }

        fn upload(&self, key: &IssueKey, upload: &AttachmentUpload) -> Result<Attachment, String> {
            self.uploads
                .lock()
                .expect("загрузки не отравлены")
                .push((key.clone(), upload.clone()));

            if self.upload_fail_name.as_deref() == Some(upload.name.as_str()) {
                return Err("Трекер отклонил файл".to_owned());
            }

            let id = self.next_attachment.fetch_add(1, Ordering::Relaxed) + 1;
            Ok(Attachment {
                id: id.to_string(),
                name: upload.name.clone(),
                mime_type: upload.mime.clone(),
                size: upload.bytes.len() as u64,
                content_url: format!(
                    "https://api.tracker.yandex.net/v3/issues/{key}/attachments/{id}/{}",
                    upload.name
                ),
                thumbnail_url: None,
                width: None,
                height: None,
            })
        }

        fn update(&self, _key: &IssueKey, patch: &IssuePatch) -> Result<Issue, String> {
            if self.description_update_fail && patch.description.is_some() {
                return Err("описание не сохранилось".to_owned());
            }
            self.updates
                .lock()
                .expect("патчи не отравлены")
                .push(patch.clone());
            let mut issue = self
                .issue
                .clone()
                .or_else(|| self.current.lock().expect("задача не отравлена").clone())
                .ok_or_else(|| "нет задачи".to_owned())?;
            if let Some(summary) = &patch.summary {
                issue.summary = summary.clone();
            }
            if let Some(description) = &patch.description {
                issue.description = description.clone();
            }
            match &patch.assignee {
                Some(ft_api::FieldValue::Set(login)) => {
                    issue.assignee = self
                        .users
                        .iter()
                        .find(|user| user.login.as_deref() == Some(login.as_str()))
                        .cloned();
                }
                Some(ft_api::FieldValue::Clear) => issue.assignee = None,
                None => {}
            }
            if let Some(key) = &patch.priority {
                issue.priority = self
                    .priorities
                    .iter()
                    .find(|priority| &priority.key == key)
                    .cloned();
            }
            if let Some(key) = &patch.issue_type {
                issue.issue_type = self
                    .issue_types
                    .iter()
                    .find(|issue_type| &issue_type.key == key)
                    .cloned();
            }
            match &patch.deadline {
                Some(ft_api::FieldValue::Set(date)) => {
                    issue.deadline = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok();
                }
                Some(ft_api::FieldValue::Clear) => issue.deadline = None,
                None => {}
            }
            match &patch.parent {
                Some(ft_api::FieldValue::Set(parent)) => {
                    issue.parent = Some(EntityRef::new("", parent.clone(), parent.clone()));
                }
                Some(ft_api::FieldValue::Clear) => issue.parent = None,
                None => {}
            }
            issue.updated_at = Some(Local::now().fixed_offset());
            *self.current.lock().expect("задача не отравлена") = Some(issue.clone());
            Ok(issue)
        }

        fn add_comment(&self, _key: &IssueKey, text: &str) -> Result<Comment, String> {
            if self.add_comment_fail {
                return Err("комментарий не принят".to_owned());
            }
            self.comments_added
                .lock()
                .expect("комментарии не отравлены")
                .push(text.to_owned());
            Ok(Comment {
                id: "77".into(),
                text: text.to_owned(),
                author: None,
                created_at: None,
            })
        }

        fn update_comment(
            &self,
            _key: &IssueKey,
            comment_id: &str,
            text: &str,
        ) -> Result<Comment, String> {
            if self.comment_update_fail.as_deref() == Some(comment_id) {
                return Err("нельзя править чужой комментарий".to_owned());
            }
            self.comments_updated
                .lock()
                .expect("правки комментариев не отравлены")
                .push((comment_id.to_owned(), text.to_owned()));
            Ok(Comment {
                id: comment_id.to_owned(),
                text: text.to_owned(),
                author: None,
                created_at: None,
            })
        }

        fn add_link(
            &self,
            key: &IssueKey,
            relationship: &str,
            target: &str,
        ) -> Result<Link, String> {
            self.links_added.lock().expect("связи не отравлены").push((
                key.clone(),
                relationship.to_owned(),
                target.to_owned(),
            ));
            Ok(Link {
                id: "900".into(),
                direction: LinkDirection::Outward,
                link_type: relationship.to_owned(),
                label: relationship.to_owned(),
                target_key: IssueKey::parse(target).map_err(|_| "плохой ключ".to_owned())?,
                target_summary: "Вторая задача".into(),
            })
        }

        fn remove_link(&self, key: &IssueKey, link_id: &str) -> Result<(), String> {
            self.links_removed
                .lock()
                .expect("удалённые связи не отравлены")
                .push((key.clone(), link_id.to_owned()));
            Ok(())
        }

        fn remove_attachment(&self, key: &IssueKey, attachment_id: &str) -> Result<(), String> {
            self.attachments_removed
                .lock()
                .expect("удалённые вложения не отравлены")
                .push((key.clone(), attachment_id.to_owned()));
            Ok(())
        }

        fn execute_transition(&self, _key: &IssueKey, transition_id: &str) -> Result<(), String> {
            self.transitions_run
                .lock()
                .expect("переходы не отравлены")
                .push(transition_id.to_owned());
            Ok(())
        }
    }

    fn toolbox(api: FakeApi, read_only: bool) -> (Toolbox, std::sync::Arc<FakeLink>, Arc<Shared>) {
        shared_toolbox(Arc::new(api), read_only)
    }

    fn shared_toolbox(
        api: Arc<FakeApi>,
        read_only: bool,
    ) -> (Toolbox, std::sync::Arc<FakeLink>, Arc<Shared>) {
        let link = FakeLink::new();
        *link.board.lock().expect("доска") = Some(BoardView {
            board: board(),
            loaded: 12,
            has_more: false,
        });
        *link.credentials.lock().expect("учётные данные") = Some(Credentials::new(
            ft_api::Token::new("secret"),
            ft_api::Organization::cloud("bpf0000000000000000"),
        ));
        let shared = Arc::new(Shared::new());
        let toolbox = Toolbox::new(
            link.clone(),
            api,
            ToolOptions {
                read_only,
                download_dir: std::env::temp_dir().join("ft-mcp-tests"),
            },
            Arc::clone(&shared),
        );
        (toolbox, link, shared)
    }

    #[test]
    fn board_describes_columns() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let text = toolbox.board().expect("доска есть").text;
        assert!(text.contains("2. В работе [id 2]"));
    }

    #[test]
    fn tasks_filter_by_column() {
        let api = FakeApi {
            issues: vec![issue()],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let outcome = toolbox
            .tasks(&TasksArgs {
                column: Some("в работе".into()),
                query: None,
                limit: None,
                page: None,
            })
            .expect("список получен");
        assert!(outcome.text.contains("ARCHGAN-142"));

        let empty = toolbox
            .tasks(&TasksArgs {
                column: Some("На проверке".into()),
                query: None,
                limit: None,
                page: None,
            })
            .expect("список получен");
        assert!(empty.text.contains("Ничего не найдено"));
    }

    #[test]
    fn tasks_report_unknown_column() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let error = toolbox
            .tasks(&TasksArgs {
                column: Some("Готово".into()),
                query: None,
                limit: None,
                page: None,
            })
            .expect_err("колонки нет");
        assert!(error.message.contains("не найдена"));
        assert!(error.message.contains("В работе"));
    }

    #[test]
    fn task_lists_images_and_transitions() {
        let api = FakeApi {
            issue: Some(issue()),
            comments: vec![Comment {
                id: "1".into(),
                text: "текст".into(),
                author: None,
                created_at: None,
            }],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let outcome = toolbox
            .task(&TaskArgs {
                key: "ARCHGAN-142".into(),
            })
            .expect("задача прочитана");
        assert!(outcome.text.contains("Версия: 2026-12-09T14:02:05+03:00"));
        assert!(outcome.text.contains("inline-1 — описание"));
    }

    #[test]
    fn image_returns_bytes_for_inline_reference() {
        let api = FakeApi {
            issue: Some(issue()),
            comments: Vec::new(),
            file: png(),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let outcome = toolbox
            .image(&ReferenceArgs {
                reference: "ARCHGAN-142/inline-1".into(),
            })
            .expect("картинка получена");
        assert_eq!(outcome.images.len(), 1);
        assert_eq!(outcome.images[0].mime, "image/png");
        assert!(outcome.text.contains("inline-1"));
    }

    #[test]
    fn image_reports_unknown_reference_kind() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let error = toolbox
            .image(&ReferenceArgs {
                reference: "ARCHGAN-142/file-1".into(),
            })
            .expect_err("file — не картинка");
        assert!(error.message.contains("image принимает"));
    }

    #[test]
    fn file_returns_text_for_text_attachment() {
        let api = FakeApi {
            attachments: vec![Attachment {
                id: "1639".into(),
                name: "dump.txt".into(),
                mime_type: "text/plain".into(),
                size: 12,
                content_url:
                    "https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1639/dump.txt"
                        .into(),
                thumbnail_url: None,
                width: None,
                height: None,
            }],
            file: b"stroka\nvtoraya".to_vec(),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let outcome = toolbox
            .file(&ReferenceArgs {
                reference: "ARCHGAN-142/att-1639".into(),
            })
            .expect("файл прочитан");
        assert!(outcome.text.contains("stroka"));
    }

    #[test]
    fn move_runs_transition_for_target_column() {
        let api = FakeApi {
            issue: Some(issue()),
            transitions: vec![
                Transition {
                    id: "toReview".into(),
                    display: "На проверку".into(),
                    to_status_key: "review".into(),
                    to_status_display: "На проверке".into(),
                },
                Transition {
                    id: "close".into(),
                    display: "Закрыть".into(),
                    to_status_key: "closed".into(),
                    to_status_display: "Закрыт".into(),
                },
            ],
            ..FakeApi::default()
        };
        let (toolbox, link, _) = toolbox(api, false);
        let outcome = toolbox
            .move_task(&MoveArgs {
                key: "ARCHGAN-142".into(),
                column: "На проверке".into(),
            })
            .expect("переход выполнен");
        assert!(outcome.text.contains("В работе → На проверке"));
        assert_eq!(
            link.changes.lock().expect("изменения").len(),
            1,
            "окно должно узнать об изменении"
        );
    }

    #[test]
    fn move_reports_when_already_in_column() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let outcome = toolbox
            .move_task(&MoveArgs {
                key: "ARCHGAN-142".into(),
                column: "В работе".into(),
            })
            .expect("ответ получен");
        assert!(outcome.text.contains("уже в колонке"));
    }

    #[test]
    fn move_lists_available_transitions_when_blocked() {
        let api = FakeApi {
            issue: Some(issue()),
            transitions: vec![Transition {
                id: "close".into(),
                display: "Закрыть".into(),
                to_status_key: "closed".into(),
                to_status_display: "Закрыт".into(),
            }],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let error = toolbox
            .move_task(&MoveArgs {
                key: "ARCHGAN-142".into(),
                column: "На проверке".into(),
            })
            .expect_err("перехода нет");
        assert!(error.message.contains("Закрыт (closed)"));
    }

    #[test]
    fn update_task_sends_only_given_fields_and_notifies() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, link, _) = toolbox(api, false);
        let outcome = toolbox
            .update_task(&UpdateTaskArgs {
                key: "ARCHGAN-142".into(),
                summary: Some("Новый заголовок".into()),
                description: None,
                assignee: None,
                priority: None,
                issue_type: None,
                deadline: None,
                parent: None,
                if_updated: None,
            })
            .expect("текст изменён");
        assert!(outcome.text.contains("Новый заголовок"));
        assert_eq!(link.changes.lock().expect("изменения").len(), 1);
    }

    #[test]
    fn update_task_rejects_stale_version() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let error = toolbox
            .update_task(&UpdateTaskArgs {
                key: "ARCHGAN-142".into(),
                summary: Some("Другой".into()),
                description: None,
                assignee: None,
                priority: None,
                issue_type: None,
                deadline: None,
                parent: None,
                if_updated: Some("2026-12-09T10:00:00+03:00".into()),
            })
            .expect_err("версия устарела");
        assert!(error.message.contains("изменили"));
    }

    fn sample_user(display: &str, login: &str) -> User {
        User {
            id: login.to_owned(),
            login: Some(login.to_owned()),
            display: display.to_owned(),
            email: None,
            avatar_url: None,
        }
    }

    fn update_args() -> UpdateTaskArgs {
        UpdateTaskArgs {
            key: "ARCHGAN-142".into(),
            summary: None,
            description: None,
            assignee: None,
            priority: None,
            issue_type: None,
            deadline: None,
            parent: None,
            if_updated: None,
        }
    }

    #[test]
    fn update_task_sets_assignee_by_display_name() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![
                sample_user("Егор Смирнов", "smirnov"),
                sample_user("Анна Петрова", "petrova"),
            ],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.assignee = Some("егор смирнов".into());

        let outcome = toolbox.update_task(&args).expect("исполнитель назначен");
        assert!(outcome.text.contains("исполнитель → Егор Смирнов"));
        assert!(outcome.text.contains("Исполнитель: Егор Смирнов"));
    }

    #[test]
    fn update_task_assigns_assignee_by_login() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![sample_user("Егор Смирнов", "smirnov")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.assignee = Some("SMIRNOV".into());

        let outcome = toolbox.update_task(&args).expect("исполнитель назначен");
        assert!(outcome.text.contains("Егор Смирнов"));
    }

    #[test]
    fn update_task_clears_assignee_with_empty_string() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.assignee = Some(String::new());

        let outcome = toolbox.update_task(&args).expect("исполнитель снят");
        assert!(outcome.text.contains("исполнитель снят"));
        assert!(outcome.text.contains("Исполнитель: не назначен"));
    }

    #[test]
    fn update_task_reports_unknown_assignee() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![sample_user("Егор Смирнов", "smirnov")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.assignee = Some("Иван".into());

        let error = toolbox.update_task(&args).expect_err("сотрудника нет");
        assert!(error.message.contains("не найден"));
        assert!(error.message.contains("Егор Смирнов (smirnov)"));
    }

    #[test]
    fn update_task_reports_ambiguous_assignee() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![
                sample_user("Егор Смирнов", "smirnov"),
                sample_user("Егор Петров", "petrov"),
            ],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.assignee = Some("Егор".into());

        let error = toolbox.update_task(&args).expect_err("двое подходят");
        assert!(error.message.contains("нескольким"));
    }

    #[test]
    fn update_task_resolves_priority_type_and_deadline() {
        let api = FakeApi {
            issue: Some(issue()),
            priorities: vec![EntityRef::new("1", "critical", "Критичный")],
            issue_types: vec![EntityRef::new("2", "bug", "Ошибка")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.priority = Some("критичный".into());
        args.issue_type = Some("bug".into());
        args.deadline = Some("2026-12-31".into());

        let outcome = toolbox.update_task(&args).expect("поля изменены");
        assert!(outcome.text.contains("приоритет → Критичный"));
        assert!(outcome.text.contains("тип → Ошибка"));
        assert!(outcome.text.contains("31.12.2026"));
    }

    #[test]
    fn update_task_refuses_to_clear_priority_and_type() {
        // API принимает `null` с ответом 200, но значение не меняет:
        // обещать агенту снятие нельзя.
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let mut priority = update_args();
        priority.priority = Some(String::new());
        let error = toolbox.update_task(&priority).expect_err("снять нельзя");
        assert!(error.message.contains("нельзя снять"));

        let mut issue_type = update_args();
        issue_type.issue_type = Some(String::new());
        let error = toolbox.update_task(&issue_type).expect_err("снять нельзя");
        assert!(error.message.contains("нельзя снять"));
    }

    #[test]
    fn update_task_rejects_malformed_deadline() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let mut args = update_args();
        args.deadline = Some("31.12.2026".into());

        let error = toolbox.update_task(&args).expect_err("формат неверный");
        assert!(error.message.contains("не дата"));
    }

    #[test]
    fn read_only_blocks_writes_but_not_reads() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, true);
        assert!(toolbox
            .task(&TaskArgs {
                key: "ARCHGAN-142".into()
            })
            .is_ok());
        let error = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: Some("привет".into()),
                files: None,
            })
            .expect_err("запись запрещена");
        assert!(error.message.contains("только на чтение"));
    }

    #[test]
    fn comment_rejects_empty_text() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let error = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: Some("   ".into()),
                files: None,
            })
            .expect_err("пустой комментарий");
        assert!(error.message.contains("пустой"));
    }

    #[test]
    fn calls_are_logged() {
        let (toolbox, _, shared) = toolbox(FakeApi::default(), false);
        let _ = toolbox.board();
        let records = shared.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].tool, "board");
        assert!(records[0].ok);
    }

    #[test]
    fn reference_parsing_is_strict() {
        assert!(Reference::parse("ARCHGAN-142/att-1638").is_ok());
        assert!(Reference::parse("ARCHGAN-142/inline-2").is_ok());
        assert!(Reference::parse("ARCHGAN-142/file-1").is_ok());
        assert!(Reference::parse("ARCHGAN-142/inline-0").is_err());
        assert!(Reference::parse("att-1638").is_err());
        assert!(Reference::parse("ARCHGAN-142/что-то").is_err());
    }

    #[test]
    fn links_are_mentioned_in_task() {
        let api = FakeApi {
            issue: Some(issue()),
            links: vec![Link {
                id: "5".into(),
                direction: LinkDirection::Outward,
                link_type: "subtask".into(),
                label: "Подзадача".into(),
                target_key: IssueKey::parse("ARCHGAN-150").expect("ключ"),
                target_summary: "Добавить колонку".into(),
            }],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);
        let text = toolbox
            .task(&TaskArgs {
                key: "ARCHGAN-142".into(),
            })
            .expect("задача")
            .text;
        assert!(text.contains("Подзадача: ARCHGAN-150"));
    }

    fn create_args() -> CreateTaskArgs {
        CreateTaskArgs {
            queue: "ARCHGAN".into(),
            summary: "Задача с файлами".into(),
            description: None,
            files: None,
            assignee: None,
            priority: None,
            issue_type: None,
            deadline: None,
            parent: None,
        }
    }

    #[test]
    fn create_task_attaches_files_to_description() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, link, _) = shared_toolbox(Arc::clone(&api), false);
        let photo = temp_file("photo.png", &png());
        let log = temp_file("log.txt", b"hello");

        let mut args = create_args();
        args.description = Some("Описание".into());
        args.files = Some(vec![photo.display().to_string(), log.display().to_string()]);

        let outcome = toolbox.create_task(&args).expect("задача создана");
        assert!(outcome.text.contains("ARCHGAN-200"));
        assert!(outcome.text.contains("Файлов: 2"));

        let created = api.created.lock().expect("созданные");
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].summary(), "Задача с файлами");

        let uploads = api.uploads.lock().expect("загрузки");
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0].1.name, "photo.png");
        assert_eq!(uploads[0].1.mime, "image/png");

        let updates = api.updates.lock().expect("патчи");
        let description = updates
            .last()
            .and_then(|patch| patch.description.as_deref())
            .expect("описание обновлено");
        assert!(description.starts_with("Описание"));
        assert!(description.contains("![photo.png](/ajax/v2/attachments/1?inline=true)"));
        assert!(description
            .contains(":file[log.txt](/ajax/v2/attachments/2?inline=true){type=\"text/plain\"}"));
        assert_eq!(link.changes.lock().expect("изменения").len(), 1);
    }

    #[test]
    fn create_task_without_files_does_not_touch_description() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let mut args = create_args();
        args.description = Some("Только текст".into());
        toolbox.create_task(&args).expect("задача создана");

        assert!(api.updates.lock().expect("патчи").is_empty());
        assert!(api.uploads.lock().expect("загрузки").is_empty());
    }

    #[test]
    fn create_task_rejects_missing_file_before_creating() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let mut args = create_args();
        args.files = Some(vec![r"C:\definitely-missing-ft\file.txt".into()]);

        let error = toolbox.create_task(&args).expect_err("файла нет");
        assert!(error.message.contains("не читается"));
        assert!(api.created.lock().expect("созданные").is_empty());
        assert!(api.uploads.lock().expect("загрузки").is_empty());
    }

    #[test]
    fn create_task_rejects_relative_path() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(api, false);

        let mut args = create_args();
        args.files = Some(vec!["file.txt".into()]);

        let error = toolbox.create_task(&args).expect_err("путь относительный");
        assert!(error.message.contains("абсолютный"));
    }

    #[test]
    fn comment_uploads_file_and_appends_reference() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("dump.txt", b"log");

        let outcome = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: Some("Смотрите".into()),
                files: Some(vec![path.display().to_string()]),
            })
            .expect("комментарий добавлен");

        assert!(outcome.text.contains("файлов: 1"));
        let added = api.comments_added.lock().expect("комментарии");
        assert_eq!(added.len(), 1);
        assert!(added[0].contains("Смотрите"));
        assert!(added[0]
            .contains(":file[dump.txt](/ajax/v2/attachments/1?inline=true){type=\"text/plain\"}"));
    }

    #[test]
    fn comment_with_only_files_is_allowed() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("photo.png", &png());

        toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: None,
                files: Some(vec![path.display().to_string()]),
            })
            .expect("комментарий с файлом");

        let added = api.comments_added.lock().expect("комментарии");
        assert!(added[0].contains("![photo.png](/ajax/v2/attachments/1?inline=true)"));
    }

    #[test]
    fn me_returns_the_current_user() {
        let api = FakeApi {
            me: Some(sample_user("Егор Смирнов", "smirnov")),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let text = toolbox.me().expect("пользователь получен").text;
        assert!(text.contains("Вы — Егор Смирнов"));
        assert!(text.contains("Логин: smirnov"));
        assert!(text.contains("bpf0000000000000000"));
    }

    #[test]
    fn dictionaries_show_requested_sections() {
        let api = FakeApi {
            users: vec![sample_user("Егор Смирнов", "smirnov")],
            priorities: vec![EntityRef::new("3", "critical", "Критичный")],
            issue_types: vec![EntityRef::new("1", "bug", "Ошибка")],
            queues: vec![EntityRef::new("9", "ARCHGAN", "Генератор озеленения")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let text = toolbox
            .dictionaries(&DictionariesArgs {
                kind: None,
                query: None,
                limit: None,
            })
            .expect("справочники получены")
            .text;

        assert!(text.contains("Сотрудники (1):"));
        assert!(text.contains("- Егор Смирнов — smirnov"));
        assert!(text.contains("- Критичный (critical)"));
        assert!(text.contains("- Ошибка (bug)"));
        assert!(text.contains("- Генератор озеленения (ARCHGAN)"));
        assert!(text.contains("- depends on — «зависит от»"));
    }

    #[test]
    fn dictionaries_only_read_the_requested_kind() {
        let api = FakeApi {
            users: vec![sample_user("Егор Смирнов", "smirnov")],
            priorities: vec![EntityRef::new("3", "critical", "Критичный")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let text = toolbox
            .dictionaries(&DictionariesArgs {
                kind: Some("пользователи".into()),
                query: Some("смирн".into()),
                limit: None,
            })
            .expect("сотрудники получены")
            .text;

        assert!(text.contains("Сотрудники (1):"));
        assert!(!text.contains("Приоритеты"));
    }

    #[test]
    fn dictionaries_explain_relationship_values() {
        // В API уходит фраза `depends on`, а не id типа `depends`:
        // именно её и должен увидеть агент в справочнике.
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let text = toolbox
            .dictionaries(&DictionariesArgs {
                kind: Some("link_types".into()),
                query: None,
                limit: None,
            })
            .expect("типы связей получены")
            .text;

        assert!(text.contains("- depends on — «зависит от»"));
        assert!(!text.contains("- depends —"));
        assert!(text.contains("- is dependent by — «блокирует»"));
    }

    #[test]
    fn dictionaries_reject_unknown_kind() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let error = toolbox
            .dictionaries(&DictionariesArgs {
                kind: Some("статусы".into()),
                query: None,
                limit: None,
            })
            .expect_err("такого раздела нет");
        assert!(error.message.contains("не понимаю kind"));
        assert!(error.message.contains("link_types"));
    }

    #[test]
    fn update_task_assigns_to_me() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![sample_user("Другой Сотрудник", "other")],
            me: Some(sample_user("Егор Смирнов", "smirnov")),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let mut args = update_args();
        args.assignee = Some("@me".into());
        let outcome = toolbox.update_task(&args).expect("исполнитель назначен");

        assert!(outcome.text.contains("исполнитель → Егор Смирнов"));
    }

    #[test]
    fn update_task_assigns_to_ya() {
        let api = FakeApi {
            issue: Some(issue()),
            users: vec![sample_user("Другой Сотрудник", "other")],
            me: Some(sample_user("Егор Смирнов", "smirnov")),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let mut args = update_args();
        args.assignee = Some("я".into());
        toolbox.update_task(&args).expect("исполнитель назначен");
    }

    #[test]
    fn update_task_sets_and_clears_parent() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let mut args = update_args();
        args.parent = Some("ARCHGAN-5".into());
        let outcome = toolbox.update_task(&args).expect("родитель назначен");
        assert!(outcome.text.contains("родитель → ARCHGAN-5"));
        assert!(outcome.text.contains("Родитель: ARCHGAN-5"));

        let mut clear = update_args();
        clear.parent = Some(String::new());
        let outcome = toolbox.update_task(&clear).expect("родитель снят");
        assert!(outcome.text.contains("родитель снят"));
        assert!(outcome.text.contains("Родитель: нет"));
    }

    #[test]
    fn update_task_rejects_self_as_parent() {
        let api = FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let mut args = update_args();
        args.parent = Some("ARCHGAN-142".into());
        let error = toolbox
            .update_task(&args)
            .expect_err("сам себе не родитель");
        assert!(error.message.contains("самой себе"));
    }

    #[test]
    fn create_task_sends_parent() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let mut args = create_args();
        args.parent = Some("ARCHGAN-5".into());
        toolbox.create_task(&args).expect("задача создана");

        let created = api.created.lock().expect("созданные");
        assert_eq!(created[0].to_value()["parent"], "ARCHGAN-5");
    }

    #[test]
    fn add_link_resolves_russian_relationship_name() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let outcome = toolbox
            .add_link(&AddLinkArgs {
                key: "ARCHGAN-142".into(),
                relationship: "зависит от".into(),
                target: "ARCHGAN-7".into(),
            })
            .expect("связь создана");

        assert!(outcome.text.contains("связь"));
        assert!(outcome.text.contains("ARCHGAN-7"));
        // В API уходит фраза из документации, а не id типа `depends`.
        assert_eq!(api.links_added.lock().expect("связи")[0].1, "depends on");
    }

    #[test]
    fn add_link_maps_legacy_and_english_names() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        for (input, expected) in [
            ("dependsOn", "depends on"),
            ("blocks", "is dependent by"),
            ("subtask", "is subtask for"),
            ("parent", "is parent task for"),
        ] {
            toolbox
                .add_link(&AddLinkArgs {
                    key: "ARCHGAN-142".into(),
                    relationship: input.into(),
                    target: "ARCHGAN-7".into(),
                })
                .unwrap_or_else(|error| panic!("{input}: {error}"));
            let added = api.links_added.lock().expect("связи");
            assert_eq!(added.last().expect("связь").1, expected, "{input}");
        }
    }

    #[test]
    fn add_link_accepts_any_spelling_of_known_relationship() {
        let api = Arc::new(FakeApi::default());
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        toolbox
            .add_link(&AddLinkArgs {
                key: "ARCHGAN-142".into(),
                relationship: "Зависит от".into(),
                target: "ARCHGAN-7".into(),
            })
            .expect("связь создана");

        let added = api.links_added.lock().expect("связи");
        assert_eq!(added[0].1, "depends on");
    }

    #[test]
    fn add_link_rejects_self_and_unknown_type() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);

        let error = toolbox
            .add_link(&AddLinkArgs {
                key: "ARCHGAN-142".into(),
                relationship: "relates".into(),
                target: "ARCHGAN-142".into(),
            })
            .expect_err("сама с собой");
        assert!(error.message.contains("самой собой"));

        let error = toolbox
            .add_link(&AddLinkArgs {
                key: "ARCHGAN-142".into(),
                relationship: "дружит".into(),
                target: "ARCHGAN-7".into(),
            })
            .expect_err("типа нет");
        assert!(error.message.contains("не найден"));
        assert!(error.message.contains("relates"));
    }

    #[test]
    fn remove_link_by_id_and_by_target() {
        let api = FakeApi {
            links: vec![Link {
                id: "5".into(),
                direction: LinkDirection::Outward,
                link_type: "subtask".into(),
                label: "Подзадача".into(),
                target_key: IssueKey::parse("ARCHGAN-150").expect("ключ"),
                target_summary: "Вторая".into(),
            }],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        toolbox
            .remove_link(&RemoveLinkArgs {
                key: "ARCHGAN-142".into(),
                link: "link-5".into(),
            })
            .expect("связь удалена");

        let unknown = toolbox
            .remove_link(&RemoveLinkArgs {
                key: "ARCHGAN-142".into(),
                link: "ARCHGAN-999".into(),
            })
            .expect_err("связи нет");
        assert!(unknown.message.contains("5: Подзадача"));
    }

    #[test]
    fn remove_link_reports_ambiguous_target() {
        let link = |id: &str, label: &str| Link {
            id: id.into(),
            direction: LinkDirection::Outward,
            link_type: "relates".into(),
            label: label.into(),
            target_key: IssueKey::parse("ARCHGAN-150").expect("ключ"),
            target_summary: "Вторая".into(),
        };
        let api = FakeApi {
            links: vec![link("5", "Связана с"), link("6", "Зависит от")],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let error = toolbox
            .remove_link(&RemoveLinkArgs {
                key: "ARCHGAN-142".into(),
                link: "ARCHGAN-150".into(),
            })
            .expect_err("две связи");
        assert!(error.message.contains("несколько связей"));
        assert!(error.message.contains("5"));
        assert!(error.message.contains("6"));
    }

    #[test]
    fn attach_adds_file_to_description() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("note.txt", b"hello");

        let outcome = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![path.display().to_string()],
                comment_id: None,
            })
            .expect("файл приложен");

        assert!(outcome.text.contains("в описание"));
        let updates = api.updates.lock().expect("правки");
        let description = updates
            .last()
            .and_then(|patch| patch.description.as_deref())
            .expect("описание обновлено");
        assert!(description.contains("![скрин]"), "{description}");
        assert!(description.contains(":file[note.txt]"), "{description}");
    }

    #[test]
    fn attach_adds_file_to_existing_comment() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            comments: vec![Comment {
                id: "1791".into(),
                text: "Готово".into(),
                author: None,
                created_at: None,
            }],
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("note.txt", b"hello");

        let outcome = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![path.display().to_string()],
                comment_id: Some("1791".into()),
            })
            .expect("файл приложен к комментарию");

        assert!(outcome.text.contains("комментарий 1791"));
        let updated = api.comments_updated.lock().expect("комментарии");
        assert_eq!(updated[0].0, "1791");
        assert!(updated[0].1.contains("Готово"));
        assert!(updated[0].1.contains(":file[note.txt]"));
    }

    #[test]
    fn attach_rejects_unknown_comment_and_empty_files() {
        let api = FakeApi {
            issue: Some(issue()),
            comments: vec![Comment {
                id: "1791".into(),
                text: "Готово".into(),
                author: None,
                created_at: None,
            }],
            ..FakeApi::default()
        };
        let (toolbox, _, _) = toolbox(api, false);

        let error = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![temp_file("a.txt", b"a").display().to_string()],
                comment_id: Some("77".into()),
            })
            .expect_err("комментария нет");
        assert!(error.message.contains("нет комментария 77"));
        assert!(error.message.contains("1791"));

        let error = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: Vec::new(),
                comment_id: None,
            })
            .expect_err("файлов нет");
        assert!(error.message.contains("хотя бы один файл"));
    }

    #[test]
    fn attach_rolls_back_upload_when_comment_cannot_be_edited() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            comments: vec![Comment {
                id: "1791".into(),
                text: "Готово".into(),
                author: None,
                created_at: None,
            }],
            comment_update_fail: Some("1791".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let error = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![temp_file("a.txt", b"a").display().to_string()],
                comment_id: Some("1791".into()),
            })
            .expect_err("комментарий чужой");

        assert!(error.message.contains("Уже загруженные файлы удалены"));
        assert!(error.message.contains("Файлы не приложены"));
        // Файл не остался сиротой: его удалили после неудачной правки.
        assert_eq!(api.attachments_removed.lock().expect("удаления")[0].1, "1");
    }

    #[test]
    fn attach_checks_file_before_uploading() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let error = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![r"C:\definitely-missing-ft\note.txt".into()],
                comment_id: None,
            })
            .expect_err("файла нет");
        assert!(error.message.contains("не читается"));
        assert!(api.uploads.lock().expect("загрузки").is_empty());
    }

    #[test]
    fn remove_attachment_cleans_description_and_comments() {
        let attachment = file_attachment("1638", "note.txt");
        let reference = "![note.txt](/ajax/v2/attachments/1638?inline=true)";
        let api = Arc::new(FakeApi {
            issue: Some(Issue {
                description: format!("Текст\n\n{reference}"),
                ..issue()
            }),
            attachments: vec![attachment],
            comments: vec![Comment {
                id: "1791".into(),
                text: format!("Смотрите:\n\n{reference}"),
                author: None,
                created_at: None,
            }],
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);

        let outcome = toolbox
            .remove_attachment(&RemoveAttachmentArgs {
                key: "ARCHGAN-142".into(),
                attachment: "att-1638".into(),
            })
            .expect("вложение удалено");

        assert!(outcome.text.contains("удалено"));
        assert_eq!(
            api.attachments_removed.lock().expect("удаления")[0].1,
            "1638"
        );
        let updates = api.updates.lock().expect("правки");
        assert_eq!(
            updates.last().and_then(|patch| patch.description.clone()),
            Some("Текст".to_owned())
        );
        let comments = api.comments_updated.lock().expect("комментарии");
        assert_eq!(comments[0].1, "Смотрите:");
    }

    #[test]
    fn remove_attachment_reports_missing_one() {
        let (toolbox, _, _) = toolbox(FakeApi::default(), false);
        let error = toolbox
            .remove_attachment(&RemoveAttachmentArgs {
                key: "ARCHGAN-142".into(),
                attachment: "att-1".into(),
            })
            .expect_err("вложения нет");
        assert!(error.message.contains("нет вложения"));
    }

    #[test]
    fn replace_attachment_updates_references_and_deletes_old() {
        let old = file_attachment("1638", "old.txt");
        let reference =
            ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
        let api = Arc::new(FakeApi {
            issue: Some(Issue {
                description: format!("До\n\n{reference}"),
                ..issue()
            }),
            attachments: vec![old],
            comments: vec![Comment {
                id: "1791".into(),
                text: format!("Файл: {reference}"),
                author: None,
                created_at: None,
            }],
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("new.txt", b"new");

        let outcome = toolbox
            .replace_attachment(&ReplaceAttachmentArgs {
                key: "ARCHGAN-142".into(),
                attachment: "att-1638".into(),
                file: path.display().to_string(),
            })
            .expect("вложение заменено");

        assert!(outcome.text.contains("заменено"));
        let updates = api.updates.lock().expect("правки");
        let description = updates
            .last()
            .and_then(|patch| patch.description.as_deref())
            .expect("описание обновлено");
        assert!(description.contains("attachments/1?"), "{description}");
        assert!(!description.contains("1638"), "{description}");
        assert_eq!(
            api.attachments_removed.lock().expect("удаления")[0].1,
            "1638"
        );
    }

    #[test]
    fn replace_attachment_keeps_old_when_comment_cannot_be_edited() {
        let old = file_attachment("1638", "old.txt");
        let reference =
            ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
        let api = Arc::new(FakeApi {
            issue: Some(Issue {
                description: format!("До\n\n{reference}"),
                ..issue()
            }),
            attachments: vec![old],
            comments: vec![Comment {
                id: "1791".into(),
                text: format!("Файл: {reference}"),
                author: None,
                created_at: None,
            }],
            comment_update_fail: Some("1791".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("new.txt", b"new");

        let error = toolbox
            .replace_attachment(&ReplaceAttachmentArgs {
                key: "ARCHGAN-142".into(),
                attachment: "1638".into(),
                file: path.display().to_string(),
            })
            .expect_err("комментарий не правится");

        assert!(error.message.contains("ссылки обновлены не все"));
        assert!(error.message.contains("Новый файл att-1 остался"));
        assert!(error.message.contains("старое вложение att-1638 оставлено"));
        // Описание уже ссылается на новый файл, поэтому его не удаляем.
        assert!(api.attachments_removed.lock().expect("удаления").is_empty());
    }

    #[test]
    fn replace_attachment_removes_new_file_when_nothing_was_updated() {
        let old = file_attachment("1638", "old.txt");
        let reference =
            ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
        let api = Arc::new(FakeApi {
            issue: Some(Issue {
                description: format!("До\n\n{reference}"),
                ..issue()
            }),
            attachments: vec![old],
            description_update_fail: true,
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let path = temp_file("new.txt", b"new");

        let error = toolbox
            .replace_attachment(&ReplaceAttachmentArgs {
                key: "ARCHGAN-142".into(),
                attachment: "1638".into(),
                file: path.display().to_string(),
            })
            .expect_err("описание не сохранилось");

        assert!(error.message.contains("Новый файл удалён"));
        // Удалён только новый файл; старое вложение осталось на месте.
        let removed = api.attachments_removed.lock().expect("удаления");
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].1, "1");
    }

    #[test]
    fn comment_keeps_good_files_and_reports_failed_ones() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            upload_fail_name: Some("bad.txt".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let good = temp_file("good.txt", b"ok");
        let bad = temp_file("bad.txt", b"no");

        let outcome = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: Some("Смотрите".into()),
                files: Some(vec![good.display().to_string(), bad.display().to_string()]),
            })
            .expect("комментарий создан с удачным файлом");

        assert!(outcome.text.contains("файлов: 1"));
        assert!(outcome.text.contains("Не загрузились (1)"));
        assert!(outcome.text.contains("«bad.txt»"));
        assert!(outcome.text.contains("Трекер отклонил файл"));

        let added = api.comments_added.lock().expect("комментарии");
        assert_eq!(added.len(), 1);
        assert!(added[0].contains(":file[good.txt]"));
        assert!(!added[0].contains("bad.txt"));
    }

    #[test]
    fn comment_without_text_fails_when_no_file_uploaded() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            upload_fail_name: Some("bad.txt".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let bad = temp_file("bad.txt", b"no");

        let error = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: None,
                files: Some(vec![bad.display().to_string()]),
            })
            .expect_err("комментировать нечем");

        assert!(error.message.contains("ни один файл не загрузился"));
        assert!(error.message.contains("«bad.txt»"));
        assert!(api.comments_added.lock().expect("комментарии").is_empty());
    }

    #[test]
    fn comment_rolls_back_upload_when_tracker_rejects_it() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            add_comment_fail: true,
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let good = temp_file("good.txt", b"ok");

        let error = toolbox
            .comment(&CommentArgs {
                key: "ARCHGAN-142".into(),
                text: Some("Смотрите".into()),
                files: Some(vec![good.display().to_string()]),
            })
            .expect_err("Трекер не принял комментарий");

        assert!(error.message.contains("комментарий не принят"));
        assert!(error.message.contains("Уже загруженные файлы удалены"));
        assert_eq!(api.attachments_removed.lock().expect("удаления")[0].1, "1");
    }

    #[test]
    fn create_task_reports_failed_files_but_keeps_task() {
        let api = Arc::new(FakeApi {
            upload_fail_name: Some("bad.txt".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let good = temp_file("good.txt", b"ok");
        let bad = temp_file("bad.txt", b"no");

        let mut args = create_args();
        args.files = Some(vec![good.display().to_string(), bad.display().to_string()]);

        let outcome = toolbox
            .create_task(&args)
            .expect("задача создана, несмотря на сбой одного файла");

        assert!(outcome.text.contains("задача создана"));
        assert!(outcome.text.contains("Файлов: 1"));
        assert!(outcome.text.contains("Не загрузились (1)"));
        assert_eq!(api.created.lock().expect("созданные").len(), 1);
    }

    #[test]
    fn attach_reports_failed_files_but_keeps_good_ones() {
        let api = Arc::new(FakeApi {
            issue: Some(issue()),
            upload_fail_name: Some("bad.txt".into()),
            ..FakeApi::default()
        });
        let (toolbox, _, _) = shared_toolbox(Arc::clone(&api), false);
        let good = temp_file("good.txt", b"ok");
        let bad = temp_file("bad.txt", b"no");

        let outcome = toolbox
            .attach(&AttachArgs {
                key: "ARCHGAN-142".into(),
                files: vec![good.display().to_string(), bad.display().to_string()],
                comment_id: None,
            })
            .expect("удачный файл приложен");

        assert!(outcome.text.contains("файлов загружено: 1"));
        assert!(outcome.text.contains("Не загрузились (1)"));
        let updates = api.updates.lock().expect("правки");
        let description = updates
            .last()
            .and_then(|patch| patch.description.as_deref())
            .expect("описание обновлено");
        assert!(description.contains(":file[good.txt]"), "{description}");
        assert!(!description.contains("bad.txt"), "{description}");
    }

    #[test]
    fn file_over_limit_reports_size_and_limit() {
        let size = MAX_FILE_BYTES + 1;
        let path = sparse_file("big.zip", size);

        let error = read_files(&[path.display().to_string()])
            .map(|_| ())
            .expect_err("файл слишком велик");

        assert!(error.message.contains("big.zip"));
        assert!(
            error.message.contains(&format!("{size} Б")),
            "{}",
            error.message
        );
        assert!(error.message.contains("50.0 МБ"), "{}", error.message);
    }

    #[test]
    fn comment_text_is_optional_in_schema() {
        let schema = serde_json::to_value(schemars::schema_for!(CommentArgs)).expect("схема");
        let required = schema
            .get("required")
            .and_then(|value| value.as_array())
            .expect("required есть");

        assert!(required.iter().any(|value| value == "key"));
        assert!(!required.iter().any(|value| value == "text"));
    }

    #[test]
    fn comment_args_accept_missing_text() {
        let args: CommentArgs =
            serde_json::from_str(r#"{"key":"ARCHGAN-142","files":[]}"#).expect("без text");
        assert!(args.text.is_none());
    }

    #[test]
    fn mime_is_detected_by_extension() {
        assert_eq!(mime_for("PHOTO.PNG"), "image/png");
        assert_eq!(mime_for("report.pdf"), "application/pdf");
        assert_eq!(mime_for("archive.unknown"), "application/octet-stream");
    }

    #[test]
    fn reference_escapes_brackets_in_name() {
        let attachment = Attachment {
            id: "7".into(),
            name: "a[b].txt".into(),
            mime_type: "text/plain".into(),
            size: 1,
            content_url: "https://example/7".into(),
            thumbnail_url: None,
            width: None,
            height: None,
        };

        let reference = attachment_reference(&attachment);
        assert!(reference.starts_with(":file[a_b_.txt]"));
    }
}
