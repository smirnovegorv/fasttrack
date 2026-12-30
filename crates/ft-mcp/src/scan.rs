//! Картинки и файлы, вставленные в текст задачи.
//!
//! Трекер хранит их разметкой YFM: `![alt](адрес)` и ролью
//! `:file[имя](адрес)`. Агенту нужен адрес, чтобы скачать файл, и место,
//! откуда он взялся: «картинка из комментария 2» читается лучше, чем голый
//! номер вложения.

use ft_core::Comment;
use ft_wiki::{parse, Block, Inline};

/// Картинка в тексте задачи или комментария.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineImage {
    /// Номер по порядку, начиная с 1: на него ссылается `inline-N`.
    pub index: usize,
    pub url: String,
    pub alt: String,
    /// Где картинка: «описание», «комментарий 2 (Анна Петрова)».
    pub context: String,
    /// Номер вложения, если адрес ведёт на вложение задачи.
    pub attachment_id: Option<String>,
}

/// Файл, вставленный ролью `:file[...]` — на него ссылается `file-N`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineFile {
    pub index: usize,
    pub url: String,
    pub name: String,
    pub context: String,
    /// Номер вложения, если адрес ведёт на вложение задачи.
    pub attachment_id: Option<String>,
}

/// Картинки описания, а затем комментариев — в порядке появления.
pub fn images(description: &str, comments: &[Comment]) -> Vec<InlineImage> {
    let mut visitor = Visitor::default();
    visit(description, comments, &mut visitor);
    for (position, image) in visitor.images.iter_mut().enumerate() {
        image.index = position + 1;
    }
    visitor.images
}

/// Файлы описания, а затем комментариев — в порядке появления.
pub fn files(description: &str, comments: &[Comment]) -> Vec<InlineFile> {
    let mut visitor = Visitor::default();
    visit(description, comments, &mut visitor);
    for (position, file) in visitor.files.iter_mut().enumerate() {
        file.index = position + 1;
    }
    visitor.files
}

#[derive(Default)]
struct Visitor {
    images: Vec<InlineImage>,
    files: Vec<InlineFile>,
}

fn visit(description: &str, comments: &[Comment], visitor: &mut Visitor) {
    let document = parse(description);
    walk_blocks(&document.blocks, "описание", visitor);

    for (position, comment) in comments.iter().enumerate() {
        let author = comment
            .author
            .as_ref()
            .map(|author| author.display.as_str())
            .unwrap_or("без автора");
        let context = format!("комментарий {} ({author})", position + 1);
        let document = parse(&comment.text);
        walk_blocks(&document.blocks, &context, visitor);
    }
}

fn walk_blocks(blocks: &[Block], context: &str, visitor: &mut Visitor) {
    for block in blocks {
        match block {
            Block::Heading { content, .. } | Block::Paragraph(content) => {
                walk_inlines(content, context, visitor);
            }
            Block::List { items, .. } => {
                for item in items {
                    walk_inlines(&item.content, context, visitor);
                }
            }
            Block::Quote(inner) => walk_blocks(inner, context, visitor),
            Block::Table(rows) => {
                for row in rows {
                    for cell in row {
                        walk_inlines(cell, context, visitor);
                    }
                }
            }
            Block::Cut { title, content } => {
                walk_inlines(title, context, visitor);
                walk_blocks(content, context, visitor);
            }
            Block::DesignBlock { content, .. } => walk_blocks(content, context, visitor),
            Block::Image { source, alt, .. } => push_image(source, alt, context, visitor),
            Block::Code(_) | Block::Rule => {}
        }
    }
}

fn walk_inlines(inlines: &[Inline], context: &str, visitor: &mut Visitor) {
    for inline in inlines {
        match inline {
            Inline::Image { source, alt } => push_image(source, alt, context, visitor),
            Inline::File { source, name } => visitor.files.push(InlineFile {
                index: 0,
                url: source.clone(),
                name: name.clone(),
                context: context.to_owned(),
                attachment_id: attachment_id(source),
            }),
            Inline::Bold(inner)
            | Inline::Italic(inner)
            | Inline::Underline(inner)
            | Inline::Strike(inner)
            | Inline::Highlight(inner)
            | Inline::Link { content: inner, .. } => walk_inlines(inner, context, visitor),
            Inline::Text(_) | Inline::Code(_) | Inline::LineBreak => {}
        }
    }
}

