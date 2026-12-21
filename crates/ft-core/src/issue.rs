//! Задача Трекера и связанные с ней сущности.

use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, FixedOffset};

use crate::{Attachment, Cover, DomainError, EntityRef, User};

/// Ключ задачи вида `BACKEND-1302`.
///
/// Отдельный тип, чтобы ключ нельзя было перепутать с произвольной строкой:
/// он проверяется при разборе ответа и при вводе от пользователя.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IssueKey(String);

impl IssueKey {
    /// Проверяет и создаёт ключ.
    ///
    /// Формат: очередь из букв, цифр и подчёркиваний, дефис, номер из цифр.
    pub fn parse(value: &str) -> Result<Self, DomainError> {
        let value = value.trim();
        if value.is_empty() {
            return Err(DomainError::EmptyIssueKey);
        }

        let malformed = || DomainError::MalformedIssueKey(value.to_owned());
        let (queue, number) = value.split_once('-').ok_or_else(malformed)?;

        let queue_ok =
            !queue.is_empty() && queue.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let number_ok = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());

        if queue_ok && number_ok {
            Ok(Self(value.to_owned()))
        } else {
            Err(malformed())
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Очередь, к которой относится задача: `ARCHGAN-12` → `ARCHGAN`.
    ///
    /// По очереди настраивается область разрешённой записи, поэтому разбор
    /// ключа живёт рядом с его проверкой.
    pub fn queue(&self) -> &str {
        self.0
            .split_once('-')
            .map_or(self.0.as_str(), |(queue, _)| queue)
    }
}

impl fmt::Display for IssueKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for IssueKey {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl AsRef<str> for IssueKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Задача в том виде, в каком её показывает интерфейс.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub key: IssueKey,
    pub summary: String,
    pub description: String,
    pub status: EntityRef,
    pub priority: Option<EntityRef>,
    pub issue_type: Option<EntityRef>,
    pub queue: Option<EntityRef>,
    pub assignee: Option<User>,
    /// Родительская задача, если она есть.
    ///
    /// Трекер отдаёт её отдельным полем `parent`, а не связью: на карточке
    /// она показывается полосой над заголовком.
    pub parent: Option<EntityRef>,
    pub created_at: Option<DateTime<FixedOffset>>,
    pub updated_at: Option<DateTime<FixedOffset>>,
    /// Доски, на которых показывается задача.
    pub board_ids: Vec<u64>,
    /// Количество комментариев: API отдаёт счётчик, а не тексты.
    pub comments_count: u32,
    pub favorite: bool,
    /// Срок выполнения, если задан.
    pub deadline: Option<chrono::NaiveDate>,
    /// Категория статуса: `new`, `inProgress`, `done`, `cancelled`.
    /// По ней карточка выбирает цвет.
    pub status_category: Option<String>,
    /// Когда задача попала в текущий статус.
    pub status_start: Option<DateTime<FixedOffset>>,
    /// Обложка карточки на доске, если её выбрали.
    pub cover: Option<Cover>,
}

impl Issue {
    /// Ссылка на задачу в веб-версии — её удобно отправить коллеге.
    pub fn web_url(&self) -> String {
        crate::issue_url(self.key.as_str())
    }

    /// Закрытая задача: работа по ней завершена.
    ///
    /// Смотрим на категорию статуса, а не на его ключ: «Закрыт» и «Решен»
    /// в Трекере — разные статусы одной категории `done`, и ключи у них
    /// зависят от очереди. Отменённые задачи (`cancelled`) закрытыми не
    /// считаются.
    pub fn is_closed(&self) -> bool {
        self.status_category.as_deref() == Some("done")
    }

    /// Показывается ли задача на указанной доске.
    ///
    /// Принадлежность доске лежит в самой задаче: отдельного запроса
    /// «задачи доски» в API нет.
    pub fn is_on_board(&self, board_id: u64) -> bool {
        self.board_ids.contains(&board_id)
    }
}

/// Комментарий к задаче.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    /// Длинный идентификатор комментария: на него ссылается поле `commentId`
    /// у вложений. В ответах API может отсутствовать.
    pub long_id: Option<String>,
    pub text: String,
    pub author: Option<User>,
    pub created_at: Option<DateTime<FixedOffset>>,
}

impl Comment {
    /// Принадлежит ли вложение этому комментарию.
    ///
    /// Трекер хранит у вложения `longId` комментария, но в разных ответах
    /// встречается и обычный номер, поэтому проверяем оба варианта.
    pub fn owns_attachment(&self, attachment: &Attachment) -> bool {
        let Some(owner) = attachment.comment_id.as_deref() else {
            return false;
        };
        owner == self.id || self.long_id.as_deref() == Some(owner)
    }
}

