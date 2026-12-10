//! Инструменты MCP и правила, которые они соблюдают.
//!
//! Здесь нет ни HTTP, ни окна: всё сводится к [`Api`] и [`AppLink`], поэтому
//! поведение проверяется тестами без сети и без интерфейса.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Local};
use ft_api::IssuePatch;
use ft_core::{Attachment, Board, EntityRef, IssueKey, Transition, User};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::api::{Api, IssuesQuery};
use crate::format::{self, TaskView};
use crate::link::{AppLink, Change};
use crate::scan;

/// Больше этой стороны картинку не отдаём: скриншот 4K иначе съедает
/// контекст целиком.
const MAX_IMAGE_SIDE: u32 = 1600;
/// Картинки крупнее этого размера пережимаем, даже если сторона меньше.
const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024;
/// Сколько символов текстового файла отдаём.
const MAX_FILE_CHARS: usize = 128_000;
/// Сколько записей журнала храним для окна.
const LOG_CAPACITY: usize = 50;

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
    /// Текст комментария в разметке YFM.
    pub text: String,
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
                let (login, display) = resolve_user(&self.api.users()?, assignee)?;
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
        if changed.is_empty() {
            return Err(ToolError::new(
                "нечего менять: передайте хотя бы одно из полей summary, description, \
                 assignee, priority, issue_type, deadline",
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
             Исполнитель: {} · Приоритет: {} · Тип: {} · Срок: {}",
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
                .unwrap_or_else(|| "—".to_owned())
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

    fn comment_impl(&self, args: &CommentArgs) -> Result<ToolOutcome, ToolError> {
        self.require_write()?;
        let key = parse_key(&args.key)?;
        let text = args.text.trim();
        if text.is_empty() {
            return Err(ToolError::new("комментарий не может быть пустым"));
        }
        if text.chars().count() > 10_000 {
            return Err(ToolError::new(
                "комментарий длиннее 10 000 символов: сократите текст",
            ));
        }

        let comment = self.api.add_comment(&key, text)?;
        self.link.changed(Change {
            key: key.clone(),
            action: "комментарий".to_owned(),
        });

        Ok(ToolOutcome::text(format!(
            "{key}: комментарий добавлен (id {})",
            comment.id
        )))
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
        file: Vec<u8>,
        updates: Mutex<Vec<IssuePatch>>,
        comments_added: Mutex<Vec<String>>,
        transitions_run: Mutex<Vec<String>>,
        downloads: AtomicUsize,
    }

    impl Api for FakeApi {
        fn issues(&self, _query: &IssuesQuery) -> Result<Vec<Issue>, String> {
            Ok(self.issues.clone())
        }

        fn issue(&self, _key: &IssueKey) -> Result<Issue, String> {
            self.issue.clone().ok_or_else(|| "нет задачи".to_owned())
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

        fn priorities(&self) -> Result<Vec<EntityRef>, String> {
            Ok(self.priorities.clone())
        }

        fn issue_types(&self) -> Result<Vec<EntityRef>, String> {
            Ok(self.issue_types.clone())
        }

        fn update(&self, _key: &IssueKey, patch: &IssuePatch) -> Result<Issue, String> {
            self.updates
                .lock()
                .expect("патчи не отравлены")
                .push(patch.clone());
            let mut issue = self.issue.clone().ok_or_else(|| "нет задачи".to_owned())?;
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
            issue.updated_at = Some(Local::now().fixed_offset());
            Ok(issue)
        }

        fn add_comment(&self, _key: &IssueKey, text: &str) -> Result<Comment, String> {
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

        fn execute_transition(&self, _key: &IssueKey, transition_id: &str) -> Result<(), String> {
            self.transitions_run
                .lock()
                .expect("переходы не отравлены")
                .push(transition_id.to_owned());
            Ok(())
        }
    }

    fn toolbox(api: FakeApi, read_only: bool) -> (Toolbox, std::sync::Arc<FakeLink>, Arc<Shared>) {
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
            Arc::new(api),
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
                text: "привет".into(),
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
                text: "   ".into(),
            })
            .expect_err("пустой комментарий");
        assert!(error.message.contains("пустым"));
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
}
