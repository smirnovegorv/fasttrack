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

    let mut result = text.to_owned();
    // Правки идут справа налево, чтобы позиции ещё не обработанных ссылок
    // не сдвигались. Чистим только шов на месте удалённой ссылки: остальной
    // текст, включая значимые пробелы и пустые строки, остаётся как был.
    for (start, end) in spans.into_iter().rev() {
        let line_start = result[..start].rfind('\n').map_or(0, |at| at + 1);
        let line_end = result[end..].find('\n').map_or(result.len(), |at| end + at);
        let standalone =
            result[line_start..start].trim().is_empty() && result[end..line_end].trim().is_empty();

        let (delete_start, delete_end) = if standalone {
            if line_end < result.len() {
                // Ссылка занимала всю строку — убираем её вместе с переводом
                // строки. Соседние пустые строки подчистит collapse_gap.
                (line_start, line_end + 1)
            } else {
                (line_start, line_end)
            }
        } else {
            (start, end)
        };

        result.replace_range(delete_start..delete_end, "");
        if standalone {
            collapse_gap(&mut result, delete_start);
        } else {
            clean_inline_seam(&mut result, delete_start);
        }
    }

    (result, removed)
}

/// Оставляет на месте удалённой отдельной строки не больше одной пустой.
fn collapse_gap(text: &mut String, seam: usize) {
    let bytes = text.as_bytes();
    let mut left = seam;
    while left > 0 && matches!(bytes[left - 1], b'\n' | b'\r') {
        left -= 1;
    }
    let mut right = seam;
    while right < bytes.len() && matches!(bytes[right], b'\n' | b'\r') {
        right += 1;
    }
    if left == right {
        return;
    }

    let replacement = if left == 0 || right == text.len() {
        String::new()
    } else {
        let mut kept = String::new();
        let run = &text[left..right];
        let bytes = run.as_bytes();
        let mut at = 0;
        let mut lines = 0;
        while at < bytes.len() && lines < 2 {
            if bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n') {
                kept.push_str("\r\n");
                at += 2;
            } else {
                kept.push(bytes[at] as char);
                at += 1;
            }
            lines += 1;
        }
        kept
    };
    text.replace_range(left..right, &replacement);
}

/// Чистит пробелы вокруг ссылки, удалённой из середины строки.
fn clean_inline_seam(text: &mut String, seam: usize) {
    let left_trimmed = text[..seam].trim_end_matches([' ', '\t']).len();
    let right_trimmed = text.len() - text[seam..].trim_start_matches([' ', '\t']).len();
    let at_line_start = left_trimmed == 0 || text[..left_trimmed].ends_with(['\n', '\r']);
    let at_line_end =
        right_trimmed == text.len() || text[right_trimmed..].starts_with(['\n', '\r']);

    if at_line_start || at_line_end {
        // Ссылка была в начале или в конце строки: пробелы, отделявшие её,
        // после удаления стали бы висячими.
        text.replace_range(left_trimmed..right_trimmed, "");
    } else if left_trimmed < seam && right_trimmed > seam {
        // Ссылка стояла между словами с пробелами с обеих сторон: из двух
        // разделителей оставляем один.
        text.remove(seam);
    }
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
    fn removing_a_reference_does_not_reformat_the_rest_of_the_text() {
        let text = format!(
            "жёсткий перенос  \n\n{FILE}\n\n\
             Код с отступами   \n\n\n\n```\n\
             строка внутри блока   \n\n\n\n\
             ```\n\nКонец"
        );
        let (result, removed) = remove(&text, "2938");

        assert_eq!(removed, 1);
        assert_eq!(
            result,
            "жёсткий перенос  \n\n\
             Код с отступами   \n\n\n\n```\n\
             строка внутри блока   \n\n\n\n\
             ```\n\nКонец",
            "меняется только строка с вложением и пустая строка на её месте"
        );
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
