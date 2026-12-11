//! Ссылки на вложения в разметке YFM.
//!
//! Трекер пишет картинку как `![имя](адрес)`, а файл — как роль
//! `:file[имя](адрес){type="…"}`. Когда вложение удаляют или заменяют,
//! ссылки в описании и комментариях нужно поправить: иначе на их месте
//! останется битая картинка или подпись без файла.
//!
//! Разбор ручной: разметка простая, а регулярное выражение пришлось бы
//! тащить в зависимости ради одной операции.

/// Убирает из текста ссылки на вложение `id`.
///
/// Возвращает новый текст и число убранных ссылок.
pub fn remove(text: &str, id: &str) -> (String, usize) {
    let spans = spans(text, id);
    if spans.is_empty() {
        return (text.to_owned(), 0);
    }
    let removed = spans.len();

    let mut result = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, mut end) in spans {
        // Ссылка стояла посреди фразы: убираем один из двух пробелов,
        // иначе на её месте останется двойной.
        if text[..start].ends_with(' ') && text[end..].starts_with(' ') {
            end += 1;
        }
        result.push_str(&text[cursor..start]);
        cursor = end;
    }
    result.push_str(&text[cursor..]);

    (tidy(&result), removed)
}

/// Заменяет ссылки на вложение `id` готовой разметкой.
///
/// Возвращает новый текст и число заменённых ссылок.
pub fn replace(text: &str, id: &str, with: &str) -> (String, usize) {
    let spans = spans(text, id);
    if spans.is_empty() {
        return (text.to_owned(), 0);
    }
    let replaced = spans.len();

    let mut result = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in spans {
        result.push_str(&text[cursor..start]);
        result.push_str(with);
        cursor = end;
    }
    result.push_str(&text[cursor..]);

    (result, replaced)
}

/// Диапазоны разметки, которая ссылается на вложение `id`.
fn spans(text: &str, id: &str) -> Vec<(usize, usize)> {
    if id.is_empty() {
        return Vec::new();
    }

    let needle = format!("attachments/{id}");
    let mut spans = Vec::new();
    let mut from = 0;

    while let Some(found) = text[from..].find(&needle) {
        let at = from + found;
        let after = at + needle.len();

        // Номер вложения не должен быть началом более длинного номера:
        // `attachments/29` не совпадает с `attachments/2937`.
        if text[after..].starts_with(|character: char| character.is_ascii_digit()) {
            from = after;
            continue;
        }
        // Адрес вложения начинается после косой черты.
        if at > 0 && !text[..at].ends_with('/') {
            from = after;
            continue;
        }

        let Some(start) = markup_start(text, at) else {
            from = after;
            continue;
        };
        let Some(close) = text[after..].find(')') else {
            from = after;
            continue;
        };
        let mut end = after + close + 1;

        // У роли файла после адреса идёт блок с типом: `{type="text/plain"}`.
        if text[start..].starts_with(":file[") {
            if let Some(rest) = text[end..].strip_prefix('{') {
                if let Some(close) = rest.find('}') {
                    end += 1 + close + 1;
                }
            }
        }

        spans.push((start, end));
        from = end;
    }

    spans
}

/// Начало разметки ссылки, в которой стоит адрес с позиции `url_at`.
fn markup_start(text: &str, url_at: usize) -> Option<usize> {
    let open = text[..url_at].rfind("](")? + 1;
    let bracket = text[..open].rfind('[')?;

    let mut start = bracket;
    if start > 0 && text.as_bytes()[start - 1] == b'!' {
        start -= 1;
    } else if text[..start].ends_with(":file") {
        start -= ":file".len();
    }
    Some(start)
}

/// Приводит текст в порядок после удаления ссылки.
///
/// Убирает пробелы в конце строк и не оставляет больше одной пустой строки
/// подряд: ссылки обычно дописывались отдельными строками.
fn tidy(text: &str) -> String {
    let mut lines = Vec::new();
    let mut blank = 0;

    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        lines.push(line);
    }

    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    let first = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    lines.drain(..first);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "![снимок](/ajax/v2/attachments/2937?inline=true)";
    const FILE: &str = ":file[лог](/ajax/v2/attachments/2938?inline=true){type=\"text/plain\"}";

    #[test]
    fn removes_image_left_alone_on_line() {
        let text = format!("Шаги:\n\n{IMAGE}\n\nКонец");
        let (result, removed) = remove(&text, "2937");
        assert_eq!(removed, 1);
        assert_eq!(result, "Шаги:\n\nКонец");
    }

    #[test]
    fn removes_file_role_with_type_block() {
        let text = format!("Файлы:\n\n{FILE}\n");
        let (result, removed) = remove(&text, "2938");
        assert_eq!(removed, 1);
        assert_eq!(result, "Файлы:");
        assert!(!result.contains("type="), "блок типа тоже уходит");
    }

    #[test]
    fn removes_inline_reference_without_leaving_double_space() {
        let text = format!("до {IMAGE} после");
        let (result, removed) = remove(&text, "2937");
        assert_eq!(removed, 1);
        assert_eq!(result, "до после");
    }

    #[test]
    fn removes_absolute_api_url() {
        let text = "![x](https://api.tracker.yandex.net/v3/issues/A-1/attachments/42/a.png)";
        let (result, removed) = remove(text, "42");
        assert_eq!(removed, 1);
        assert!(result.is_empty(), "получилось: {result}");
    }

    #[test]
    fn removes_plain_markdown_link() {
        let text = "см. [лог](/ajax/v2/attachments/77?inline=true)";
        let (result, removed) = remove(text, "77");
        assert_eq!(removed, 1);
        assert_eq!(result, "см.");
    }

    #[test]
    fn does_not_touch_longer_attachment_id() {
        let text = "![x](/ajax/v2/attachments/29370?inline=true)";
        let (result, removed) = remove(text, "2937");
        assert_eq!(removed, 0);
        assert_eq!(result, text);
    }

    #[test]
    fn keeps_other_references() {
        let text = format!("{IMAGE}\n\n{FILE}");
        let (result, removed) = remove(&text, "2937");
        assert_eq!(removed, 1);
        assert_eq!(result, FILE);
    }

    #[test]
    fn removes_every_reference_to_the_same_file() {
        let text = format!("{FILE}\n\nещё раз {FILE}");
        let (result, removed) = remove(&text, "2938");
        assert_eq!(removed, 2);
        assert_eq!(result, "ещё раз");
    }

    #[test]
    fn replace_swaps_markup_and_keeps_surroundings() {
        let text = format!("до {IMAGE} после");
        let new = "![новый](/ajax/v2/attachments/5000?inline=true)";
        let (result, replaced) = replace(&text, "2937", new);
        assert_eq!(replaced, 1);
        assert_eq!(result, format!("до {new} после"));
    }

    #[test]
    fn missing_reference_changes_nothing() {
        let text = "просто текст";
        assert_eq!(remove(text, "1"), (text.to_owned(), 0));
        assert_eq!(replace(text, "1", "x"), (text.to_owned(), 0));
    }
}
