//! Кеш открытых задач: повторный клик показывает текст сразу.
//!
//! Кеш не заменяет сеть: любое открытие задачи всё равно проверяет свежую
//! версию в фоне, потому что задачу могут править другие люди. Кеш нужен
//! только для того, чтобы текст появился в тот же кадр.

use std::collections::{HashMap, VecDeque};

use ft_core::{Attachment, Comment, HistoryEntry, Issue, IssueKey};

/// Задача вместе с тем, что к ней уже подгружено.
#[derive(Clone, Debug)]
pub struct CachedIssue {
    pub issue: Issue,
    /// Комментарии и вложения. `None` — их ещё не загружали: предзагрузка
    /// тянет только текст задачи, чтобы не тратить запросы зря.
    pub extras: Option<(Vec<Comment>, Vec<Attachment>)>,
    /// Загруженная история изменений. Живёт отдельно от комментариев:
    /// ошибка одного запроса не должна стирать другой.
    pub history: Option<Vec<HistoryEntry>>,
}

impl CachedIssue {
    pub fn text_only(issue: Issue) -> Self {
        Self {
            issue,
            extras: None,
            history: None,
        }
    }

    pub fn full(issue: Issue, comments: Vec<Comment>, attachments: Vec<Attachment>) -> Self {
        Self {
            issue,
            extras: Some((comments, attachments)),
            history: None,
        }
    }
}

/// Кеш задач с вытеснением давно не использованных.
pub struct IssueCache {
    entries: HashMap<IssueKey, CachedIssue>,
    /// Ключи в порядке давности обращения: первый — самый давний.
    order: VecDeque<IssueKey>,
    capacity: usize,
}

