//! Очередь задач и допустимые в ней типы.

use crate::EntityRef;

/// Очередь Трекера.
///
/// Состав типов задач у очереди свой: тип, доступный в организации, может
/// быть запрещён в конкретной очереди. Поэтому список типов хранится рядом
/// с очередью, а не только в общем справочнике организации.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queue {
    pub id: String,
    pub key: String,
    pub display: String,
    /// Типы, которые очередь принимает. API отдаёт их с `expand=types`.
    pub issue_types: Vec<EntityRef>,
}

impl Queue {
    pub fn new(
        id: impl Into<String>,
        key: impl Into<String>,
        display: impl Into<String>,
        issue_types: Vec<EntityRef>,
    ) -> Self {
        Self {
            id: id.into(),
            key: key.into(),
            display: display.into(),
            issue_types,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_allowed_issue_types() {
        let queue = Queue::new(
            "9",
            "ARCHGAN",
            "Генератор",
            vec![EntityRef::new("2", "task", "Задача")],
        );

        assert_eq!(queue.key, "ARCHGAN");
        assert_eq!(queue.issue_types.len(), 1);
        assert_eq!(queue.issue_types[0].key, "task");
    }
}
