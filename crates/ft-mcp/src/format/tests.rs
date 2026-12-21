use super::helpers::*;
use super::*;
use crate::link::BoardView;
use crate::scan;
use chrono::TimeZone;
use ft_core::{
    Attachment, Board, BoardColumn, Comment, EntityRef, Issue, IssueKey, Link, LinkType,
    Transition, User,
};

fn sample_board() -> Board {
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
                statuses: vec![
                    EntityRef::new("2", "inProgress", "В работе"),
                    EntityRef::new("3", "blocked", "Заблокирован"),
                ],
            },
        ],
        use_ranking: false,
    }
}

fn view() -> BoardView {
    BoardView {
        board: sample_board(),
        loaded: 12,
        has_more: true,
    }
}

fn issue() -> Issue {
    let mut issue = Issue {
        key: IssueKey::parse("ARCHGAN-142").expect("ключ корректен"),
        summary: "Падает экспорт отчёта в XLSX".into(),
        description: "Шаги воспроизведения".into(),
        status: EntityRef::new("2", "inProgress", "В работе"),
        priority: Some(EntityRef::new("3", "critical", "Критичный")),
        issue_type: Some(EntityRef::new("1", "bug", "Ошибка")),
        queue: Some(EntityRef::new("10", "ARCHGAN", "ARCHGAN")),
        assignee: Some(User {
            id: "1".into(),
            login: None,
            display: "Егор Смирнов".into(),
            email: None,
            avatar_url: None,
        }),
        created_at: Some(
            chrono::FixedOffset::east_opt(3 * 3600)
                .expect("пояс")
                .with_ymd_and_hms(2026, 12, 8, 12, 0, 0)
                .single()
                .expect("дата"),
        ),
        updated_at: Some(
            chrono::FixedOffset::east_opt(3 * 3600)
                .expect("пояс")
                .with_ymd_and_hms(2026, 12, 9, 14, 2, 5)
                .single()
                .expect("дата"),
        ),
        board_ids: vec![42],
        comments_count: 0,
        favorite: false,
        deadline: None,
        status_category: Some("inProgress".into()),
        status_start: None,
        parent: None,
        cover: None,
    };
    issue.comments_count = 0;
    issue
}

fn attachment() -> Attachment {
    Attachment {
        id: "1638".into(),
        name: "image.png".into(),
        mime_type: "image/png".into(),
        size: 509_423,
        content_url:
            "https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1638/image.png".into(),
        thumbnail_url: None,
        width: Some(747),
        height: Some(492),
        comment_id: None,
    }
}

#[test]
fn board_lists_columns_and_statuses() {
    let text = board(&view(), false);
    assert!(text.contains("Доска «Разработка» (id 42)"));
    assert!(text.contains("2. В работе [id 2] — В работе (inProgress), Заблокирован (blocked)"));
    assert!(text.contains("загружено 12 задач"));
}

#[test]
fn board_says_when_read_only() {
    assert!(board(&view(), true).contains("только на чтение"));
    assert!(!board(&view(), false).contains("только на чтение"));
}

#[test]
fn tasks_map_status_to_column() {
    let text = tasks(&view(), &[issue()], 1, 50, None, None);
    assert!(text.contains("ARCHGAN-142  [В работе]  Падает экспорт"));
    assert!(text.contains("Егор Смирнов"));
}

#[test]
fn tasks_print_total_and_next_page() {
    let text = tasks(&view(), &[issue()], 1, 50, None, Some(199));
    assert!(text.contains("показано 1 из 199"));
    assert!(text.contains("Дальше: page=2"));
}

#[test]
fn tasks_know_when_the_last_page_is_reached() {
    let issues = vec![issue(); 9];
    let text = tasks(&view(), &issues, 4, 50, None, Some(199));
    assert!(!text.contains("Дальше"));
    assert!(text.contains("Это все совпадения"));
    assert!(text.contains("показано 9 из 199"));
}

#[test]
fn tasks_count_column_matches_separately() {
    let text = tasks(&view(), &[issue()], 1, 50, Some("В работе"), Some(199));
    assert!(text.contains("колонка «В работе»"));
    assert!(text.contains("в колонке 1 (всего по запросу: 199)"));
}

#[test]
fn tasks_offer_next_page_only_when_full() {
    let full = vec![issue(); 2];
    assert!(tasks(&view(), &full, 1, 2, None, None).contains("page=2"));
    assert!(!tasks(&view(), &full, 1, 50, None, None).contains("page=2"));
}