impl std::fmt::Debug for IssueCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssueCache")
            .field("len", &self.entries.len())
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl IssueCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            capacity,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn contains(&self, key: &IssueKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Отдаёт задачу и отмечает её как недавно использованную.
    pub fn get(&mut self, key: &IssueKey) -> Option<&CachedIssue> {
        if !self.entries.contains_key(key) {
            return None;
        }
        self.touch(key);
        self.entries.get(key)
    }

    pub fn put(&mut self, key: IssueKey, entry: CachedIssue) {
        if self.capacity == 0 {
            return;
        }

        if self.entries.insert(key.clone(), entry).is_none() {
            self.order.push_back(key);
        } else {
            self.touch(&key);
        }

        while self.entries.len() > self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
    }

    /// Кладёт свежий текст задачи, сохраняя уже загруженные комментарии
    /// и вложения: предзагрузка и фоновое обновление не должны их затирать.
    pub fn put_text(&mut self, issue: Issue) {
        let key = issue.key.clone();
        let extras = self
            .entries
            .get(&key)
            .and_then(|entry| entry.extras.clone());
        let history = self
            .entries
            .get(&key)
            .and_then(|entry| entry.history.clone());

        let mut entry = match extras {
            Some((comments, attachments)) => CachedIssue::full(issue, comments, attachments),
            None => CachedIssue::text_only(issue),
        };
        entry.history = history;
        self.put(key, entry);
    }

    /// Дополняет уже открытую задачу комментариями и вложениями.
    ///
    /// `false` — задачи в кеше нет: например, пользователь успел закрыть её
    /// или открыть другую. Тогда и класть некуда.
    pub fn set_extras(
        &mut self,
        key: &IssueKey,
        comments: Vec<Comment>,
        attachments: Vec<Attachment>,
    ) -> bool {
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };

        entry.extras = Some((comments, attachments));
        self.touch(key);
        true
    }

    /// Сохраняет загруженную историю задачи.
    ///
    /// `false` — задачи в кеше уже нет: пользователь успел её закрыть или
    /// открыть другую.
    pub fn set_history(&mut self, key: &IssueKey, history: Vec<HistoryEntry>) -> bool {
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        entry.history = Some(history);
        self.touch(key);
        true
    }

    fn touch(&mut self, key: &IssueKey) {
        if let Some(position) = self.order.iter().position(|known| known == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_core::{EntityRef, HistoryChange, HistoryKind, User};

    fn key(text: &str) -> IssueKey {
        IssueKey::parse(text).expect("ключ корректен")
    }

    fn issue(text: &str) -> Issue {
        Issue {
            key: key(text),
            summary: format!("Задача {text}"),
            description: "Описание".to_owned(),
            status: EntityRef::new("1", "open", "Открыт"),
            issue_type: None,
            priority: None,
            queue: None,
            assignee: None,
            created_at: None,
            updated_at: None,
            board_ids: vec![5],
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
    fn stores_and_returns_issue() {
        let mut cache = IssueCache::new(4);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));

        let found = cache.get(&key("A-1")).expect("задача в кеше");
        assert_eq!(found.issue.summary, "Задача A-1");
        assert!(found.extras.is_none());
    }

    #[test]
    fn missing_issue_gives_none() {
        let mut cache = IssueCache::new(4);
        assert!(cache.get(&key("A-9")).is_none());
        assert!(!cache.contains(&key("A-9")));
    }

    #[test]
    fn drops_the_least_recently_used() {
        let mut cache = IssueCache::new(2);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));
        cache.put(key("A-2"), CachedIssue::text_only(issue("A-2")));

        // Обращение к первой делает вторую самой давней.
        cache.get(&key("A-1")).expect("задача в кеше");
        cache.put(key("A-3"), CachedIssue::text_only(issue("A-3")));

        assert!(cache.contains(&key("A-1")));
        assert!(!cache.contains(&key("A-2")), "вытесняется самая давняя");
        assert!(cache.contains(&key("A-3")));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn repeated_put_updates_in_place() {
        let mut cache = IssueCache::new(4);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));
        cache.put(
            key("A-1"),
            CachedIssue::full(issue("A-1"), Vec::new(), Vec::new()),
        );

        assert_eq!(cache.len(), 1);
        assert!(cache
            .get(&key("A-1"))
            .expect("задача в кеше")
            .extras
            .is_some());
    }

    #[test]
    fn zero_capacity_keeps_nothing() {
        let mut cache = IssueCache::new(0);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn text_update_keeps_loaded_extras() {
        let mut cache = IssueCache::new(4);
        cache.put(
            key("A-1"),
            CachedIssue::full(issue("A-1"), Vec::new(), Vec::new()),
        );

        let mut fresh = issue("A-1");
        fresh.summary = "Новый заголовок".to_owned();
        cache.put_text(fresh);

        let found = cache.get(&key("A-1")).expect("задача в кеше");
        assert_eq!(found.issue.summary, "Новый заголовок");
        assert!(
            found.extras.is_some(),
            "фоновое обновление текста не затирает комментарии"
        );
    }

    #[test]
    fn extras_are_attached_to_a_known_issue() {
        let mut cache = IssueCache::new(4);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));

        assert!(cache.set_extras(&key("A-1"), Vec::new(), Vec::new()));
        assert!(cache
            .get(&key("A-1"))
            .expect("задача в кеше")
            .extras
            .is_some());
    }

    #[test]
    fn extras_for_unknown_issue_are_not_stored() {
        let mut cache = IssueCache::new(4);
        assert!(!cache.set_extras(&key("A-1"), Vec::new(), Vec::new()));
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn prefetched_entry_has_no_extras() {
        let entry = CachedIssue::text_only(issue("A-1"));
        assert!(entry.extras.is_none());
    }

    fn history() -> Vec<HistoryEntry> {
        vec![HistoryEntry {
            id: "event-1".to_owned(),
            author: None,
            at: None,
            kind: HistoryKind::Updated,
            changes: vec![HistoryChange {
                title: "Статус".to_owned(),
                before: Some("Новый".to_owned()),
                after: Some("В работе".to_owned()),
                removed: false,
            }],
        }]
    }

    #[test]
    fn history_is_stored_and_preserved_by_text_updates_and_extras() {
        let mut cache = IssueCache::new(4);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));

        assert!(cache.set_history(&key("A-1"), history()));
        assert_eq!(
            cache
                .get(&key("A-1"))
                .and_then(|entry| entry.history.as_ref())
                .map(Vec::len),
            Some(1)
        );

        cache.put_text(issue("A-1"));
        assert!(cache.set_extras(&key("A-1"), Vec::new(), Vec::new()));
        let entry = cache.get(&key("A-1")).expect("задача в кеше");
        assert!(
            entry.history.is_some(),
            "свежий текст и комментарии не затирают историю"
        );
    }

    #[test]
    fn history_for_an_unknown_issue_is_not_stored() {
        let mut cache = IssueCache::new(4);
        assert!(!cache.set_history(&key("A-1"), history()));
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn assignee_and_status_survive_caching() {
        let mut cache = IssueCache::new(2);
        let mut stored = issue("A-1");
        stored.assignee = Some(User {
            id: "1".to_owned(),
            login: None,
            display: "Егор Смирнов".to_owned(),
            email: None,
            avatar_url: None,
        });

        cache.put(key("A-1"), CachedIssue::text_only(stored));
        let found = cache.get(&key("A-1")).expect("задача в кеше");
        assert_eq!(
            found
                .issue
                .assignee
                .as_ref()
                .map(|user| user.display.as_str()),
            Some("Егор Смирнов")
        );
    }
}