fn push_image(source: &str, alt: &str, context: &str, visitor: &mut Visitor) {
    visitor.images.push(InlineImage {
        index: 0,
        url: source.to_owned(),
        alt: alt.to_owned(),
        context: context.to_owned(),
        attachment_id: attachment_id(source),
    });
}

/// Номер вложения из адреса: `/ajax/v2/attachments/1311?inline=true` → `1311`.
///
/// Трекер отдаёт картинки из текста относительными адресами, а скачать их
/// можно только через API по номеру вложения.
pub fn attachment_id(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("/attachments/")?;
    let digits: String = rest
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ft_core::User;

    fn comment(number: u32, text: &str) -> Comment {
        Comment {
            id: number.to_string(),
            long_id: None,
            text: text.to_owned(),
            author: Some(User {
                id: "1".into(),
                login: None,
                display: "Анна Петрова".into(),
                email: None,
                avatar_url: None,
            }),
            created_at: None,
        }
    }

    #[test]
    fn finds_images_in_order_with_context() {
        let description =
            "Текст\n\n![первый](https://api.tracker.yandex.net/v3/issues/A-1/attachments/10/a.png)";
        let comments = [comment(1, "![второй](https://example.test/b.png)")];

        let images = images(description, &comments);
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].index, 1);
        assert_eq!(images[0].alt, "первый");
        assert_eq!(images[0].context, "описание");
        assert_eq!(images[1].index, 2);
        assert!(images[1].context.starts_with("комментарий 1"));
    }

    #[test]
    fn finds_file_roles() {
        let description = ":file[лог](https://api.tracker.yandex.net/v3/issues/A-1/attachments/11/log.txt){type=\"text/plain\"}";
        let files = files(description, &[]);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "лог");
        assert!(files[0].url.contains("/attachments/11/"));
    }

    #[test]
    fn nested_markup_is_walked() {
        let description = "- **жирный**\n  - ![внутри](https://example.test/c.png)";
        assert_eq!(images(description, &[]).len(), 1);
    }

    #[test]
    fn cut_and_design_block_are_walked() {
        let description = "{% block padding=s border=dashed %}\n\n\
                           {% cut \"Файлы\" %}\n\n\
                           ![схема](https://api.tracker.yandex.net/v3/issues/A-1/attachments/10/a.png)\n\n\
                           :file[лог](https://api.tracker.yandex.net/v3/issues/A-1/attachments/11/log.txt){type=\"text/plain\"}\n\n\
                           {% endcut %}\n\n\
                           {% endblock %}";
        assert_eq!(images(description, &[]).len(), 1);
        assert_eq!(files(description, &[]).len(), 1);
    }

    #[test]
    fn plain_text_has_no_files() {
        assert!(images("просто текст", &[]).is_empty());
        assert!(files("просто текст", &[]).is_empty());
    }

    #[test]
    fn attachment_id_comes_from_the_url() {
        assert_eq!(
            attachment_id("/ajax/v2/attachments/1311?inline=true").as_deref(),
            Some("1311")
        );
        assert_eq!(
            attachment_id(
                "https://api.tracker.yandex.net/v3/issues/A-1/attachments/1638/image.png"
            )
            .as_deref(),
            Some("1638")
        );
        assert_eq!(attachment_id("https://example.test/logo.png"), None);
        assert_eq!(attachment_id("/attachments/"), None);
    }

    #[test]
    fn inline_images_carry_attachment_id() {
        let description = "![img](/ajax/v2/attachments/1311?inline=true)";
        let images = images(description, &[]);
        assert_eq!(images[0].attachment_id.as_deref(), Some("1311"));
    }

    #[test]
    fn indexing_restarts_for_each_query() {
        let first = images("![a](https://example.test/a.png)", &[]);
        let second = images("![a](https://example.test/a.png)", &[]);
        assert_eq!(first[0].index, second[0].index);
    }
}
