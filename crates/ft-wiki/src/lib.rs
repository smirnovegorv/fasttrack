//! Разбор описаний задач Трекера.
//!
//! Трекер хранит описания в Yandex Flavored Markdown — это CommonMark с
//! расширениями. Сам разбор делает `pulldown-cmark`, здесь поток его событий
//! превращается в дерево блоков, удобное для отрисовки в egui.
//!
//! Своё дерево нужно потому, что события линейны, а интерфейсу нужны готовые
//! блоки: заголовок, список с пунктами, таблица со строками и ячейками.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Разобранное описание задачи.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

impl Document {
    /// Адреса картинок в порядке появления — по ним загружаются изображения.
    pub fn image_sources(&self) -> Vec<String> {
        let mut sources = Vec::new();
        collect_images(&self.blocks, &mut sources);
        sources
    }
}

/// Блок описания: то, что на странице занимает отдельную строку или абзац.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    List {
        ordered: bool,
        items: Vec<ListItem>,
    },
    Quote(Vec<Block>),
    Code(String),
    Rule,
    Table(Vec<Vec<Vec<Inline>>>),
    Image {
        source: String,
        alt: String,
        width: Option<u32>,
    },
}

/// Пункт списка.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub depth: u8,
    pub content: Vec<Inline>,
}

/// Строчный элемент.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Underline(Vec<Inline>),
    Strike(Vec<Inline>),
    /// Подсветка `==текст==`.
    Highlight(Vec<Inline>),
    Code(String),
    Link {
        url: String,
        content: Vec<Inline>,
    },
    Image {
        source: String,
        alt: String,
    },
    LineBreak,
}

/// Разбирает описание задачи.
pub fn parse(text: &str) -> Document {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);

    let prepared = normalize_yfm(text);
    let mut builder = Builder::default();
    for event in Parser::new_ext(&prepared, options) {
        builder.event(event);
    }
    builder.finish()
}

/// Приводит YFM к виду, который понимает CommonMark.
///
/// Единственное расхождение, которое встречается в задачах, — размер картинки
/// после адреса: `![alt](адрес =400x)`. CommonMark такой адрес не примет,
/// поэтому размер отрезается, а адрес остаётся чистым.
fn normalize_yfm(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find("![") {
        result.push_str(&rest[..start]);

        let after = &rest[start + 2..];
        let Some(alt_end) = after.find(']') else {
            result.push_str(&rest[start..]);
            return result;
        };

        let after_alt = &after[alt_end + 1..];
        if !after_alt.starts_with('(') {
            result.push_str(&rest[start..start + 2 + alt_end + 1]);
            rest = after_alt;
            continue;
        }

        let Some(target_end) = after_alt.find(')') else {
            result.push_str(&rest[start..]);
            return result;
        };

        let target = &after_alt[1..target_end];
        let cleaned = match target.find(char::is_whitespace) {
            Some(space) => &target[..space],
            None => target,
        };

        result.push_str("![");
        result.push_str(&after[..alt_end]);
        result.push_str("](");
        result.push_str(cleaned);
        result.push(')');

        rest = &after_alt[target_end + 1..];
    }

    result.push_str(rest);
    result
}

fn collect_images(blocks: &[Block], sources: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Image { source, .. } => sources.push(source.clone()),
            Block::Heading { content, .. } | Block::Paragraph(content) => {
                collect_inline_images(content, sources);
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_inline_images(&item.content, sources);
                }
            }
            Block::Quote(inner) => collect_images(inner, sources),
            Block::Table(rows) => {
                for row in rows {
                    for cell in row {
                        collect_inline_images(cell, sources);
                    }
                }
            }
            Block::Code(_) | Block::Rule => {}
        }
    }
}

fn collect_inline_images(inlines: &[Inline], sources: &mut Vec<String>) {
    for inline in inlines {
        match inline {
            Inline::Image { source, .. } => sources.push(source.clone()),
            Inline::Bold(inner)
            | Inline::Italic(inner)
            | Inline::Underline(inner)
            | Inline::Strike(inner)
            | Inline::Highlight(inner)
            | Inline::Link { content: inner, .. } => collect_inline_images(inner, sources),
            Inline::Text(_) | Inline::Code(_) | Inline::LineBreak => {}
        }
    }
}

