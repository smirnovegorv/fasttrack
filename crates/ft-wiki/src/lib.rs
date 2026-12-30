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
    /// Сворачиваемый блок YFM: `{% cut "Заголовок" %} … {% endcut %}`.
    Cut {
        /// Заголовок ката. В нём работает строчная разметка Markdown.
        title: Vec<Inline>,
        content: Vec<Block>,
    },
    /// Блок оформления YFM: `{% block … %} … {% endblock %}`.
    DesignBlock {
        style: DesignBlockStyle,
        content: Vec<Block>,
    },
}

/// Параметры блока оформления YFM. Значения, не указанные в разметке,
/// остаются по умолчанию — как и в веб-клиенте.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignBlockStyle {
    pub align: BlockAlign,
    pub width: Option<u32>,
    pub padding: u8,
    pub border: BlockBorder,
    pub border_size: u8,
    pub border_color: BlockBorderColor,
}

impl Default for DesignBlockStyle {
    fn default() -> Self {
        Self {
            align: BlockAlign::Left,
            width: None,
            padding: 0,
            border: BlockBorder::None,
            border_size: 1,
            border_color: BlockBorderColor::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockBorder {
    #[default]
    None,
    Solid,
    Dashed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockBorderColor {
    #[default]
    Default,
    Info,
    Tip,
    Warning,
    Alert,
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
    /// Файл, вставленный в текст ролью YFM `:file[имя](адрес)`.
    ///
    /// От ссылки отличается тем, что адрес ведёт на вложение задачи, а имя —
    /// подпись файла: интерфейс показывает такой элемент превью вложения.
    File {
        source: String,
        name: String,
    },
    Image {
        source: String,
        alt: String,
    },
    LineBreak,
}

/// Разбирает описание задачи.
pub fn parse(text: &str) -> Document {
    let segments = parse_directives(text);
    Document {
        blocks: segments_into_blocks(segments),
    }
}

/// Разбирает кусок без блочных директив: им может быть и содержимое блока,
/// и заголовок ката, где директивы не нужны.
fn parse_markdown(text: &str) -> Document {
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

/// Часть текста между блочными директивами YFM.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Markdown(String),
    Directive {
        kind: DirectiveKind,
        children: Vec<Segment>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DirectiveKind {
    Cut { title: Vec<Inline> },
    DesignBlock { style: DesignBlockStyle },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectiveTag {
    Cut,
    DesignBlock,
}

struct OpenDirective {
    tag: DirectiveTag,
    args: String,
    children: Vec<Segment>,
}

/// Разбивает текст на обычный Markdown и блоки YFM.
///
/// Директивы бывают только отдельной строкой и не работают внутри блоков
/// кода. Неизвестные теги остаются обычным текстом, незакрытый известный блок
/// заканчивается в конце текста: потерять содержимое из-за опечатки нельзя.
fn parse_directives(text: &str) -> Vec<Segment> {
    let mut root = Vec::new();
    let mut stack: Vec<OpenDirective> = Vec::new();
    let mut markdown = String::new();
    let mut fence: Option<(char, usize)> = None;

    for raw_line in text.split_inclusive('\n') {
        let line = raw_line.trim_end_matches('\n').trim_end_matches('\r');

        if let Some((marker, length)) = fence {
            markdown.push_str(raw_line);
            if is_fence_end(line, marker, length) {
                fence = None;
            }
            continue;
        }

        if let Some(open) = fence_start(line) {
            fence = Some(open);
            markdown.push_str(raw_line);
            continue;
        }

        let Some((tag, args)) = directive_line(line) else {
            markdown.push_str(raw_line);
            continue;
        };

        let tag = tag.to_ascii_lowercase();
        let opens = match tag.as_str() {
            "cut" => Some(DirectiveTag::Cut),
            "block" => Some(DirectiveTag::DesignBlock),
            _ => None,
        };

        if let Some(tag) = opens {
            flush_markdown(&mut markdown, &mut root, &mut stack);
            stack.push(OpenDirective {
                tag,
                args: args.to_owned(),
                children: Vec::new(),
            });
            continue;
        }

        let closes = match tag.as_str() {
            "endcut" => Some(DirectiveTag::Cut),
            "endblock" => Some(DirectiveTag::DesignBlock),
            _ => None,
        };

        if let Some(tag) = closes {
            let matches_top = stack.last().is_some_and(|open| open.tag == tag);
            if matches_top {
                flush_markdown(&mut markdown, &mut root, &mut stack);
                if let Some(open) = stack.pop() {
                    let segment = finish_directive(open);
                    push_segment(&mut root, &mut stack, segment);
                }
                continue;
            }
        }

        // Неизвестный тег или закрывающий тег не от того блока — это текст.
        markdown.push_str(raw_line);
    }

    flush_markdown(&mut markdown, &mut root, &mut stack);
    // Оборванная разметка не должна проглатывать остаток текста.
    while let Some(open) = stack.pop() {
        let segment = finish_directive(open);
        push_segment(&mut root, &mut stack, segment);
    }
    root
}

fn flush_markdown(markdown: &mut String, root: &mut Vec<Segment>, stack: &mut [OpenDirective]) {
    if markdown.is_empty() {
        return;
    }
    let text = std::mem::take(markdown);
    push_segment(root, stack, Segment::Markdown(text));
}

fn push_segment(root: &mut Vec<Segment>, stack: &mut [OpenDirective], segment: Segment) {
    match stack.last_mut() {
        Some(open) => open.children.push(segment),
        None => root.push(segment),
    }
}

fn finish_directive(open: OpenDirective) -> Segment {
    let kind = match open.tag {
        DirectiveTag::Cut => DirectiveKind::Cut {
            title: parse_inlines(&cut_title(&open.args)),
        },
        DirectiveTag::DesignBlock => DirectiveKind::DesignBlock {
            style: block_style(&open.args),
        },
    };
    Segment::Directive {
        kind,
        children: open.children,
    }
}

fn segments_into_blocks(segments: Vec<Segment>) -> Vec<Block> {
    let mut blocks = Vec::new();
    for segment in segments {
        match segment {
            Segment::Markdown(text) => blocks.extend(parse_markdown(&text).blocks),
            Segment::Directive { kind, children } => {
                let content = segments_into_blocks(children);
                match kind {
                    DirectiveKind::Cut { title } => blocks.push(Block::Cut { title, content }),
                    DirectiveKind::DesignBlock { style } => {
                        blocks.push(Block::DesignBlock { style, content });
                    }
                }
            }
        }
    }
    blocks.into_iter().flat_map(promote_images).collect()
}

/// Разбирает текст только как строчную разметку — для заголовка ката.
fn parse_inlines(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for block in parse_markdown(text).blocks {
        match block {
            Block::Paragraph(content) | Block::Heading { content, .. } => {
                if !inlines.is_empty() && !content.is_empty() {
                    inlines.push(Inline::Text(" ".to_owned()));
                }
                inlines.extend(content);
            }
            _ => {}
        }
    }
    inlines
}

/// Строка директивы: только отдельная строка с отступом не больше трёх
/// пробелов. Возвращает имя тега и остаток после него.
fn directive_line(line: &str) -> Option<(&str, &str)> {
    let content = line.trim_end();
    let trimmed = content.trim_start_matches(' ');
    if content.len() - trimmed.len() > 3 {
        return None;
    }
    let inner = trimmed.strip_prefix("{%")?.strip_suffix("%}")?.trim();
    let mut parts = inner.splitn(2, char::is_whitespace);
    let tag = parts.next()?;
    if tag.is_empty()
        || !tag
            .chars()
            .all(|symbol| symbol.is_ascii_alphanumeric() || symbol == '_' || symbol == '-')
    {
        return None;
    }
    Some((tag, parts.next().unwrap_or_default().trim()))
}

fn fence_start(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let length = trimmed
        .chars()
        .take_while(|symbol| *symbol == marker)
        .count();
    if length < 3 {
        return None;
    }
    // У backtick-фенса строка с обратными кавычками в info string — это
    // inline-код, а не начало блока кода. Иначе следующий за такой строкой
    // кат или блок оформления уже не распознавался бы.
    if marker == '`' && trimmed[length..].contains('`') {
        return None;
    }
    Some((marker, length))
}

fn is_fence_end(line: &str, marker: char, length: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed
        .chars()
        .take_while(|symbol| *symbol == marker)
        .count();
    count >= length && trimmed[count..].trim().is_empty()
}

/// Заголовок ката — строка в кавычках; внутри допустимы кавычки с обратным
/// слешем. Без кавычек берём остаток как есть.
fn cut_title(args: &str) -> String {
    let args = args.trim();
    let mut chars = args.chars();
    if chars.next() != Some('"') {
        return args.to_owned();
    }

    let mut title = String::new();
    let mut escaped = false;
    let mut closed = false;
    for symbol in chars {
        if escaped {
            match symbol {
                'n' => title.push('\n'),
                't' => title.push('\t'),
                other => title.push(other),
            }
            escaped = false;
        } else if symbol == '\\' {
            escaped = true;
        } else if symbol == '"' {
            closed = true;
            break;
        } else {
            title.push(symbol);
        }
    }
    if closed {
        title
    } else {
        args.to_owned()
    }
}

/// Атрибуты `key=value` из открывающего тега `{% block … %}`.
fn block_style(args: &str) -> DesignBlockStyle {
    let mut style = DesignBlockStyle::default();
    for token in split_args(args) {
        let Some((key, value)) = token.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = unquote(value.trim());
        match key.as_str() {
            "align" => {
                style.align = match value.to_ascii_lowercase().as_str() {
                    "center" => BlockAlign::Center,
                    "right" => BlockAlign::Right,
                    _ => BlockAlign::Left,
                };
            }
            "width" => {
                style.width = value.parse::<u32>().ok().filter(|width| *width > 0);
            }
            "padding" => {
                if let Some(padding) = size_value(
                    &value,
                    &[("xs", 4), ("s", 8), ("m", 12), ("l", 16), ("xl", 20)],
                ) {
                    style.padding = padding;
                }
            }
            "border" => {
                style.border = match value.to_ascii_lowercase().as_str() {
                    "solid" => BlockBorder::Solid,
                    "dashed" => BlockBorder::Dashed,
                    _ => BlockBorder::None,
                };
            }
            "bordersize" => {
                if let Some(size) = size_value(&value, &[("xs", 1), ("s", 2), ("m", 4), ("l", 6)]) {
                    style.border_size = size;
                }
            }
            "bordercolor" => {
                style.border_color = match value.to_ascii_lowercase().as_str() {
                    "info" => BlockBorderColor::Info,
                    "tip" => BlockBorderColor::Tip,
                    "warning" => BlockBorderColor::Warning,
                    "alert" => BlockBorderColor::Alert,
                    _ => BlockBorderColor::Default,
                };
            }
            _ => {}
        }
    }
    style
}

fn split_args(args: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    let mut escaped = false;
    for symbol in args.chars() {
        if let Some(quote_symbol) = quote {
            token.push(symbol);
            if escaped {
                escaped = false;
            } else if symbol == '\\' {
                escaped = true;
            } else if symbol == quote_symbol {
                quote = None;
            }
        } else if symbol == '"' || symbol == '\'' {
            quote = Some(symbol);
            token.push(symbol);
        } else if symbol.is_whitespace() {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
        } else {
            token.push(symbol);
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn unquote(value: &str) -> String {
    if value.len() >= 2 {
        let first = value.as_bytes()[0];
        let last = value.as_bytes()[value.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return value[1..value.len() - 1].to_owned();
        }
    }
    value.to_owned()
}

fn size_value(value: &str, named: &[(&str, u8)]) -> Option<u8> {
    let lower = value.to_ascii_lowercase();
    if let Some((_, size)) = named.iter().find(|(name, _)| *name == lower) {
        return Some(*size);
    }
    lower.parse::<u8>().ok()
}

/// Приводит YFM к виду, который понимает CommonMark.
///
/// Расхождения с CommonMark, которые встречаются в задачах:
/// - размер картинки после адреса: `![alt](адрес =400x)`;
/// - роль файла: `:file[имя](адрес){…}`;
/// - атрибуты YFM после ссылки: `[текст](адрес){type="…"}`;
/// - неразрывный пробел `&nbsp;`, которым в Трекере разводят абзацы.
fn normalize_yfm(text: &str) -> String {
    let (prefix, protected, code) = protect_code(text);
    let text = protected.replace("&nbsp;", "\u{a0}");
    let images = normalize_image_sizes(&text);
    let mut normalized = strip_attributes(&normalize_file_roles(&images));
    for (index, original) in code.iter().enumerate() {
        normalized = normalized.replace(&code_token(&prefix, index), original);
    }
    normalized
}

fn code_token(prefix: &str, index: usize) -> String {
    format!("{prefix}{index}__")
}

/// Заменяет блоки и отрезки кода временными метками.
///
/// Нормализация YFM ищет свои конструкции по всему тексту. Внутри кода это
/// обычные символы: трогать их нельзя, иначе пример разметки в описании
/// задачи показывался бы уже переписанным. Метки не содержат символов,
/// за которые цепляются преобразования (`[`, `]`, `(`, `{`, пробелы и `&`),
/// а префикс выбирается так, чтобы его не было в исходном тексте.
fn protect_code(text: &str) -> (String, String, Vec<String>) {
    let mut prefix = "__FT_CODE_".to_owned();
    while text.contains(&prefix) {
        prefix.push('_');
    }

    let mut ranges = Vec::new();
    let mut fence: Option<(char, usize, usize)> = None;
    let mut indented: Option<usize> = None;
    let mut previous_blank = true;
    let mut offset = 0;

    for raw_line in text.split_inclusive('\n') {
        let start = offset;
        offset += raw_line.len();
        let end = offset;
        let line = raw_line.trim_end_matches('\n').trim_end_matches('\r');

        if let Some((marker, length, fence_start)) = fence {
            if is_fence_end(line, marker, length) {
                ranges.push((fence_start, end));
                fence = None;
            }
            previous_blank = false;
            continue;
        }

        if let Some(code_start) = indented {
            if line.trim().is_empty() || is_indented_code(line) {
                continue;
            }
            ranges.push((code_start, start));
            indented = None;
        }

        if let Some((marker, length)) = fence_start(line) {
            fence = Some((marker, length, start));
            previous_blank = false;
            continue;
        }
        if is_indented_code(line) && previous_blank {
            indented = Some(start);
            previous_blank = false;
            continue;
        }
        previous_blank = line.trim().is_empty();
    }

    if let Some((_, _, fence_start)) = fence {
        ranges.push((fence_start, text.len()));
    }
    if let Some(code_start) = indented {
        ranges.push((code_start, text.len()));
    }

    let mut code = Vec::new();
    let mut protected = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end) in ranges {
        protect_inline_code(&text[cursor..start], &prefix, &mut code, &mut protected);
        let token = code_token(&prefix, code.len());
        code.push(text[start..end].to_owned());
        protected.push_str(&token);
        cursor = end;
    }
    protect_inline_code(&text[cursor..], &prefix, &mut code, &mut protected);
    (prefix, protected, code)
}

fn is_indented_code(line: &str) -> bool {
    line.starts_with('\t') || line.starts_with("    ")
}

/// Прячет inline-код между метками, не трогая текст вокруг.
fn protect_inline_code(text: &str, prefix: &str, code: &mut Vec<String>, protected: &mut String) {
    let bytes = text.as_bytes();
    let mut cursor = 0;
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] != b'`' {
            index += 1;
            continue;
        }

        let open_start = index;
        while index < bytes.len() && bytes[index] == b'`' {
            index += 1;
        }
        let open_length = index - open_start;

        let mut search = index;
        let mut close_end = None;
        while search < bytes.len() {
            if bytes[search] != b'`' {
                search += 1;
                continue;
            }
            let run_start = search;
            while search < bytes.len() && bytes[search] == b'`' {
                search += 1;
            }
            if search - run_start == open_length {
                close_end = Some(search);
                break;
            }
        }

        let Some(close_end) = close_end else {
            // Непарная серия кавычек — обычный текст. Идём дальше: следующая
            // серия может оказаться началом настоящего inline-кода.
            continue;
        };

        protected.push_str(&text[cursor..open_start]);
        let token = code_token(prefix, code.len());
        code.push(text[open_start..close_end].to_owned());
        protected.push_str(&token);
        cursor = close_end;
        index = close_end;
    }

    protected.push_str(&text[cursor..]);
}

/// Убирает размер картинки из адреса: `![alt](адрес =400x)`.
fn normalize_image_sizes(text: &str) -> String {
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

/// Превращает роль файла в обычную ссылку с пометкой `yfm-file:`.
///
/// Роль и атрибуты — расширения YFM, которых CommonMark не знает: без
/// разбора в тексте остались бы `:file[...]` и `{type="…"}`. Пометка нужна,
/// чтобы [`Builder`] отличил файл от ссылки.
fn normalize_file_roles(text: &str) -> String {
    const ROLE: &str = ":file[";

    let mut result = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(start) = rest.find(ROLE) {
        result.push_str(&rest[..start]);

        let after = &rest[start + ROLE.len()..];
        let Some(name_end) = after.find(']') else {
            result.push_str(&rest[start..]);
            return result;
        };

        let after_name = &after[name_end + 1..];
        if !after_name.starts_with('(') {
            // Префикс до `:file[` уже добавлен выше; дописываем только саму
            // роль, иначе обычный текст с `:file[` задвоился бы.
            result.push_str(ROLE);
            rest = after;
            continue;
        }

        let Some(source_end) = after_name.find(')') else {
            result.push_str(&rest[start..]);
            return result;
        };

        result.push('[');
        result.push_str(&after[..name_end]);
        result.push_str("](yfm-file:");
        result.push_str(&after_name[1..source_end]);
        result.push(')');

        rest = &after_name[source_end + 1..];
        // Атрибуты роли: `{type="application/pdf"}`. Их показывает не текст,
        // а превью файла.
        if let Some(next) = skip_braces(rest) {
            rest = next;
        }
    }

    result.push_str(rest);
    result
}

/// Убирает атрибуты `{key=value}` сразу после ссылки или картинки.
fn strip_attributes(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(position) = rest.find("){") {
        let after = &rest[position + 2..];
        let Some(end) = after.find('}') else {
            break;
        };

        if looks_like_attributes(&after[..end]) {
            // Оставляем закрывающую скобку адреса, атрибуты выбрасываем.
            result.push_str(&rest[..position + 1]);
            rest = &after[end + 1..];
        } else {
            result.push_str(&rest[..position + 2]);
            rest = after;
        }
    }

    result.push_str(rest);
    result
}

/// Пропускает `{…}`, если оно начинается сразу с текущего места.
fn skip_braces(text: &str) -> Option<&str> {
    let after = text.strip_prefix('{')?;
    let end = after.find('}')?;
    Some(&after[end + 1..])
}

/// Похоже ли содержимое скобок на атрибуты YFM, а не на обычный текст.
///
/// Атрибуты — это только пары `ключ=значение`; скобки вокруг произвольного
/// текста трогать нельзя.
fn looks_like_attributes(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && text.split_whitespace().all(|part| {
            part.split_once('=').is_some_and(|(key, value)| {
                !key.is_empty()
                    && !value.is_empty()
                    && key.chars().all(|symbol| {
                        symbol.is_ascii_alphanumeric() || symbol == '-' || symbol == '_'
                    })
            })
        })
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
            Block::Cut { title, content } => {
                collect_inline_images(title, sources);
                collect_images(content, sources);
            }
            Block::DesignBlock { content, .. } => collect_images(content, sources),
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
            Inline::Text(_) | Inline::Code(_) | Inline::File { .. } | Inline::LineBreak => {}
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
    File { source: String },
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
            Wrap::File { source } => Inline::File {
                source,
                name: plain_text(&parts),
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
            Tag::Link { dest_url, .. } => {
                if let Some(source) = dest_url.strip_prefix("yfm-file:") {
                    self.open(Wrap::File {
                        source: source.to_owned(),
                    });
                } else {
                    self.open(Wrap::Link {
                        url: dest_url.to_string(),
                    });
                }
            }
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
                    wrap: Wrap::Link { .. } | Wrap::File { .. } | Wrap::Image { .. },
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

/// Текст строчных элементов без оформления: подписи ссылок и карточек файлов.
pub fn plain_text(inlines: &[Inline]) -> String {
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
            Inline::File { name, .. } => text.push_str(name),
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
    fn real_tracker_table_has_a_row_label_column() {
        // Так выглядит таблица в задаче BACKEND-1363: заголовок начинается
        // с двух черт, поэтому его первая ячейка — пустой угол, а в теле
        // в этой колонке стоят названия строк.
        let source = "||Первый прогон (126663)|Повтор (127404)|\n\
                      |:---|:---|:---|\n\
                      |Сид генератора|8961979815102038444|4871915574179086158|";
        let parsed = blocks(parse(source));
        let Block::Table(rows) = &parsed[0] else {
            panic!("ожидалась таблица");
        };

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].len(), 3);
        assert_eq!(rows[1].len(), 3);
        assert!(rows[0][0].is_empty(), "угол заголовка пустой");
        assert_eq!(rows[0][1], text("Первый прогон (126663)"));
        assert_eq!(rows[1][0], text("Сид генератора"));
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
    fn block_with_cut_is_parsed_and_cut_title_keeps_markdown() {
        let source = "{% block padding=s border=dashed %}\n\n\
                      {% cut \"**Причина.** `foo`\" %}\n\n\
                      Текст внутри ката.\n\n\
                      {% endcut %}\n\n\
                      {% endblock %}";
        let parsed = blocks(parse(source));

        let [Block::DesignBlock { style, content }] = parsed.as_slice() else {
            panic!("ожидался блок оформления: {parsed:?}");
        };
        assert_eq!(style.padding, 8);
        assert_eq!(style.border, BlockBorder::Dashed);
        assert_eq!(style.border_size, 1);
        assert_eq!(style.align, BlockAlign::Left);
        assert_eq!(style.width, None);

        let [Block::Cut { title, content }] = content.as_slice() else {
            panic!("внутри блока ожидался кат");
        };
        assert_eq!(
            title,
            &vec![
                Inline::Bold(text("Причина.")),
                Inline::Text(" ".to_owned()),
                Inline::Code("foo".to_owned()),
            ]
        );
        assert_eq!(content, &vec![Block::Paragraph(text("Текст внутри ката."))]);
    }

    #[test]
    fn block_style_reads_all_documented_attributes() {
        let source = "{% block align=center width=600 padding=m border=solid borderSize=l borderColor=warning %}\n\
                      Текст\n\
                      {% endblock %}";
        let parsed = blocks(parse(source));
        let [Block::DesignBlock { style, .. }] = parsed.as_slice() else {
            panic!("ожидался блок оформления");
        };

        assert_eq!(style.align, BlockAlign::Center);
        assert_eq!(style.width, Some(600));
        assert_eq!(style.padding, 12);
        assert_eq!(style.border, BlockBorder::Solid);
        assert_eq!(style.border_size, 6);
        assert_eq!(style.border_color, BlockBorderColor::Warning);
    }

    #[test]
    fn cut_without_block_and_multiple_cuts() {
        let source = "{% cut \"Первый\" %}\n\nодин\n\n{% endcut %}\n\n\
                      {% cut \"Второй\" %}\n\nдва\n\n{% endcut %}";
        let parsed = blocks(parse(source));
        assert_eq!(parsed.len(), 2);
        assert!(matches!(&parsed[0], Block::Cut { title, .. } if title == &text("Первый")));
        assert!(matches!(&parsed[1], Block::Cut { title, .. } if title == &text("Второй")));
    }

    #[test]
    fn directives_inside_code_fence_stay_code() {
        let source = "```yfm\n{% cut \"не кат\" %}\n{% endcut %}\n```";
        let parsed = blocks(parse(source));
        let [Block::Code(code)] = parsed.as_slice() else {
            panic!("ожидался блок кода: {parsed:?}");
        };
        assert!(code.contains("{% cut \"не кат\" %}"));
        assert!(code.contains("{% endcut %}"));
    }

    #[test]
    fn yfm_normalization_does_not_touch_code() {
        let source = "```\n\
                      :file[лог](https://example/log){type=\"text/plain\"}\n\
                      ![x](https://example/a.png =400x)\n\
                      ```\n\n\
                      `[текст](https://example/){target=_blank}` и `a&nbsp;b`";
        let parsed = blocks(parse(source));
        let [Block::Code(code), Block::Paragraph(inline), ..] = parsed.as_slice() else {
            panic!("ожидались блок кода и абзац: {parsed:?}");
        };
        assert_eq!(
            code,
            ":file[лог](https://example/log){type=\"text/plain\"}\n\
             ![x](https://example/a.png =400x)"
        );
        let codes: Vec<&str> = inline
            .iter()
            .filter_map(|part| match part {
                Inline::Code(code) => Some(code.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            codes,
            ["[текст](https://example/){target=_blank}", "a&nbsp;b"],
            "inline-код показывается как написан"
        );
    }

    #[test]
    fn yfm_normalization_does_not_touch_indented_code() {
        let source = "Пример:\n\n    :file[лог](https://example/log){type=\"text/plain\"}";
        let parsed = blocks(parse(source));
        let Some(Block::Code(code)) = parsed.last() else {
            panic!("ожидался блок кода: {parsed:?}");
        };
        assert_eq!(code, ":file[лог](https://example/log){type=\"text/plain\"}");
    }

    #[test]
    fn inline_directive_text_is_not_a_block() {
        let parsed = blocks(parse("Текст {% cut \"не кат\" %} и `{% endblock %}`"));
        assert!(!parsed
            .iter()
            .any(|block| matches!(block, Block::Cut { .. } | Block::DesignBlock { .. })));
        let Block::Paragraph(content) = &parsed[0] else {
            panic!("ожидался абзац");
        };
        let rendered = plain_text(content);
        assert!(rendered.contains("{% cut"));
        assert!(rendered.contains("{% endblock %}"));
    }

    #[test]
    fn unknown_directive_stays_text() {
        let parsed = blocks(parse(
            "{% note info \"Подсказка\" %}\n\nтекст\n\n{% endnote %}",
        ));
        assert!(!parsed
            .iter()
            .any(|block| matches!(block, Block::Cut { .. } | Block::DesignBlock { .. })));
        let rendered: String = parsed
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(content) => Some(plain_text(content)),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(rendered.contains("{% note info"));
        assert!(rendered.contains("{% endnote %}"));
    }

    #[test]
    fn unclosed_cut_keeps_its_content() {
        let parsed = blocks(parse("до\n\n{% cut \"обрыв\" %}\n\nвнутри"));
        let Some(Block::Cut { content, .. }) = parsed.last() else {
            panic!("незакрытый кат всё равно должен быть катом: {parsed:?}");
        };
        assert_eq!(content, &vec![Block::Paragraph(text("внутри"))]);
    }

    #[test]
    fn images_inside_cut_are_collected() {
        let document = parse(
            "{% cut \"схема\" %}\n\n![схема](/ajax/v2/attachments/1311?inline=true =400x)\n\n{% endcut %}",
        );
        assert_eq!(
            document.image_sources(),
            vec!["/ajax/v2/attachments/1311?inline=true".to_owned()]
        );
    }

    #[test]
    fn cut_title_handles_escaped_quotes() {
        let parsed = blocks(parse(
            "{% cut \"Заголовок \\\"в кавычках\\\"\" %}\n\nтекст\n\n{% endcut %}",
        ));
        let [Block::Cut { title, .. }] = parsed.as_slice() else {
            panic!("ожидался кат");
        };
        assert_eq!(title, &text("Заголовок \"в кавычках\""));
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
    fn file_role_becomes_a_file() {
        let parsed = blocks(parse(
            ":file[BACKEND-1243-thinning.pdf](/ajax/v2/attachments/6424?inline=true){type=\"application/pdf\"}",
        ));
        assert_eq!(
            parsed,
            vec![Block::Paragraph(vec![Inline::File {
                source: "/ajax/v2/attachments/6424?inline=true".to_owned(),
                name: "BACKEND-1243-thinning.pdf".to_owned(),
            }])]
        );
    }

    #[test]
    fn text_that_only_resembles_a_file_role_is_not_duplicated() {
        let parsed = blocks(parse("до :file[имя] после"));
        assert_eq!(
            parsed,
            vec![Block::Paragraph(vec![Inline::Text(
                "до :file[имя] после".to_owned()
            )])]
        );
    }

    #[test]
    fn inline_code_with_three_backticks_does_not_open_a_fence() {
        let parsed = blocks(parse(
            "```код```\n\n{% cut \"обрыв\" %}\n\nвнутри\n\n{% endcut %}",
        ));
        assert!(
            parsed
                .iter()
                .any(|block| matches!(block, Block::Cut { .. })),
            "после inline-кода кат должен остаться катом: {parsed:?}"
        );
    }

    #[test]
    fn link_attributes_are_not_text() {
        let parsed = blocks(parse(
            "[В ответ на](https://tracker.yandex.ru/agile/board/63){data-quotelink=true}",
        ));
        assert_eq!(
            parsed,
            vec![Block::Paragraph(vec![Inline::Link {
                url: "https://tracker.yandex.ru/agile/board/63".to_owned(),
                content: text("В ответ на"),
            }])]
        );
    }

    #[test]
    fn braces_that_are_not_attributes_stay() {
        let parsed = blocks(parse("[ссылка](https://example/){обычный текст}"));
        let Block::Paragraph(content) = &parsed[0] else {
            panic!("ожидался абзац");
        };
        assert_eq!(content.len(), 2, "текст в скобках не выброшен");
        assert_eq!(content[1], Inline::Text("{обычный текст}".to_owned()));
    }

    #[test]
    fn non_breaking_space_is_not_text() {
        // Абзац из одного `&nbsp;` — это отступ, а не текст «&nbsp;».
        assert!(blocks(parse("&nbsp;")).is_empty());
        assert_eq!(
            blocks(parse("до&nbsp;после")),
            vec![Block::Paragraph(text("до\u{a0}после"))]
        );
    }

    #[test]
    fn file_role_without_attachment_stays_a_link_target() {
        let parsed = blocks(parse(":file[схема.pdf](https://example/scheme.pdf)"));
        assert_eq!(
            parsed,
            vec![Block::Paragraph(vec![Inline::File {
                source: "https://example/scheme.pdf".to_owned(),
                name: "схема.pdf".to_owned(),
            }])]
        );
    }

    #[test]
    fn link_to_an_attachment_is_still_a_link_here() {
        // Решает ли интерфейс, что ссылка ведёт на вложение, зависит от
        // списка вложений задачи: в разборе текста его нет.
        let parsed = blocks(parse("[лог](/ajax/v2/attachments/1?inline=true)"));
        assert!(matches!(
            &parsed[0],
            Block::Paragraph(content)
                if matches!(&content[0], Inline::Link { url, .. } if url.contains("attachments"))
        ));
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
