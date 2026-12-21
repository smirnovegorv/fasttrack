use super::helpers::*;
use super::*;
use crate::api::IssuesQuery;
use crate::link::testing::FakeLink;
use crate::link::BoardView;
use ft_api::{AttachmentUpload, Credentials, IssuePage, IssuePatch, NewIssue};
use ft_core::{
    Attachment, Board, BoardColumn, Comment, EntityRef, Issue, IssueKey, Link, LinkDirection,
    Transition, User,
};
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
        comment_id: None,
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
    issues_total: Option<usize>,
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
    fn issues(&self, _query: &IssuesQuery) -> Result<IssuePage, String> {
        Ok(IssuePage {
            issues: self.issues.clone(),
            total: self.issues_total,
        })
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
            comment_id: None,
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
            long_id: None,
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
            long_id: None,
            text: text.to_owned(),
            author: None,
            created_at: None,
        })
    }

    fn add_link(&self, key: &IssueKey, relationship: &str, target: &str) -> Result<Link, String> {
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
            target_status: None,
            target_status_category: None,
            target_assignee: None,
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
            long_id: None,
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
            comment_id: None,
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
                screen_id: None,
            },
            Transition {
                id: "close".into(),
                display: "Закрыть".into(),
                to_status_key: "closed".into(),
                to_status_display: "Закрыт".into(),
                screen_id: None,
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
            screen_id: None,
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
            target_status: None,
            target_status_category: None,
            target_assignee: None,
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
            target_status: None,
            target_status_category: None,
            target_assignee: None,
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
        target_status: None,
        target_status_category: None,
        target_assignee: None,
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
            long_id: None,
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
            long_id: None,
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
            long_id: None,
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
            long_id: None,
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
    let reference = ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
    let api = Arc::new(FakeApi {
        issue: Some(Issue {
            description: format!("До\n\n{reference}"),
            ..issue()
        }),
        attachments: vec![old],
        comments: vec![Comment {
            id: "1791".into(),
            long_id: None,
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
    let reference = ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
    let api = Arc::new(FakeApi {
        issue: Some(Issue {
            description: format!("До\n\n{reference}"),
            ..issue()
        }),
        attachments: vec![old],
        comments: vec![Comment {
            id: "1791".into(),
            long_id: None,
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
    let reference = ":file[old.txt](/ajax/v2/attachments/1638?inline=true){type=\"text/plain\"}";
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
        comment_id: None,
    };

    let reference = attachment_reference(&attachment);
    assert!(reference.starts_with(":file[a_b_.txt]"));
}