/// Открытый узел: пока событие не закрыто, содержимое копится здесь.
enum Open {
    /// Верхний уровень или цитата.
    Blocks {
        blocks: Vec<Block>,
    },
    /// Строчный элемент с оформлением.
    Wrap {
        wrap: Wrap,
        parts: Vec<Inline>,
    },
    /// Абзац или пункт списка.
    Lines(Vec<Inline>),
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Item(Vec<Inline>),
    List {
        ordered: bool,
        items: Vec<ListItem>,
    },
    Code(String),
    Table {
        rows: Vec<Vec<Vec<Inline>>>,
        row: Vec<Vec<Inline>>,
    },
    Cell(Vec<Inline>),
}

enum Wrap {
    Bold,
    Italic,
    Strike,
    Link { url: String },
    Image { source: String, width: Option<u32> },
}

impl Wrap {
    fn build(self, parts: Vec<Inline>) -> Inline {
        match self {
            Wrap::Bold => Inline::Bold(parts),
            Wrap::Italic => Inline::Italic(parts),
            Wrap::Strike => Inline::Strike(parts),
            Wrap::Link { url } => Inline::Link {
                url,
                content: parts,
            },
            Wrap::Image { source, width } => {
                let alt = plain_text(&parts);
                let _ = width;
                Inline::Image { source, alt }
            }
        }
    }
}

#[derive(Default)]
struct Builder {
    stack: Vec<Open>,
    blocks: Vec<Block>,
    /// Идёт подсветка `==текст==`.
    highlight: bool,
}

