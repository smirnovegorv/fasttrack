//! Диагностический запуск: читает настоящую доску и печатает сводку.
//!
//! Нужен, чтобы проверить связку «токен → организация → доска → задачи»
//! до появления интерфейса. Только чтение.

use std::error::Error;

use ft_api::{Credentials, IssueQuery, OrgKind, Organization, Token, TrackerClient, UreqTransport};
use ft_core::{Board, Issue};

use crate::args::SmokeArgs;

/// Имя переменной окружения с токеном.
pub const TOKEN_ENV: &str = "FASTTRACKER_TOKEN";

/// Поля задачи, которые нужны доске. Проекция уменьшает ответ в разы.
const BOARD_FIELDS: [&str; 8] = [
    "key",
    "summary",
    "status",
    "assignee",
    "parent",
    "priority",
    "boards",
    "sfDecoration",
];

pub fn run(args: &SmokeArgs) -> Result<(), Box<dyn Error>> {
    let token = std::env::var(TOKEN_ENV)
        .map_err(|_| format!("не задана переменная окружения {TOKEN_ENV}"))?;

    let organization = match args.kind {
        OrgKind::Cloud => Organization::cloud(&args.org),
        OrgKind::Yandex360 => Organization::yandex360(&args.org),
    };

    let client = TrackerClient::new(
        UreqTransport::new(),
        Credentials::new(Token::new(token), organization),
    );

    let me = client.myself()?;
    println!("Пользователь: {}", me.display);
    match client.my_avatar_url() {
        Ok(Some(_)) => println!("Аватарка: есть"),
        Ok(None) => println!("Аватарка: нет"),
        Err(error) => println!("Аватарка: не получена ({error})"),
    }

    let columns = client.board_columns(args.board)?;
    let name = client
        .boards()?
        .into_iter()
        .find(|board| board.id == args.board)
        .map_or_else(|| "без названия".to_owned(), |board| board.name);

    println!(
        "Доска: «{name}» ({}), колонок {}",
        args.board,
        columns.len()
    );

    let board = Board {
        id: args.board,
        name,
        columns,
        use_ranking: false,
    };

    let query = args.query.as_deref().unwrap_or("Assignee: me()");
    let issues = client.search(
        &IssueQuery::new(query)
            .per_page(100)
            .fields(BOARD_FIELDS)
            .expand(["sfDecoration"]),
    )?;

    println!("\nЗапрос: {query}");
    println!("Найдено задач: {}", issues.len());

    // На доске показываются только её задачи: принадлежность лежит в самой
    // задаче, поэтому лишние отбрасываются.
    let on_board = board.keep_members(issues);
    println!("Из них на доске: {}", on_board.len());
    report(&board, &on_board);

    Ok(())
}

/// Печатает задачи по колонкам доски.
fn report(board: &Board, issues: &[Issue]) {
    let grouped = board.group(issues);

    for column in &grouped.columns {
        println!("  {:30} {}", column.column.name, column.issues.len());
        for issue in &column.issues {
            println!(
                "      {}  {}{}",
                issue.key,
                issue.summary,
                cover_mark(issue)
            );
            if let Some(parent) = &issue.parent {
                println!("          родитель: {}  {}", parent.key, parent.display);
            }
        }
    }

    if !grouped.ungrouped.is_empty() {
        println!("  {:30} {}", "вне колонок", grouped.ungrouped.len());
        for issue in &grouped.ungrouped {
            println!(
                "      {}  {}  (статус {}){}",
                issue.key,
                issue.summary,
                issue.status.key,
                cover_mark(issue)
            );
        }
    }
}

/// Пометка о том, что у карточки есть загружаемая обложка.
fn cover_mark(issue: &Issue) -> &'static str {
    match &issue.cover {
        Some(cover) if cover.is_loadable() => "  · обложка",
        Some(_) => "  · обложка без адреса",
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_core::{BoardColumn, EntityRef, IssueKey};

    fn status(key: &str) -> EntityRef {
        EntityRef::new(key, key, key)
    }

    fn board() -> Board {
        Board {
            id: 5,
            name: "Тест".into(),
            use_ranking: false,
            columns: vec![
                BoardColumn {
                    id: "1".into(),
                    name: "Открыто".into(),
                    statuses: vec![status("open")],
                },
                BoardColumn {
                    id: "2".into(),
                    name: "В работе".into(),
                    statuses: vec![status("inProgress")],
                },
            ],
        }
    }

    fn issue(key: &str, status_key: &str, board_ids: Vec<u64>) -> Issue {
        Issue {
            key: IssueKey::parse(key).expect("ключ"),
            summary: "задача".into(),
            description: String::new(),
            status: status(status_key),
            priority: None,
            issue_type: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids,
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
    fn groups_issues_by_column() {
        let issues = vec![
            issue("A-1", "open", vec![5]),
            issue("A-2", "open", vec![5]),
            issue("A-3", "inProgress", vec![5]),
        ];
        let board = board();
        let grouped = board.group(&issues);

        assert_eq!(grouped.columns[0].issues.len(), 2);
        assert_eq!(grouped.columns[1].issues.len(), 1);
        assert!(grouped.ungrouped.is_empty());
    }

    #[test]
    fn keeps_unknown_statuses_out_of_columns() {
        let issues = vec![issue("A-1", "нетТакого", vec![5])];
        let board = board();
        let grouped = board.group(&issues);

        assert!(grouped
            .columns
            .iter()
            .all(|column| column.issues.is_empty()));
        assert_eq!(grouped.ungrouped.len(), 1);
    }
}