#[test]
fn empty_list_explains_why() {
    let text = tasks(&view(), &[], 1, 50, Some("Готово"), Some(199));
    assert!(text.contains("колонка «Готово»"));
    assert!(text.contains("Ничего не найдено"));
    assert!(text.contains("Дальше: page=2"));
}

#[test]
fn task_shows_fields_transitions_and_attachments() {
    let issue = issue();
    let comments = vec![Comment {
        id: "1".into(),
        long_id: None,
        text: "Приложила скриншот".into(),
        author: None,
        created_at: None,
    }];
    let attachments = vec![attachment()];
    let transitions = vec![Transition {
        id: "review".into(),
        display: "На проверку".into(),
        to_status_key: "review".into(),
        to_status_display: "На проверке".into(),
        screen_id: None,
    }];
    let links = vec![Link {
        id: "5".into(),
        direction: ft_core::LinkDirection::Outward,
        link_type: "subtask".into(),
        label: "Подзадача".into(),
        target_key: IssueKey::parse("ARCHGAN-150").expect("ключ корректен"),
        target_summary: "Добавить колонку".into(),
        target_status: None,
        target_status_category: None,
        target_assignee: None,
    }];
    let images = scan::images(
        "![скрин](https://api.tracker.yandex.net/v3/issues/ARCHGAN-142/attachments/1638/image.png)",
        &comments,
    );

    let text = task(&TaskView {
        issue: &issue,
        board: Some(&sample_board()),
        comments: &comments,
        attachments: &attachments,
        transitions: &transitions,
        links: &links,
        images: &images,
        files: &[],
    });

    assert!(text.contains("Статус: В работе (inProgress) · Колонка: В работе"));
    assert!(text.contains("Переходы: На проверке (review)"));
    assert!(text.contains("Версия: 2026-12-09T14:02:05+03:00"));
    assert!(text.contains("att-1638  image.png  image/png  497 КБ  747×492  (картинка)"));
    assert!(text.contains("Подзадача: ARCHGAN-150 «Добавить колонку»"));
    assert!(text.contains("inline-1 — описание, «скрин»"));
    assert!(text.contains("image (reference=\"ARCHGAN-142/inline-1\")"));
}

#[test]
fn version_is_printed_for_optimistic_check() {
    // По этой строке update_text проверяет, что задачу не правили.
    let issue = issue();
    let text = task(&TaskView {
        issue: &issue,
        board: None,
        comments: &[],
        attachments: &[],
        transitions: &[],
        links: &[],
        images: &[],
        files: &[],
    });
    assert!(text.contains("Версия: 2026-12-09T14:02:05+03:00"));
}

#[test]
fn duplicate_transition_targets_are_printed_once() {
    // Трекер возвращает два перехода в один статус — агенту это одно и то же.
    let issue = issue();
    let transitions = vec![
        Transition {
            id: "closedMeta".into(),
            display: "Закрыть".into(),
            to_status_key: "closed".into(),
            to_status_display: "Закрыт".into(),
            screen_id: None,
        },
        Transition {
            id: "closed".into(),
            display: "Закрыть".into(),
            to_status_key: "closed".into(),
            to_status_display: "Закрыт".into(),
            screen_id: None,
        },
    ];
    let text = task(&TaskView {
        issue: &issue,
        board: None,
        comments: &[],
        attachments: &[],
        transitions: &transitions,
        links: &[],
        images: &[],
        files: &[],
    });
    assert_eq!(text.matches("Закрыт (closed)").count(), 1);
}

#[test]
fn deadline_is_visible_in_the_card() {
    // Срок меняется через update_task — его нужно видеть и при чтении.
    let mut issue = issue();
    issue.deadline = chrono::NaiveDate::from_ymd_opt(2026, 12, 31);
    let text = task(&TaskView {
        issue: &issue,
        board: None,
        comments: &[],
        attachments: &[],
        transitions: &[],
        links: &[],
        images: &[],
        files: &[],
    });
    assert!(text.contains("Срок: 31.12.2026"));
}

#[test]
fn long_text_is_clipped_with_a_note() {
    let text = clip_block(&"я".repeat(10), 4);
    assert!(text.contains("обрезано"));
    assert!(text.starts_with("яяяя"));
}

#[test]
fn me_shows_login_and_organization() {
    let user = User {
        id: "42".into(),
        login: Some("ivan.petrov".into()),
        display: "Иван Петров".into(),
        email: Some("ivan@example.com".into()),
        avatar_url: None,
    };
    let text = me(&user, Some("bpf0000000000000000"));
    assert!(text.contains("Вы — Иван Петров"));
    assert!(text.contains("Логин: ivan.petrov"));
    assert!(text.contains("Организация: bpf0000000000000000"));
    assert!(text.contains("«@me»"));
}