impl Builder {
    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text),
            Event::Code(code) => self.push_inline(Inline::Code(code.to_string())),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.push_inline(Inline::LineBreak),
            Event::Rule => self.block(Block::Rule),
            Event::Html(html) | Event::InlineHtml(html) => self.text(&html),
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                self.push_inline(Inline::Code(text.to_string()));
            }
            Event::FootnoteReference(_) | Event::TaskListMarker(_) => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => self.stack.push(Open::Lines(Vec::new())),
            Tag::Heading { level, .. } => self.stack.push(Open::Heading {
                level: heading_level(level),
                content: Vec::new(),
            }),
            Tag::Strong => self.open(Wrap::Bold),
            Tag::Emphasis => self.open(Wrap::Italic),
            Tag::Strikethrough => self.open(Wrap::Strike),
            Tag::Link { dest_url, .. } => self.open(Wrap::Link {
                url: dest_url.to_string(),
            }),
            Tag::Image { dest_url, .. } => {
                let (source, width) = split_image_target(&dest_url);
                self.open(Wrap::Image { source, width });
            }
            Tag::BlockQuote(_) => self.stack.push(Open::Blocks { blocks: Vec::new() }),
            Tag::List(start) => self.stack.push(Open::List {
                ordered: start.is_some(),
                items: Vec::new(),
            }),
            Tag::Item => self.stack.push(Open::Item(Vec::new())),
            Tag::CodeBlock(_) => self.stack.push(Open::Code(String::new())),
            Tag::Table(_) => self.stack.push(Open::Table {
                rows: Vec::new(),
                row: Vec::new(),
            }),
            Tag::TableCell => self.stack.push(Open::Cell(Vec::new())),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if let Some(Open::Lines(lines)) = self.stack.pop() {
                    self.finish_lines(lines);
                }
            }
            TagEnd::Heading(_) => {
                if let Some(Open::Heading { level, content }) = self.stack.pop() {
                    self.block(Block::Heading { level, content });
                }
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link => {
                self.close_wrap();
            }
            TagEnd::Image => {
                if let Some(Open::Wrap { wrap, parts }) = self.stack.pop() {
                    let inline = wrap.build(parts);
                    self.push_inline(inline);
                }
            }
            TagEnd::BlockQuote(_) => {
                if let Some(Open::Blocks { blocks, .. }) = self.stack.pop() {
                    self.block(Block::Quote(blocks));
                }
            }
            TagEnd::Item => {
                if let Some(Open::Item(content)) = self.stack.pop() {
                    if let Some(Open::List { items, .. }) = self.stack.last_mut() {
                        items.push(ListItem { depth: 0, content });
                    }
                }
            }
            TagEnd::List(_) => {
                if let Some(Open::List { ordered, items }) = self.stack.pop() {
                    self.block(Block::List { ordered, items });
                }
            }
            TagEnd::CodeBlock => {
                if let Some(Open::Code(text)) = self.stack.pop() {
                    self.block(Block::Code(text.trim_end().to_owned()));
                }
            }
            TagEnd::TableCell => {
                if let Some(Open::Cell(cell)) = self.stack.pop() {
                    if let Some(Open::Table { row, .. }) = self.stack.last_mut() {
                        row.push(cell);
                    }
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(Open::Table { rows, row }) = self.stack.last_mut() {
                    let finished = std::mem::take(row);
                    if !finished.is_empty() {
                        rows.push(finished);
                    }
                }
            }
            TagEnd::Table => {
                if let Some(Open::Table { rows, .. }) = self.stack.pop() {
                    self.block(Block::Table(rows));
                }
            }
            _ => {}
        }
    }

    fn open(&mut self, wrap: Wrap) {
        self.stack.push(Open::Wrap {
            wrap,
            parts: Vec::new(),
        });
    }

    fn close_wrap(&mut self) {
        if let Some(Open::Wrap { wrap, parts }) = self.stack.pop() {
            let inline = wrap.build(parts);
            self.push_inline(inline);
        }
    }

    /// Абзац внутри пункта списка становится его текстом, а не отдельным блоком.
    fn finish_lines(&mut self, lines: Vec<Inline>) {
        if lines.is_empty() {
            return;
        }

        if let Some(Open::Item(content)) = self.stack.last_mut() {
            if !content.is_empty() {
                content.push(Inline::LineBreak);
            }
            content.extend(lines);
            return;
        }

        self.block(Block::Paragraph(lines));
    }

    fn block(&mut self, block: Block) {
        for node in self.stack.iter_mut().rev() {
            if let Open::Blocks { blocks, .. } = node {
                blocks.push(block);
                return;
            }
        }
        self.blocks.push(block);
    }

    fn push_inline(&mut self, inline: Inline) {
        if let Some(sink) = self.sink() {
            sink.push(inline);
            return;
        }
        self.blocks.push(Block::Paragraph(vec![inline]));
    }

    fn text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }

        if let Some(Open::Code(code)) = self.stack.last_mut() {
            code.push_str(text);
            return;
        }

        // Внутри ссылки и подписи картинки дополнительную разметку не
        // разбираем: адрес и подпись должны остаться как есть.
        if self.inside_link() {
            self.push_plain(text);
            return;
        }

        if text.contains("==") {
            for (index, part) in text.split("==").enumerate() {
                if index > 0 {
                    self.highlight = !self.highlight;
                }
                if part.is_empty() {
                    continue;
                }
                if self.highlight {
                    self.push_inline(Inline::Highlight(vec![Inline::Text(part.to_owned())]));
                } else {
                    self.autolink(part);
                }
            }
            return;
        }

        self.autolink(text);
    }

    /// Делает ссылками адреса, написанные обычным текстом: в YFM они
    /// кликабельны и без обрамления.
    fn autolink(&mut self, text: &str) {
        let mut rest = text;

        while let Some(start) = find_url(rest) {
            let before = &rest[..start];
            if !before.is_empty() {
                self.push_plain(before);
            }

            let tail = &rest[start..];
            let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
            let url = tail[..end].trim_end_matches(['.', ',', ')', '»', '!', '?', ';', ':']);

            if url.is_empty() {
                self.push_plain(&tail[..end]);
                rest = &tail[end..];
                continue;
            }

            self.push_inline(Inline::Link {
                url: url.to_owned(),
                content: vec![Inline::Text(url.to_owned())],
            });
            rest = &tail[url.len()..];
        }

        if !rest.is_empty() {
            self.push_plain(rest);
        }
    }

    fn push_plain(&mut self, text: &str) {
        if let Some(sink) = self.sink() {
            if let Some(Inline::Text(existing)) = sink.last_mut() {
                existing.push_str(text);
            } else {
                sink.push(Inline::Text(text.to_owned()));
            }
        }
    }

    fn inside_link(&self) -> bool {
        self.stack.iter().any(|node| {
            matches!(
                node,
                Open::Wrap {
                    wrap: Wrap::Link { .. } | Wrap::Image { .. },
                    ..
                }
            )
        })
    }

    /// Куда складывать строчные элементы: ближайший подходящий открытый узел.
    fn sink(&mut self) -> Option<&mut Vec<Inline>> {
        for node in self.stack.iter_mut().rev() {
            match node {
                Open::Wrap { parts, .. } => return Some(parts),
                Open::Lines(lines) => return Some(lines),
                Open::Heading { content, .. } => return Some(content),
                Open::Item(content) => return Some(content),
                Open::Cell(cell) => return Some(cell),
                Open::Code(_) | Open::Table { .. } => {}
                Open::Blocks { .. } | Open::List { .. } => return None,
            }
        }
        None
    }

    fn finish(mut self) -> Document {
        // Незакрытые узлы (обрезанная разметка) не теряем.
        while let Some(node) = self.stack.pop() {
            match node {
                Open::Wrap { wrap, parts } => {
                    let inline = wrap.build(parts);
                    match self.sink() {
                        Some(sink) => sink.push(inline),
                        None => self.blocks.push(Block::Paragraph(vec![inline])),
                    }
                }
                Open::Lines(lines) if !lines.is_empty() => {
                    self.blocks.push(Block::Paragraph(lines))
                }
                Open::Heading { level, content } => {
                    self.blocks.push(Block::Heading { level, content })
                }
                Open::Item(content) if !content.is_empty() => {
                    self.blocks.push(Block::Paragraph(content))
                }
                Open::Blocks { blocks } => self.blocks.extend(blocks),
                _ => {}
            }
        }

        Document {
            blocks: self.blocks.into_iter().flat_map(promote_images).collect(),
        }
    }
}

