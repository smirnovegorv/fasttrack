//! Доска задач: колонки и распределение задач по ним.

use crate::{EntityRef, Issue};

/// Доска Трекера.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Board {
    pub id: u64,
    pub name: String,
    pub columns: Vec<BoardColumn>,
    pub use_ranking: bool,
}

/// Колонка доски.
///
/// В Трекере колонка — это группа статусов, а не один статус: например, в
/// колонку «В работе» могут входить и «В работе», и «Заблокировано».
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardColumn {
    pub id: String,
    pub name: String,
    pub statuses: Vec<EntityRef>,
}

impl Board {
    pub fn column(&self, column_id: &str) -> Option<&BoardColumn> {
        self.columns.iter().find(|column| column.id == column_id)
    }

    /// Колонка, в которую попадает задача с указанным статусом.
    pub fn column_of_status(&self, status_key: &str) -> Option<&BoardColumn> {
        self.columns.iter().find(|column| {
            column
                .statuses
                .iter()
                .any(|status| status.key == status_key)
        })
    }

    /// В какой статус перевести задачу, чтобы она оказалась в этой колонке.
    ///
    /// Возвращает `None`, если задача уже в этой колонке (переводить некуда)
    /// или если такой колонки нет. Для колонки с несколькими статусами берём
    /// первый — он же самый левый в настройках доски.
    pub fn target_status_for_column(
        &self,
        column_id: &str,
        current_status_key: &str,
    ) -> Option<&EntityRef> {
        let column = self.column(column_id)?;
        if column
            .statuses
            .iter()
            .any(|status| status.key == current_status_key)
        {
            return None;
        }
        column.statuses.first()
    }

    /// Оставляет только задачи, которые показываются на этой доске.
    ///
    /// Нужно как страховка: запрос в Трекер можно написать как угодно, а доска
    /// не должна показывать чужие задачи. Принадлежность берётся из самой
    /// задачи — `boards` в ответе API.
    pub fn keep_members(&self, issues: Vec<Issue>) -> Vec<Issue> {
        issues
            .into_iter()
            .filter(|issue| issue.is_on_board(self.id))
            .collect()
    }

    /// Раскладывает задачи по колонкам, сохраняя порядок колонок и задач.
    ///
    /// Задачи со статусом, которого нет ни в одной колонке, попадают в
    /// `ungrouped`: их нельзя терять молча, иначе задача «исчезнет» с доски.
    pub fn group<'a>(&'a self, issues: &'a [Issue]) -> BoardGrouping<'a> {
        let mut columns: Vec<ColumnGroup<'a>> = self
            .columns
            .iter()
            .map(|column| ColumnGroup {
                column,
                issues: Vec::new(),
            })
            .collect();

        let mut ungrouped = Vec::new();
        for issue in issues {
            match self
                .columns
                .iter()
                .position(|column| column.statuses.iter().any(|s| s.key == issue.status.key))
            {
                Some(index) => columns[index].issues.push(issue),
                None => ungrouped.push(issue),
            }
        }

        BoardGrouping { columns, ungrouped }
    }
}

/// Результат раскладки задач по доске.
#[derive(Debug)]
pub struct BoardGrouping<'a> {
    pub columns: Vec<ColumnGroup<'a>>,
    pub ungrouped: Vec<&'a Issue>,
}

