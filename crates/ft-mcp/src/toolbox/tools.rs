//! Методы [`Toolbox`]: чтение, правка полей, связи и вложения.

use std::sync::PoisonError;

use ft_api::{AttachmentUpload, IssuePatch, NewIssue};
use ft_core::{Attachment, IssueKey};

use super::helpers::*;
use super::*;
use crate::api::IssuesQuery;
use crate::format::{self, DictionaryView, TaskView};
use crate::link::Change;
use crate::{refs, relationships, scan};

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
            let found = self.api.issues(&IssuesQuery {
                board_id: view.board.id,
                text: args.query.clone(),
                page,
                limit,
            })?;
            let total = found.total;

            let issues = match args.column.as_deref().map(str::trim) {
                Some(name) if !name.is_empty() => {
                    let column = find_column(&view.board, name)
                        .ok_or_else(|| ToolError::new(unknown_column(&view.board, name)))?;
                    let statuses: Vec<&str> = column
                        .statuses
                        .iter()
                        .map(|status| status.key.as_str())
                        .collect();
                    found
                        .issues
                        .into_iter()
                        .filter(|issue| statuses.contains(&issue.status.key.as_str()))
                        .collect()
                }
                _ => found.issues,
            };

            Ok(ToolOutcome::text(format::tasks(
                &view,
                &issues,
                page,
                limit,
                args.column.as_deref(),
                total,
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
                (Some(relationships::all()), None::<String>)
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

        let relationship = relationships::resolve(&args.relationship)?;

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
