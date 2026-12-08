//! Кеш открытых задач: повторный клик показывает текст сразу.
//!
//! Кеш не заменяет сеть: любое открытие задачи всё равно проверяет свежую
//! версию в фоне, потому что задачу могут править другие люди. Кеш нужен
//! только для того, чтобы текст появился в тот же кадр.

use std::collections::{HashMap, VecDeque};

use ft_core::{Attachment, Comment, Issue, IssueKey};

/// Задача вместе с тем, что к ней уже подгружено.
#[derive(Clone, Debug)]
pub struct CachedIssue {
    pub issue: Issue,
    /// Комментарии и вложения. `None` — их ещё не загружали: предзагрузка
    /// тянет только текст задачи, чтобы не тратить запросы зря.
    pub extras: Option<(Vec<Comment>, Vec<Attachment>)>,
}

impl CachedIssue {
    pub fn text_only(issue: Issue) -> Self {
        Self {
            issue,
            extras: None,
        }
    }

    pub fn full(issue: Issue, comments: Vec<Comment>, attachments: Vec<Attachment>) -> Self {
        Self {
            issue,
            extras: Some((comments, attachments)),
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

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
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
    use ft_core::{EntityRef, User};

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
    fn clear_removes_everything() {
        let mut cache = IssueCache::new(4);
        cache.put(key("A-1"), CachedIssue::text_only(issue("A-1")));
        cache.clear();

        assert_eq!(cache.len(), 0);
        assert!(!cache.contains(&key("A-1")));
    }

    #[test]
    fn prefetched_entry_has_no_extras() {
        let entry = CachedIssue::text_only(issue("A-1"));
        assert!(entry.extras.is_none());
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
