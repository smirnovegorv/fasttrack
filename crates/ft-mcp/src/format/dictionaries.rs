//! Кто я и справочники организации.

use ft_core::{EntityRef, LinkType, User};

pub fn me(user: &User, organization: Option<&str>) -> String {
    let mut text = format!("Вы — {}\n", user.display);
    match user.login.as_deref() {
        Some(login) => text.push_str(&format!("Логин: {login}\n")),
        None => text.push_str("Логин: не указан в профиле — назначить задачу на себя нельзя\n"),
    }
    if let Some(email) = user.email.as_deref() {
        text.push_str(&format!("Почта: {email}\n"));
    }
    if !user.id.is_empty() {
        text.push_str(&format!("ID: {}\n", user.id));
    }
    if let Some(organization) = organization {
        text.push_str(&format!("Организация: {organization}\n"));
    }
    text.push_str(
        "\nПодсказка: в assignee у update_task и create_task можно передать «@me» — \
         это вы.\n",
    );
    text
}

/// Всё, что нужно показать в справочниках.
///
/// `None` в поле значит «раздел не запрошен»: инструмент читает только те
/// справочники, о которых его попросили.
#[derive(Debug)]
pub struct DictionaryView<'a> {
    pub users: Option<&'a [User]>,
    pub priorities: Option<&'a [EntityRef]>,
    pub issue_types: Option<&'a [EntityRef]>,
    pub queues: Option<&'a [EntityRef]>,
    pub link_types: Option<&'a [LinkType]>,
    /// Почему показан запасной список типов связей.
    pub link_types_note: Option<&'a str>,
    pub filter: Option<&'a str>,
    pub limit: usize,
}

/// Справочники организации: сотрудники, приоритеты, типы задач, очереди,
/// типы связей.
pub fn dictionaries(view: &DictionaryView<'_>) -> String {
    let needle = view
        .filter
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase);
    let mut text = String::from("Справочники организации\n");
    if let Some(filter) = view.filter.map(str::trim).filter(|text| !text.is_empty()) {
        text.push_str(&format!("Фильтр: «{filter}»\n"));
    }

    let mut truncated = false;

    if let Some(users) = view.users {
        let found: Vec<&User> = users
            .iter()
            .filter(|user| match &needle {
                Some(needle) => [
                    Some(user.display.as_str()),
                    user.login.as_deref(),
                    user.email.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|value| value.to_lowercase().contains(needle.as_str())),
                None => true,
            })
            .collect();
        text.push_str(&format!("\nСотрудники ({}):\n", found.len()));
        if found.is_empty() {
            text.push_str("- ничего не найдено\n");
        }
        for user in found.iter().take(view.limit) {
            let login = user.login.as_deref().unwrap_or("без логина");
            let email = user
                .email
                .as_deref()
                .map(|email| format!(", {email}"))
                .unwrap_or_default();
            text.push_str(&format!("- {} — {login}{email}\n", user.display));
        }
        truncated |= found.len() > view.limit;
    }

    if let Some(priorities) = view.priorities {
        truncated |= entities_section(&mut text, "Приоритеты", priorities, &needle, view.limit);
    }
    if let Some(issue_types) = view.issue_types {
        truncated |= entities_section(&mut text, "Типы задач", issue_types, &needle, view.limit);
    }
    if let Some(queues) = view.queues {
        truncated |= entities_section(&mut text, "Очереди", queues, &needle, view.limit);
    }

    if let Some(types) = view.link_types {
        let found: Vec<&LinkType> = types
            .iter()
            .filter(|kind| match &needle {
                Some(needle) => [
                    kind.key.as_str(),
                    kind.inward.as_str(),
                    kind.outward.as_str(),
                ]
                .into_iter()
                .any(|value| value.to_lowercase().contains(needle.as_str())),
                None => true,
            })
            .collect();
        text.push_str(&format!(
            "\nТипы связей ({}) — для add_link:\n",
            found.len()
        ));
        if let Some(note) = view.link_types_note {
            text.push_str(&format!("{note}\n"));
        }
        if found.is_empty() {
            text.push_str("- ничего не найдено\n");
        }
        for kind in found.iter().take(view.limit) {
            let inward = kind.inward.trim();
            let outward = kind.outward.trim();
            let title = match (inward.is_empty(), outward.is_empty(), inward == outward) {
                (true, true, _) => String::new(),
                (false, true, _) => format!(" — «{inward}»"),
                (true, false, _) => format!(" — «{outward}»"),
                (false, false, true) => format!(" — «{inward}»"),
                (false, false, false) => format!(" — «{inward}» / «{outward}»"),
            };
            text.push_str(&format!("- {}{title}\n", kind.key));
        }
        truncated |= found.len() > view.limit;
    }

    if truncated {
        text.push_str(&format!(
            "\nПоказано не всё: limit={} — уточните query или увеличьте limit.\n",
            view.limit
        ));
    }
    text
}

fn entities_section(
    text: &mut String,
    title: &str,
    items: &[EntityRef],
    needle: &Option<String>,
    limit: usize,
) -> bool {
    let found: Vec<&EntityRef> = items
        .iter()
        .filter(|item| match needle {
            Some(needle) => {
                item.display.to_lowercase().contains(needle.as_str())
                    || item.key.to_lowercase().contains(needle.as_str())
            }
            None => true,
        })
        .collect();

    text.push_str(&format!("\n{title} ({}):\n", found.len()));
    if found.is_empty() {
        text.push_str("- ничего не найдено\n");
    }
    for item in found.iter().take(limit) {
        if item.display.trim().is_empty() || item.display == item.key {
            text.push_str(&format!("- {}\n", item.key));
        } else {
            text.push_str(&format!("- {} ({})\n", item.display, item.key));
        }
    }
    found.len() > limit
}