/// Задачи одной колонки.
#[derive(Debug)]
pub struct ColumnGroup<'a> {
    pub column: &'a BoardColumn,
    pub issues: Vec<&'a Issue>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IssueKey;

    fn status(id: &str, key: &str) -> EntityRef {
        EntityRef::new(id, key, key)
    }

    fn board() -> Board {
        Board {
            id: 63,
            name: "Backend".into(),
            use_ranking: false,
            columns: vec![
                BoardColumn {
                    id: "1".into(),
                    name: "Открыто".into(),
                    statuses: vec![status("1", "open")],
                },
                BoardColumn {
                    id: "2".into(),
                    name: "В работе".into(),
                    statuses: vec![status("3", "inProgress"), status("35", "blocked")],
                },
                BoardColumn {
                    id: "3".into(),
                    name: "Готово".into(),
                    statuses: vec![status("4", "closed")],
                },
                BoardColumn {
                    id: "4".into(),
                    name: "Пустая".into(),
                    statuses: vec![],
                },
            ],
        }
    }

    fn issue(key: &str, status_key: &str) -> Issue {
        Issue {
            key: IssueKey::parse(key).unwrap(),
            summary: key.into(),
            description: String::new(),
            status: status("0", status_key),
            priority: None,
            issue_type: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![63],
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
    fn finds_column_by_id() {
        assert_eq!(
            board().column("2").map(|c| c.name.as_str()),
            Some("В работе")
        );
        assert!(board().column("99").is_none());
    }

    #[test]
    fn finds_column_by_any_of_its_statuses() {
        let board = board();
        assert_eq!(
            board.column_of_status("inProgress").map(|c| c.id.as_str()),
            Some("2")
        );
        assert_eq!(
            board.column_of_status("blocked").map(|c| c.id.as_str()),
            Some("2")
        );
        assert!(board.column_of_status("unknown").is_none());
    }

    #[test]
    fn no_target_status_when_issue_already_in_column() {
        // «blocked» уже во второй колонке — переводить не надо.
        assert!(board().target_status_for_column("2", "blocked").is_none());
    }

    #[test]
    fn target_status_is_first_status_of_column() {
        let board = board();
        let target = board
            .target_status_for_column("2", "open")
            .expect("переход должен найтись");
        assert_eq!(target.key, "inProgress");
    }

    #[test]
    fn no_target_status_for_unknown_or_empty_column() {
        assert!(board().target_status_for_column("99", "open").is_none());
        assert!(board().target_status_for_column("4", "open").is_none());
    }

    #[test]
    fn group_keeps_column_order_and_issue_order() {
        let issues = vec![
            issue("BACKEND-1", "open"),
            issue("BACKEND-2", "inProgress"),
            issue("BACKEND-3", "open"),
            issue("BACKEND-4", "closed"),
            issue("BACKEND-5", "blocked"),
        ];
        let board = board();
        let grouped = board.group(&issues);

        assert_eq!(grouped.columns.len(), 4);
        assert_eq!(
            grouped.columns[0]
                .issues
                .iter()
                .map(|i| i.key.to_string())
                .collect::<Vec<_>>(),
            vec!["BACKEND-1", "BACKEND-3"]
        );
        assert_eq!(
            grouped.columns[1]
                .issues
                .iter()
                .map(|i| i.key.to_string())
                .collect::<Vec<_>>(),
            vec!["BACKEND-2", "BACKEND-5"]
        );
        assert_eq!(grouped.columns[2].issues.len(), 1);
        assert!(grouped.columns[3].issues.is_empty());
        assert!(grouped.ungrouped.is_empty());
    }

    #[test]
    fn group_keeps_issues_with_unknown_status_visible() {
        let issues = vec![issue("BACKEND-1", "open"), issue("BACKEND-2", "нетТакого")];
        let board = board();
        let grouped = board.group(&issues);

        assert_eq!(grouped.ungrouped.len(), 1);
        assert_eq!(grouped.ungrouped[0].key.as_str(), "BACKEND-2");
    }

    #[test]
    fn keeps_only_issues_of_this_board() {
        let issues = vec![
            issue("BACKEND-1", "open"),
            {
                let mut foreign = issue("APARTMENTS-341", "inProgress");
                foreign.board_ids = vec![8];
                foreign
            },
            {
                let mut nowhere = issue("TEAM-1", "open");
                nowhere.board_ids = Vec::new();
                nowhere
            },
        ];

        let board = board();
        let kept = board.keep_members(issues);

        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].key.as_str(), "BACKEND-1");
    }
}
