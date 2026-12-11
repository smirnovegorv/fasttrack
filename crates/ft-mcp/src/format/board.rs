//! Доска и список задач: колонки, страницы, total.

use ft_core::Issue;

use super::helpers::{assignee_suffix, clip_plain, updated_suffix};
use super::MAX_SUMMARY;
use crate::link::BoardView;

pub fn board(view: &BoardView, read_only: bool) -> String {
    let board = &view.board;
    let mut text = format!("Доска «{}» (id {})\n", board.name, board.id);

    if view.loaded == 0 && !view.has_more {
        text.push_str("Задачи ещё не загружены в интерфейсе.\n");
    } else if view.has_more {
        text.push_str(&format!(
            "В интерфейсе загружено {} задач, в Трекере есть ещё.\n",
            view.loaded
        ));
    } else {
        text.push_str(&format!("В интерфейсе загружено {} задач.\n", view.loaded));
    }

    if board.columns.is_empty() {
        text.push_str("\nУ доски нет колонок.\n");
    } else {
        text.push_str("\nКолонки (move принимает имя или id):\n");
        for (position, column) in board.columns.iter().enumerate() {
            let statuses = column
                .statuses
                .iter()
                .map(|status| format!("{} ({})", status.display, status.key))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!(
                "{}. {} [id {}] — {statuses}\n",
                position + 1,
                column.name,
                column.id
            ));
        }
    }

    if read_only {
        text.push_str(
            "\nMCP работает только на чтение: правка задач выключена в настройках FastTracker.\n",
        );
    }
    text
}

/// Список задач доски.
///
/// `total` — общее число совпадений из `X-Total-Count`. Без него наличие
/// следующей страницы приходится угадывать по заполненности текущей.
pub fn tasks(
    view: &BoardView,
    issues: &[Issue],
    page: u32,
    limit: u32,
    column: Option<&str>,
    total: Option<usize>,
) -> String {
    let shown = issues.len();
    let has_more = match total {
        Some(total) => page as usize * (limit as usize) < total,
        None => shown as u32 >= limit,
    };

    let mut text = match column {
        Some(column) => {
            let total_note = total
                .map(|total| format!(" (всего по запросу: {total})"))
                .unwrap_or_default();
            format!(
                "Доска «{}», колонка «{column}»: страница {page}, в колонке {shown}{total_note}\n",
                view.board.name
            )
        }
        None => {
            let total_note = total
                .map(|total| format!(" из {total}"))
                .unwrap_or_default();
            format!(
                "Доска «{}»: страница {page}, показано {shown}{total_note}\n",
                view.board.name
            )
        }
    };

    if issues.is_empty() {
        text.push_str(
            "\nНичего не найдено. Если фильтр по колонке задан, попробуйте другую страницу \
             или уберите фильтр.\n",
        );
        if has_more {
            text.push_str(&format!("\nДальше: page={}\n", page + 1));
        }
        return text;
    }

    for issue in issues {
        text.push_str(&format!(
            "{}  [{}]  {}{}{}\n",
            issue.key,
            issue.status.display,
            clip_plain(&issue.summary, MAX_SUMMARY),
            assignee_suffix(issue),
            updated_suffix(issue)
        ));
    }

    if has_more {
        text.push_str(&format!("\nДальше: page={}\n", page + 1));
    } else if total.is_some() {
        text.push_str("\nЭто все совпадения.\n");
    }
    text
}
