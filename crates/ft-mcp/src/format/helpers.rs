//! Общие куски текста: размеры, даты, обрезка.

use chrono::{DateTime, FixedOffset};
use ft_core::{Attachment, Issue};

pub(crate) fn assignee_suffix(issue: &Issue) -> String {
    issue
        .assignee
        .as_ref()
        .map(|user| format!("  · {}", user.display))
        .unwrap_or_default()
}

pub(crate) fn updated_suffix(issue: &Issue) -> String {
    issue
        .updated_at
        .map(|updated| format!("  · изм. {}", date(Some(updated))))
        .unwrap_or_default()
}

pub(crate) fn date(value: Option<DateTime<FixedOffset>>) -> String {
    value
        .map(|value| value.format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_else(|| "—".to_owned())
}

pub(crate) fn dimensions(attachment: &Attachment) -> String {
    attachment
        .dimensions()
        .map(|(width, height)| format!("  {width}×{height}"))
        .unwrap_or_default()
}

/// Размер файла так, как его читает человек: «509 КБ», «1.2 МБ».
pub fn human_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;

    if bytes < KB {
        format!("{bytes} Б")
    } else if bytes < MB {
        format!("{} КБ", bytes / KB)
    } else {
        format!("{:.1} МБ", bytes as f64 / MB as f64)
    }
}

/// Обрезает строку по границе символа, сохраняя пометку об обрезке.
pub(crate) fn clip_block(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_owned();
    }

    let mut clipped: String = text.chars().take(limit).collect();
    clipped.push_str(&format!(
        "\n… (обрезано: показано {limit} из {total} символов)"
    ));
    clipped
}

/// Короткая строка без перевода строк: для списков.
pub(crate) fn clip_plain(text: &str, limit: usize) -> String {
    let text = text.replace(['\n', '\r'], " ");
    let total = text.chars().count();
    if total <= limit {
        return text;
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}