/// Доступный переход между статусами.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    /// Идентификатор перехода, который передаётся в API при выполнении.
    pub id: String,
    pub display: String,
    pub to_status_key: String,
    pub to_status_display: String,
    /// Экран перехода, если его настроили в рабочем процессе очереди.
    ///
    /// Сам экран с полями запрашивается отдельно: в ответе о переходах
    /// приходит только ссылка на него.
    pub screen_id: Option<String>,
}

/// Обязательное поле на экране перехода между статусами.
///
/// Трекер отдаёт экран как список элементов, у каждого из которых есть
/// признак `required`. В форму попадают только обязательные: без них
/// переход всё равно отклонится.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionField {
    /// Ключ поля в теле запроса выполнения перехода.
    pub key: String,
    /// Название, которое показывает Трекер.
    pub label: String,
    /// Как поле заполняется и в каком виде уходит на сервер.
    pub kind: TransitionFieldKind,
}

/// Вид значения обязательного поля перехода.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionFieldKind {
    /// Один пользователь: в запросе его идентификатор строкой.
    User,
    /// Несколько пользователей: в запросе массив идентификаторов.
    Users,
    /// Выбор из фиксированного списка значений, например стенда.
    Choice(Vec<String>),
    /// Строка, число или дата: вводится текстом и уходит строкой.
    Text,
}

/// Направление связи между задачами.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkDirection {
    Inward,
    Outward,
}

impl LinkDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inward => "inward",
            Self::Outward => "outward",
        }
    }
}

/// Связь задачи с другой задачей.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub direction: LinkDirection,
    /// Тип связи в терминах Трекера: `subtask`, `relates`, `depends` и т. п.
    pub link_type: String,
    /// Подпись для интерфейса: «Подзадача», «Родительская задача», «Связана с».
    pub label: String,
    pub target_key: IssueKey,
    pub target_summary: String,
    /// Статус связанной задачи: API отдаёт его в самой связи, но категорию
    /// для цвета и зачёркивания приходится уточнять по задаче.
    pub target_status: Option<EntityRef>,
    /// Категория статуса связанной задачи: `done` — закрыта.
    pub target_status_category: Option<String>,
    pub target_assignee: Option<User>,
}

impl Link {
    /// Закрыта ли связанная задача.
    ///
    /// Как и у задачи на доске, закрытой считается только категория `done`:
    /// отменённая задача закрытой не выглядит.
    pub fn is_closed(&self) -> bool {
        self.target_status_category.as_deref() == Some("done")
    }
}

/// Тип связи между задачами из справочника Трекера.
///
/// Ключ (`relates`, `dependsOn`, `subtask`…) передаётся в API при создании
/// связи, а `inward` и `outward` — это названия с двух сторон: одна и та же
/// связь выглядит по-разному для каждой из задач.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkType {
    pub key: String,
    /// Название со стороны этой задачи: «Зависит от».
    pub inward: String,
    /// Название со стороны второй задачи: «От неё зависит».
    pub outward: String,
}