/// Абзац, состоящий только из картинок, раскладывается на блоки: так они
/// показываются во всю ширину, как в веб-клиенте.
fn promote_images(block: Block) -> Vec<Block> {
    let Block::Paragraph(content) = block else {
        return vec![block];
    };

    let only_images = content.iter().all(|inline| match inline {
        Inline::Image { .. } => true,
        Inline::Text(text) => text.trim().is_empty(),
        _ => false,
    });

    if !only_images {
        return vec![Block::Paragraph(content)];
    }

    content
        .into_iter()
        .filter_map(|inline| match inline {
            Inline::Image { source, alt } => Some(Block::Image {
                source,
                alt,
                width: None,
            }),
            _ => None,
        })
        .collect()
}

/// Находит начало адреса в обычном тексте.
fn find_url(text: &str) -> Option<usize> {
    for prefix in ["https://", "http://"] {
        if let Some(position) = text.find(prefix) {
            return Some(position);
        }
    }
    None
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Разбирает адрес картинки в формате YFM: `адрес =400x250`.
pub fn split_image_target(target: &str) -> (String, Option<u32>) {
    let decoded = target.replace("%20", " ");
    let mut parts = decoded.split_whitespace();
    let source = parts.next().unwrap_or_default().to_owned();
    let width = parts
        .next()
        .and_then(|size| size.strip_prefix('='))
        .and_then(|size| size.split('x').next())
        .and_then(|width| width.parse().ok());

    (source, width)
}

fn plain_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline {
            Inline::Text(value) | Inline::Code(value) => text.push_str(value),
            Inline::Bold(inner)
            | Inline::Italic(inner)
            | Inline::Underline(inner)
            | Inline::Strike(inner)
            | Inline::Highlight(inner)
            | Inline::Link { content: inner, .. } => text.push_str(&plain_text(inner)),
            Inline::Image { .. } | Inline::LineBreak => {}
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Vec<Inline> {
        vec![Inline::Text(value.to_owned())]
    }

    fn blocks(document: Document) -> Vec<Block> {
        document.blocks
    }

    #[test]
    fn plain_text_is_a_paragraph() {
        assert_eq!(
            blocks(parse("Просто текст")),
            vec![Block::Paragraph(text("Просто текст"))]
        );
    }

    #[test]
    fn bold_and_italic() {
        assert_eq!(
            blocks(parse("**жирный**")),
            vec![Block::Paragraph(vec![Inline::Bold(text("жирный"))])]
        );
        assert_eq!(
            blocks(parse("*курсив*")),
            vec![Block::Paragraph(vec![Inline::Italic(text("курсив"))])]
        );
    }

    #[test]
    fn strikethrough() {
        assert_eq!(
            blocks(parse("~~удалено~~")),
            vec![Block::Paragraph(vec![Inline::Strike(text("удалено"))])]
        );
    }

    #[test]
    fn highlight_is_an_extension() {
        assert_eq!(
            blocks(parse("важно: ==срочно==")),
            vec![Block::Paragraph(vec![
                Inline::Text("важно: ".to_owned()),
                Inline::Highlight(text("срочно")),
            ])]
        );
    }

    #[test]
    fn headings_by_hashes() {
        assert_eq!(
            blocks(parse("## Раздел")),
            vec![Block::Heading {
                level: 2,
                content: text("Раздел")
            }]
        );
    }

    #[test]
    fn unordered_and_ordered_lists() {
        let Block::List { ordered, items } = &blocks(parse("- один\n- два"))[0] else {
            panic!("ожидался список");
        };
        assert!(!ordered);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].content, text("один"));

        let Block::List { ordered, items } = &blocks(parse("1. один\n2. два"))[0] else {
            panic!("ожидался список");
        };
        assert!(ordered);
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn code_block_and_inline_code() {
        let Block::Code(code) = &blocks(parse("```\nlet x = 1;\n```"))[0] else {
            panic!("ожидался блок кода");
        };
        assert!(code.contains("let x = 1;"));

        assert_eq!(
            blocks(parse("значение `x` в тексте")),
            vec![Block::Paragraph(vec![
                Inline::Text("значение ".to_owned()),
                Inline::Code("x".to_owned()),
                Inline::Text(" в тексте".to_owned()),
            ])]
        );
    }

    #[test]
    fn markdown_link() {
        assert_eq!(
            blocks(parse("см. [документ](https://example/page)")),
            vec![Block::Paragraph(vec![
                Inline::Text("см. ".to_owned()),
                Inline::Link {
                    url: "https://example/page".to_owned(),
                    content: text("документ"),
                },
            ])]
        );
    }

    #[test]
    fn bare_url_is_a_link() {
        assert_eq!(
            blocks(parse("см. https://example/page.")),
            vec![Block::Paragraph(vec![
                Inline::Text("см. ".to_owned()),
                Inline::Link {
                    url: "https://example/page".to_owned(),
                    content: text("https://example/page"),
                },
                Inline::Text(".".to_owned()),
            ])]
        );
    }

    #[test]
    fn image_with_yfm_size() {
        let document = parse("![схема](/ajax/v2/attachments/1311?inline=true =400x)");
        assert_eq!(
            document.image_sources(),
            vec!["/ajax/v2/attachments/1311?inline=true".to_owned()]
        );
    }

    #[test]
    fn table_rows() {
        let parsed = blocks(parse("| a | b |\n|---|---|\n| 1 | 2 |"));
        let Block::Table(rows) = &parsed[0] else {
            panic!("ожидалась таблица");
        };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 2);
        assert_eq!(rows[0][0], text("a"));
    }

    #[test]
    fn quote_block() {
        let parsed = blocks(parse("> цитата"));
        let Block::Quote(inner) = &parsed[0] else {
            panic!("ожидалась цитата");
        };
        assert_eq!(inner, &vec![Block::Paragraph(text("цитата"))]);
    }

    #[test]
    fn real_description_from_tracker() {
        let source = "http://author.nbpublish.com/urb/article_35029.html\n\n\
                      ![image.png](/ajax/v2/attachments/1311?inline=true =400x)\n\
                      ![image.png](/ajax/v2/attachments/1312?inline=true =400x)";
        let document = parse(source);

        assert_eq!(
            document.image_sources(),
            vec![
                "/ajax/v2/attachments/1311?inline=true".to_owned(),
                "/ajax/v2/attachments/1312?inline=true".to_owned(),
            ]
        );
        assert!(document
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Image { .. })));
        assert!(document
            .blocks
            .iter()
            .any(|block| matches!(block, Block::Paragraph(_))));
    }

    #[test]
    fn image_size_is_parsed() {
        assert_eq!(
            split_image_target("/ajax/v2/attachments/1311?inline=true =400x"),
            (
                "/ajax/v2/attachments/1311?inline=true".to_owned(),
                Some(400)
            )
        );
        assert_eq!(
            split_image_target("https://example/a.png"),
            ("https://example/a.png".to_owned(), None)
        );
    }

    #[test]
    fn markup_inside_link_text_is_kept() {
        let parsed = blocks(parse("[**жирная** ссылка](https://example/)"));
        let Block::Paragraph(content) = &parsed[0] else {
            panic!("ожидался абзац");
        };
        assert!(matches!(&content[0], Inline::Link { url, .. } if url == "https://example/"));
    }
}
