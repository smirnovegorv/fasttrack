//! История изменений задачи: кто, когда и что изменил.

use chrono::{DateTime, FixedOffset};

use crate::User;

/// Одно событие из журнала изменений задачи.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: String,
    pub author: Option<User>,
    pub at: Option<DateTime<FixedOffset>>,
    pub kind: HistoryKind,
    /// Понятные человеку изменения. Пустой список бывает у служебных событий,
    /// для которых достаточно самого действия.
    pub changes: Vec<HistoryChange>,
}

/// Действие, которое произошло с задачей.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryKind {
    Created,
    Updated,
    Workflow,
    Linked,
    LinkChanged,
    Unlinked,
    CommentAdded,
    CommentUpdated,
    CommentRemoved,
    AttachmentAdded,
    AttachmentRemoved,
    Moved,
    Cloned,
    WorklogAdded,
    WorklogUpdated,
    WorklogRemoved,
    CommentReactionAdded,
    CommentReactionRemoved,
    VoteAdded,
    VoteRemoved,
    RelatedResolutionChanged,
    /// Неизвестный этой версии тип события: показываем общую подпись, чтобы
    /// изменение всё равно не пропало из истории.
    Other(String),
}

impl HistoryKind {
    /// Переводит машинный тип события API в доменный вид.
    pub fn from_api(value: &str) -> Self {
        match value {
            "IssueCreated" => Self::Created,
            "IssueUpdated" => Self::Updated,
            "IssueWorkflow" => Self::Workflow,
            "IssueLinked" => Self::Linked,
            "IssueLinkChanged" => Self::LinkChanged,
            "IssueUnlinked" => Self::Unlinked,
            "IssueCommentAdded" => Self::CommentAdded,
            "IssueCommentUpdated" => Self::CommentUpdated,
            "IssueCommentRemoved" => Self::CommentRemoved,
            "IssueAttachmentAdded" => Self::AttachmentAdded,
            "IssueAttachmentRemoved" => Self::AttachmentRemoved,
            "IssueMoved" => Self::Moved,
            "IssueCloned" => Self::Cloned,
            "IssueWorklogAdded" => Self::WorklogAdded,
            "IssueWorklogUpdated" => Self::WorklogUpdated,
            "IssueWorklogRemoved" => Self::WorklogRemoved,
            "IssueCommentReactionAdded" => Self::CommentReactionAdded,
            "IssueCommentReactionRemoved" => Self::CommentReactionRemoved,
            "IssueVoteAdded" => Self::VoteAdded,
            "IssueVoteRemoved" => Self::VoteRemoved,
            "RelatedIssueResolutionChanged" => Self::RelatedResolutionChanged,
            other => Self::Other(other.to_owned()),
        }
    }

    /// Подпись действия для строки истории. Автор показывается отдельно,
    /// поэтому подпись начинается с глагола в прошедшем времени.
    pub fn label(&self) -> &str {
        match self {
            Self::Created => "задача создана",
            Self::Updated => "задача обновлена",
            Self::Workflow => "изменён статус",
            Self::Linked => "создана связь",
            Self::LinkChanged => "изменён тип связи",
            Self::Unlinked => "удалена связь",
            Self::CommentAdded => "добавлен комментарий",
            Self::CommentUpdated => "изменён комментарий",
            Self::CommentRemoved => "удалён комментарий",
            Self::AttachmentAdded => "добавлено вложение",
            Self::AttachmentRemoved => "удалено вложение",
            Self::Moved => "задача перемещена",
            Self::Cloned => "создана копия задачи",
            Self::WorklogAdded => "добавлена запись о времени",
            Self::WorklogUpdated => "изменена запись о времени",
            Self::WorklogRemoved => "удалена запись о времени",
            Self::CommentReactionAdded => "добавлена реакция на комментарий",
            Self::CommentReactionRemoved => "удалена реакция на комментарий",
            Self::VoteAdded => "добавлен голос за задачу",
            Self::VoteRemoved => "отозван голос за задачу",
            Self::RelatedResolutionChanged => "изменена резолюция связанной задачи",
            Self::Other(_) => "задача изменена",
        }
    }
}

/// Изменённое значение поля, связи, вложения или комментария.
///
/// `before` и `after` уже приведены к человекочитаемому виду слоем API.
/// `removed` отличает исчезнувшее значение (удалённую связь или комментарий),
/// которое в интерфейсе показывается зачёркнутым.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryChange {
    pub title: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub removed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_api_types_get_human_labels() {
        assert_eq!(
            HistoryKind::from_api("IssueCreated").label(),
            "задача создана"
        );
        assert_eq!(
            HistoryKind::from_api("IssueLinked").label(),
            "создана связь"
        );
        assert_eq!(
            HistoryKind::from_api("IssueUnlinked").label(),
            "удалена связь"
        );
        assert_eq!(
            HistoryKind::from_api("IssueWorkflow").label(),
            "изменён статус"
        );
    }

    #[test]
    fn unknown_api_type_does_not_break_history() {
        let kind = HistoryKind::from_api("IssueTeleported");
        assert_eq!(kind, HistoryKind::Other("IssueTeleported".into()));
        assert_eq!(kind.label(), "задача изменена");
    }
}