impl LinkType {
    /// Подпись для интерфейса и ответа инструмента: сначала прямое название.
    pub fn title(&self) -> &str {
        let inward = self.inward.trim();
        if !inward.is_empty() {
            return inward;
        }
        let outward = self.outward.trim();
        if !outward.is_empty() {
            return outward;
        }
        &self.key
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_well_formed_key() {
        let key = IssueKey::parse("BACKEND-1302").expect("ключ должен разбираться");
        assert_eq!(key.as_str(), "BACKEND-1302");
        assert_eq!(key.to_string(), "BACKEND-1302");
    }

    #[test]
    fn trims_surrounding_spaces() {
        assert_eq!(IssueKey::parse("  QA-7  ").unwrap().as_str(), "QA-7");
    }

    #[test]
    fn extracts_queue_from_key() {
        let key = IssueKey::parse("ARCHGAN-42").expect("ключ корректен");
        assert_eq!(key.queue(), "ARCHGAN");
    }

    #[test]
    fn queue_keeps_underscores_and_digits() {
        let key = IssueKey::parse("TEAM_2-15").expect("ключ корректен");
        assert_eq!(key.queue(), "TEAM_2");
    }

    #[test]
    fn accepts_underscore_and_digits_in_queue() {
        assert!(IssueKey::parse("TEAM_2-15").is_ok());
    }

    #[test]
    fn rejects_empty_key() {
        assert_eq!(IssueKey::parse("   "), Err(DomainError::EmptyIssueKey));
    }

    #[test]
    fn rejects_key_without_dash() {
        assert!(matches!(
            IssueKey::parse("BACKEND1302"),
            Err(DomainError::MalformedIssueKey(_))
        ));
    }

    #[test]
    fn rejects_non_numeric_number() {
        assert!(matches!(
            IssueKey::parse("BACKEND-12a"),
            Err(DomainError::MalformedIssueKey(_))
        ));
    }

    #[test]
    fn rejects_empty_number() {
        assert!(matches!(
            IssueKey::parse("BACKEND-"),
            Err(DomainError::MalformedIssueKey(_))
        ));
    }

    #[test]
    fn rejects_empty_queue() {
        assert!(matches!(
            IssueKey::parse("-12"),
            Err(DomainError::MalformedIssueKey(_))
        ));
    }

    #[test]
    fn rejects_spaces_inside() {
        assert!(matches!(
            IssueKey::parse("BACK END-12"),
            Err(DomainError::MalformedIssueKey(_))
        ));
    }

    fn sample_issue() -> Issue {
        let at = FixedOffset::east_opt(3 * 3600)
            .unwrap()
            .with_ymd_and_hms(2026, 12, 8, 12, 0, 0)
            .unwrap();
        Issue {
            key: IssueKey::parse("BACKEND-1").unwrap(),
            summary: "Проверка".into(),
            description: String::new(),
            status: EntityRef::new("1", "open", "Открыто"),
            priority: None,
            issue_type: None,
            queue: None,
            assignee: None,
            parent: None,
            created_at: Some(at),
            updated_at: None,
            board_ids: vec![63],
            comments_count: 2,
            favorite: false,
            deadline: None,
            status_category: None,
            status_start: None,
            cover: None,
        }
    }

    #[test]
    fn link_type_title_falls_back_to_key() {
        let mut kind = LinkType {
            key: "relates".into(),
            inward: "  ".into(),
            outward: String::new(),
        };
        assert_eq!(kind.title(), "relates");

        kind.outward = "Связана с".into();
        assert_eq!(kind.title(), "Связана с");

        kind.inward = "Зависит от".into();
        assert_eq!(kind.title(), "Зависит от");
    }

    #[test]
    fn builds_web_url() {
        assert_eq!(
            sample_issue().web_url(),
            "https://tracker.yandex.ru/BACKEND-1"
        );
    }

    #[test]
    fn closed_means_done_category() {
        let mut issue = sample_issue();
        assert!(!issue.is_closed(), "открытая задача не закрыта");

        issue.status_category = Some("done".to_owned());
        assert!(issue.is_closed(), "«Закрыт» и «Решен» — категория done");

        issue.status_category = Some("cancelled".to_owned());
        assert!(!issue.is_closed(), "отменённая задача не закрыта");

        issue.status_category = None;
        assert!(!issue.is_closed());
    }

    #[test]
    fn linked_issue_is_closed_only_by_done_category() {
        let mut link = Link {
            id: "7".into(),
            direction: LinkDirection::Outward,
            link_type: "relates".into(),
            label: "Связана с".into(),
            target_key: IssueKey::parse("BACKEND-2").unwrap(),
            target_summary: "Вторая".into(),
            target_status: None,
            target_status_category: None,
            target_assignee: None,
        };

        assert!(!link.is_closed());
        link.target_status_category = Some("done".into());
        assert!(link.is_closed());
        link.target_status_category = Some("cancelled".into());
        assert!(!link.is_closed());
    }

    #[test]
    fn comment_owns_attachment_by_long_or_numeric_id() {
        let comment = Comment {
            id: "9819".into(),
            long_id: Some("6b24190a76b8c36be4acd5fe".into()),
            text: "Скриншот во вложении".into(),
            author: None,
            created_at: None,
        };
        let mut file = Attachment {
            id: "6976".into(),
            name: "image.png".into(),
            mime_type: "image/png".into(),
            size: 10,
            content_url: "https://example/attachments/6976".into(),
            thumbnail_url: None,
            width: None,
            height: None,
            comment_id: Some("6b24190a76b8c36be4acd5fe".into()),
        };

        assert!(
            comment.owns_attachment(&file),
            "сервер хранит у вложения longId комментария"
        );
        file.comment_id = Some("9819".into());
        assert!(comment.owns_attachment(&file), "обычный id тоже подходит");
        file.comment_id = Some("другой".into());
        assert!(!comment.owns_attachment(&file));
        file.comment_id = None;
        assert!(
            !comment.owns_attachment(&file),
            "вложение задачи не принадлежит комментарию"
        );
    }
}