#[test]
fn me_without_login_explains_why_assignment_fails() {
    let user = User::new("42", "Иван Петров");
    let text = me(&user, None);
    assert!(text.contains("назначить задачу на себя нельзя"));
}

#[test]
fn dictionaries_list_every_requested_section() {
    let users = vec![
        User {
            id: "1".into(),
            login: Some("smirnov".into()),
            display: "Егор Смирнов".into(),
            email: Some("smirnov@example.com".into()),
            avatar_url: None,
        },
        User {
            id: "2".into(),
            login: Some("petrova".into()),
            display: "Анна Петрова".into(),
            email: None,
            avatar_url: None,
        },
    ];
    let priorities = vec![EntityRef::new("3", "critical", "Критичный")];
    let types = vec![EntityRef::new("1", "bug", "Ошибка")];
    let queues = vec![EntityRef::new("9", "ARCHGAN", "Генератор озеленения")];
    let links = vec![LinkType {
        key: "dependsOn".into(),
        inward: "Зависит от".into(),
        outward: "От неё зависит".into(),
    }];

    let text = dictionaries(&DictionaryView {
        users: Some(&users),
        priorities: Some(&priorities),
        issue_types: Some(&types),
        queues: Some(&queues),
        link_types: Some(&links),
        link_types_note: None,
        filter: None,
        limit: 50,
    });

    assert!(text.contains("Сотрудники (2):"));
    assert!(text.contains("- Егор Смирнов — smirnov, smirnov@example.com"));
    assert!(text.contains("Приоритеты (1):"));
    assert!(text.contains("- Критичный (critical)"));
    assert!(text.contains("Типы задач (1):"));
    assert!(text.contains("- Ошибка (bug)"));
    assert!(text.contains("Очереди (1):"));
    assert!(text.contains("- Генератор озеленения (ARCHGAN)"));
    assert!(text.contains("- dependsOn — «Зависит от» / «От неё зависит»"));
}

#[test]
fn dictionaries_filter_and_limit() {
    let users: Vec<User> = (1..=5)
        .map(|number| User::new(format!("{number}"), format!("Сотрудник {number}")))
        .collect();
    let text = dictionaries(&DictionaryView {
        users: Some(&users),
        priorities: None,
        issue_types: None,
        queues: None,
        link_types: None,
        link_types_note: None,
        filter: Some("Сотрудник 4"),
        limit: 1,
    });
    assert!(text.contains("Фильтр: «Сотрудник 4»"));
    assert!(text.contains("Сотрудники (1):"));
    assert!(text.contains("Сотрудник 4"));
    assert!(!text.contains("Сотрудник 3"));

    let limited = dictionaries(&DictionaryView {
        users: Some(&users),
        priorities: None,
        issue_types: None,
        queues: None,
        link_types: None,
        link_types_note: None,
        filter: None,
        limit: 2,
    });
    assert!(limited.contains("limit=2"));
}

#[test]
fn comment_header_carries_its_id() {
    // По id комментарий правится и к нему прикладываются файлы.
    let issue = issue();
    let comments = vec![Comment {
        id: "1791".into(),
        long_id: None,
        text: "Готово".into(),
        author: None,
        created_at: None,
    }];
    let text = task(&TaskView {
        issue: &issue,
        board: None,
        comments: &comments,
        attachments: &[],
        transitions: &[],
        links: &[],
        images: &[],
        files: &[],
    });
    assert!(text.contains("### [1] id 1791"));
}

#[test]
fn task_attachments_exclude_files_attached_to_comments() {
    let issue = issue();
    let mut comment_file = attachment();
    comment_file.id = "1639".into();
    comment_file.name = "comment.png".into();
    comment_file.comment_id = Some("6b24190a76b8c36be4acd5fe".into());
    let attachments = vec![attachment(), comment_file];

    let text = task(&TaskView {
        issue: &issue,
        board: None,
        comments: &[],
        attachments: &attachments,
        transitions: &[],
        links: &[],
        images: &[],
        files: &[],
    });

    assert!(text.contains("## Вложения (1)"));
    assert!(text.contains("att-1638"));
    assert!(!text.contains("att-1639"));
    assert!(!text.contains("comment.png"));
}

#[test]
fn sizes_are_human_readable() {
    assert_eq!(human_size(512), "512 Б");
    assert_eq!(human_size(509_423), "497 КБ");
    assert_eq!(human_size(3 * 1024 * 1024), "3.0 МБ");
}
