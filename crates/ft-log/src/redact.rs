//! Маскирование секретов перед записью в журнал.
//!
//! Журнал выгружают в файл и пересылают в переписке, поэтому токен не должен
//! попадать в него ни из адреса запроса, ни из заголовка авторизации.
//! Подписанные ссылки S3 живут сутки и тоже считаются секретом: их параметры
//! подписи маскируются.

/// Чем заменяется значение.
const MASK: &str = "***";

/// Имена параметров, значение которых писать нельзя.
///
/// Сравнение идёт по нижнему регистру и только с начала имени: `access_token`
/// не должен совпасть с `token` внутри себя, поэтому перед именем обязательна
/// граница слова.
const SECRET_KEYS: [&str; 13] = [
    "token",
    "access_token",
    "refresh_token",
    "signature",
    "x-amz-signature",
    "x-amz-credential",
    "x-amz-security-token",
    "sessionid",
    "api_key",
    "apikey",
    "password",
    "токен",
    "пароль",
];

/// Схемы авторизации: секрет идёт сразу за схемой.
const AUTH_SCHEMES: [&str; 3] = ["bearer ", "oauth ", "basic "];

/// Заменяет значения секретных параметров на `***`.
pub fn redact(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    let mut index = 0;

    while index < text.len() {
        let secret = value_start_after_key(&lower, text, index)
            .or_else(|| value_start_after_scheme(&lower, text, index));

        match secret {
            Some(start) => {
                result.push_str(&text[copied..start]);
                result.push_str(MASK);
                copied = value_end(text, start);
                index = copied;
            }
            None => {
                let step = text[index..].chars().next().map_or(1, char::len_utf8);
                index += step;
            }
        }
    }

    result.push_str(&text[copied..]);
    result
}

/// Начало значения, если в позиции `index` стоит `ключ=значение`.
fn value_start_after_key(lower: &str, text: &str, index: usize) -> Option<usize> {
    if !at_word_start(text, index) {
        return None;
    }

    let tail = lower.get(index..)?;
    let key = SECRET_KEYS.iter().find(|key| tail.starts_with(**key))?;
    let mut cursor = index + key.len();

    // Пробелы вокруг `=` встречаются в заголовках: `token = abc`.
    while text[cursor..].starts_with(' ') {
        cursor += 1;
    }
    if !text[cursor..].starts_with('=') {
        return None;
    }
    cursor += 1;
    while text[cursor..].starts_with(' ') {
        cursor += 1;
    }

    Some(cursor)
}

/// Начало значения, если в позиции `index` стоит схема авторизации.
fn value_start_after_scheme(lower: &str, text: &str, index: usize) -> Option<usize> {
    if !at_word_start(text, index) {
        return None;
    }

    let tail = lower.get(index..)?;
    let scheme = AUTH_SCHEMES
        .iter()
        .find(|scheme| tail.starts_with(**scheme))?;
    Some(index + scheme.len())
}

/// Позиция стоит в начале слова: перед ней нет буквы, цифры или подчёркивания.
fn at_word_start(text: &str, index: usize) -> bool {
    match text[..index].chars().next_back() {
        None => true,
        Some(previous) => !previous.is_alphanumeric() && previous != '_',
    }
}

/// Где заканчивается значение секрета.
fn value_end(text: &str, start: usize) -> usize {
    for (offset, character) in text[start..].char_indices() {
        let ends = character.is_whitespace()
            || matches!(character, '&' | ';' | ',' | '"' | '\'' | ')' | ']' | '}');
        if ends {
            return start + offset;
        }
    }

    text.len()
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn masks_token_in_query() {
        let text = "GET https://api.tracker.yandex.ru/v3/issues?token=ya29.secret&page=2";
        let masked = redact(text);

        assert!(!masked.contains("ya29.secret"), "{masked}");
        assert!(masked.contains("token=***"), "{masked}");
        assert!(masked.contains("page=2"), "остальные параметры нужны");
    }

    #[test]
    fn masks_access_token_without_touching_token_inside() {
        let masked = redact("?access_token=abc123&token=def456");
        assert!(masked.contains("access_token=***"), "{masked}");
        assert!(masked.contains("&token=***"), "{masked}");
        assert!(!masked.contains("abc123"));
        assert!(!masked.contains("def456"));
    }

    #[test]
    fn masks_signed_s3_parameters() {
        let text = "GET https://storage.yandexcloud.net/obj?sig=1&X-Amz-Signature=ff00&X-Amz-Credential=AKIA%2F2026&X-Amz-Date=20261210";
        let masked = redact(text);

        assert!(!masked.contains("X-Amz-Signature=ff00"), "{masked}");
        assert!(!masked.contains("AKIA"), "{masked}");
        assert!(masked.contains("X-Amz-Date=20261210"), "дата не секрет");
    }

    #[test]
    fn masks_authorization_header() {
        let masked = redact("Authorization: Bearer ya29.header-token");
        assert!(!masked.contains("ya29.header-token"), "{masked}");
        assert!(masked.contains("Bearer ***"), "{masked}");
    }

    #[test]
    fn masks_header_with_spaces_around_equals() {
        let masked = redact("token = secret-value ");
        assert!(!masked.contains("secret-value"), "{masked}");
        assert!(masked.contains("token = ***"), "{masked}");
    }

    #[test]
    fn plain_text_is_untouched() {
        let text = "Не удалось сохранить настройки: нет доступа к каталогу";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn word_without_equals_is_untouched() {
        let text = "токен не сохранён, token without value";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn masks_cyrillic_value() {
        let masked = redact("пароль=секретное-слово конец");
        assert!(!masked.contains("секретное-слово"), "{masked}");
        assert!(masked.contains("пароль=***"), "{masked}");
    }

    #[test]
    fn keeps_text_after_masked_value() {
        let masked = redact("token=abc, затем обычный текст");
        assert_eq!(masked, "token=***, затем обычный текст");
    }
}
