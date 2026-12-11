//! Типы связей между задачами.
//!
//! В API `relationship` — английская фраза из документации, а не id из
//! `/linktypes`: Трекер принимает `depends on`, но отвергает `depends`.
//! Таблица живёт отдельно от инструментов, чтобы `dictionaries` и `add_link`
//! показывали и принимали одно и то же.

use ft_core::LinkType;

use crate::toolbox::ToolError;

struct Relationship {
    key: &'static str,
    title: &'static str,
    aliases: &'static [&'static str],
}

const RELATIONSHIPS: [Relationship; 9] = [
    Relationship {
        key: "relates",
        title: "связана с",
        aliases: &["связана", "связь", "relates"],
    },
    Relationship {
        key: "is dependent by",
        title: "блокирует",
        aliases: &["блокирует", "блокирующая", "blocks", "block"],
    },
    Relationship {
        key: "depends on",
        title: "зависит от",
        aliases: &["зависит", "dependsOn", "depends", "depends on"],
    },
    Relationship {
        key: "is subtask for",
        title: "подзадача",
        aliases: &["подзадача", "subtask"],
    },
    Relationship {
        key: "is parent task for",
        title: "родительская задача",
        aliases: &["родительская", "родитель", "parent"],
    },
    Relationship {
        key: "duplicates",
        title: "дублирует",
        aliases: &["дублирует", "дублировать"],
    },
    Relationship {
        key: "is duplicated by",
        title: "дублируется",
        aliases: &["дублируется", "дубликат"],
    },
    Relationship {
        key: "is epic of",
        title: "эпик для",
        aliases: &["эпик", "epic"],
    },
    Relationship {
        key: "has epic",
        title: "входит в эпик",
        aliases: &["подэпик", "входит в эпик", "has epic"],
    },
];

/// Строки для `dictionaries`: ключ связи и её русское название.
pub fn all() -> Vec<LinkType> {
    RELATIONSHIPS
        .iter()
        .map(|relationship| LinkType {
            key: relationship.key.to_owned(),
            inward: relationship.title.to_owned(),
            outward: String::new(),
        })
        .collect()
}

/// Ищет фразу по ключу, русскому названию или старому варианту.
pub fn resolve(input: &str) -> Result<String, ToolError> {
    let needle = input.trim().to_lowercase();
    if needle.is_empty() {
        return Err(ToolError::new(format!(
            "нужен тип связи. Есть: {}",
            options(&RELATIONSHIPS.iter().collect::<Vec<_>>())
        )));
    }

    let matches = |relationship: &Relationship| {
        relationship.key.to_lowercase() == needle
            || relationship.title.to_lowercase() == needle
            || relationship
                .aliases
                .iter()
                .any(|alias| alias.to_lowercase() == needle)
    };
    if let Some(found) = RELATIONSHIPS
        .iter()
        .find(|relationship| matches(relationship))
    {
        return Ok(found.key.to_owned());
    }

    let partial: Vec<&Relationship> = RELATIONSHIPS
        .iter()
        .filter(|relationship| {
            relationship.key.to_lowercase().contains(&needle)
                || relationship.title.to_lowercase().contains(&needle)
                || relationship
                    .aliases
                    .iter()
                    .any(|alias| alias.to_lowercase().contains(&needle))
        })
        .collect();
    match partial.as_slice() {
        [one] => Ok(one.key.to_owned()),
        [] => Err(ToolError::new(format!(
            "тип связи «{input}» не найден. Есть: {}",
            options(&RELATIONSHIPS.iter().collect::<Vec<_>>())
        ))),
        _ => Err(ToolError::new(format!(
            "тип связи «{input}» подходит к нескольким: {}. Уточните",
            options(&partial)
        ))),
    }
}

fn options(items: &[&Relationship]) -> String {
    let mut names: Vec<String> = items
        .iter()
        .take(12)
        .map(|relationship| format!("{} («{}»)", relationship.key, relationship.title))
        .collect();
    if items.len() > names.len() {
        names.push(format!("… всего {}", items.len()));
    }
    names.join(", ")
}
