//! Ссылка на справочную сущность Трекера: статус, приоритет, очередь, тип задачи.

/// Сущность из справочника Трекера.
///
/// Хранит и внутренний `id`, и `key` (машинное имя вроде `inProgress`), и
/// `display` — то, что видит человек. Ключ нужен для запросов, отображаемое
/// имя — для интерфейса.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EntityRef {
    pub id: String,
    pub key: String,
    pub display: String,
}

impl EntityRef {
    pub fn new(id: impl Into<String>, key: impl Into<String>, display: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            key: key.into(),
            display: display.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_all_three_identifiers() {
        let status = EntityRef::new("3", "inProgress", "В работе");
        assert_eq!(status.id, "3");
        assert_eq!(status.key, "inProgress");
        assert_eq!(status.display, "В работе");
    }
}
