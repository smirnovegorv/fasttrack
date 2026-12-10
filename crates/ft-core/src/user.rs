//! Пользователь Трекера.

/// Сотрудник из ответов API.
///
/// Поля необязательные, потому что разные ответы отдают разный набор:
/// у автора комментария может не быть `login`, у исполнителя в задаче — почты.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub login: Option<String>,
    pub display: String,
    pub email: Option<String>,
    /// Адрес настоящей аватарки. `None` — рисуем инициалы.
    pub avatar_url: Option<String>,
}

impl User {
    pub fn new(id: impl Into<String>, display: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            login: None,
            display: display.into(),
            email: None,
            avatar_url: None,
        }
    }

    /// Инициалы для кружка-аватара: «Егор Смирнов» → «ЕС».
    ///
    /// Берём по первой букве первых двух слов. Если имя состоит из одного
    /// слова, вернётся одна буква; если слов нет — пустая строка.
    pub fn initials(&self) -> String {
        self.display
            .split_whitespace()
            .filter_map(|word| word.chars().next())
            .take(2)
            .flat_map(char::to_uppercase)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_two_words() {
        assert_eq!(User::new("1", "Егор Смирнов").initials(), "ЕС");
    }

    #[test]
    fn initials_handle_single_word() {
        assert_eq!(User::new("1", "Админ").initials(), "А");
    }

    #[test]
    fn initials_handle_empty_display() {
        assert_eq!(User::new("1", "").initials(), "");
    }

    #[test]
    fn initials_skip_extra_spaces() {
        assert_eq!(User::new("1", "  Анна   Ковалёва ").initials(), "АК");
    }
}
