//! Упоминания пользователей в тексте: `@login`.
//!
//! Трекер считает упоминанием собачку, перед которой стоит не буква и не
//! цифра. Внутри адреса почты (`user@example.ru`) это не упоминание, а логин
//! может содержать точку, дефис и подчёркивание.

use std::ops::Range;

/// Диапазоны `@login` в тексте — вместе с собакой.
pub fn ranges(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut chars = text.char_indices().peekable();

    while let Some((index, character)) = chars.next() {
        if character != '@' {
            continue;
        }
        if index > 0 {
            let previous = text[..index].chars().next_back().unwrap_or(' ');
            if previous.is_alphanumeric() || matches!(previous, '@' | '.') {
                continue;
            }
        }

        let mut end = index + 1;
        let mut has_login = false;
        while let Some(&(at, character)) = chars.peek() {
            if is_login_char(character) {
                end = at + character.len_utf8();
                has_login = true;
                chars.next();
            } else {
                break;
            }
        }
        if has_login {
            found.push(index..end);
        }
    }

    found
}

/// Логины из упоминаний, без собаки.
pub fn logins(text: &str) -> Vec<String> {
    ranges(text)
        .into_iter()
        .map(|range| text[range].trim_start_matches('@').to_owned())
        .collect()
}

fn is_login_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '.' | '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_mentions_with_punctuation_around() {
        let text = "Привет, @e.smirnov! И @ivan-ii смотри";
        assert_eq!(logins(text), ["e.smirnov", "ivan-ii"]);
        assert_eq!(ranges(text).len(), 2);
    }

    #[test]
    fn email_is_not_a_mention() {
        assert!(logins("пишите на user@example.ru").is_empty());
    }

    #[test]
    fn dog_without_login_is_not_a_mention() {
        assert!(logins("@ привет").is_empty());
        assert!(logins("собака @").is_empty());
    }

    #[test]
    fn mention_at_the_start_is_found() {
        assert_eq!(logins("@admin запусти"), ["admin"]);
    }
}
