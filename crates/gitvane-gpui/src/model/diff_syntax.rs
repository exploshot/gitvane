use std::ops::Range;
use std::sync::{Arc, OnceLock};

use shared_types::{DiffHunk, DiffLineOrigin};

const LINE_BYTES_LIMIT: usize = 4096;
const WORD_TOKENS_LIMIT: usize = 256;
const SYNTAX_TOKENS_LIMIT: usize = 256;
const REPLACEMENT_LINES_LIMIT: usize = 32;
const LINE_COMMENT: &str = "//";
const BLOCK_COMMENT_OPEN: &str = "/*";
const BLOCK_COMMENT_CLOSE: &str = "*/";
const CONFIG_COMMENT: char = '#';
const REGEX_LEAD_CHARS: &str = "(,=:[!&|?{};+-*%<>~^";
const REGEX_LEAD_WORDS: [&str; 3] = ["return", "typeof", "case"];
const BACKSLASH: char = '\\';
const DOUBLE_QUOTE: char = '"';
const SINGLE_QUOTE: char = '\'';
const BACKTICK: char = '`';
const SLASH: char = '/';
const NUMBER_SUFFIX_LEADS: [char; 3] = ['u', 'i', 'f'];
const NUMBER_SUFFIX_WIDTHS: [&str; 6] = ["8", "16", "32", "64", "128", "size"];

const EXTENSIONS: [(&str, SyntaxLanguage); 13] = [
    ("ts", SyntaxLanguage::JavaScript),
    ("mts", SyntaxLanguage::JavaScript),
    ("cts", SyntaxLanguage::JavaScript),
    ("tsx", SyntaxLanguage::JavaScript),
    ("js", SyntaxLanguage::JavaScript),
    ("jsx", SyntaxLanguage::JavaScript),
    ("mjs", SyntaxLanguage::JavaScript),
    ("cjs", SyntaxLanguage::JavaScript),
    ("rs", SyntaxLanguage::Rust),
    ("json", SyntaxLanguage::Json),
    ("toml", SyntaxLanguage::Config),
    ("yaml", SyntaxLanguage::Config),
    ("yml", SyntaxLanguage::Config),
];

const JAVASCRIPT_KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "from",
    "function",
    "if",
    "implements",
    "import",
    "in",
    "instanceof",
    "interface",
    "let",
    "new",
    "null",
    "of",
    "private",
    "protected",
    "public",
    "readonly",
    "return",
    "satisfies",
    "static",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "type",
    "typeof",
    "undefined",
    "var",
    "void",
    "while",
    "yield",
    "abstract",
    "any",
    "boolean",
    "declare",
    "keyof",
    "namespace",
    "never",
    "number",
    "string",
    "unknown",
];
const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub",
    "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "union",
    "unsafe", "use", "where", "while",
];
const LITERAL_KEYWORDS: &[&str] = &["true", "false", "null"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLanguage {
    JavaScript,
    Rust,
    Json,
    Config,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxKind {
    Keyword,
    String,
    Number,
    Comment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxRange {
    pub range: Range<usize>,
    pub kind: SyntaxKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextRun {
    pub range: Range<usize>,
    pub syntax: Option<SyntaxKind>,
    pub changed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Emphasis {
    language: Option<SyntaxLanguage>,
    syntax: Arc<OnceLock<Vec<SyntaxRange>>>,
    pub changed: Option<Range<usize>>,
}

impl Emphasis {
    pub fn highlighted(language: Option<SyntaxLanguage>, changed: Option<Range<usize>>) -> Self {
        Self { language, syntax: Arc::default(), changed }
    }

    pub fn syntax(&self, text: &str) -> &[SyntaxRange] {
        self.syntax.get_or_init(|| match self.language {
            Some(language) => syntax_ranges(text, language),
            None => Vec::new(),
        })
    }
}

impl SyntaxLanguage {
    fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::JavaScript => JAVASCRIPT_KEYWORDS,
            Self::Rust => RUST_KEYWORDS,
            Self::Json | Self::Config => LITERAL_KEYWORDS,
        }
    }

    fn is_code(self) -> bool {
        matches!(self, Self::JavaScript | Self::Rust)
    }
}

pub fn syntax_language(path: &str) -> Option<SyntaxLanguage> {
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    EXTENSIONS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(extension))
        .map(|(_, language)| *language)
}

fn is_word_start(character: char) -> bool {
    character.is_alphabetic() || character == '_' || character == '$'
}

fn is_word_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$'
}

fn first_char(text: &str, at: usize) -> Option<char> {
    text.get(at..)?.chars().next()
}

fn digits_end(text: &str, from: usize, accepts: fn(char) -> bool) -> usize {
    text[from..].find(|character| !accepts(character)).map_or(text.len(), |offset| from + offset)
}

fn is_decimal(character: char) -> bool {
    character.is_ascii_digit() || character == '_'
}

fn radix_end(text: &str, start: usize) -> Option<usize> {
    let accepts: fn(char) -> bool = match first_char(text, start + 1)? {
        'x' | 'X' => |character| character.is_ascii_hexdigit() || character == '_',
        'b' | 'B' => |character| matches!(character, '0' | '1' | '_'),
        'o' | 'O' => |character| matches!(character, '0'..='7' | '_'),
        _ => return None,
    };
    let end = digits_end(text, start + 2, accepts);
    (end > start + 2).then_some(end)
}

fn fraction_end(text: &str, at: usize) -> usize {
    let digit_follows = text.get(at + 1..).and_then(|rest| rest.chars().next());
    match (first_char(text, at), digit_follows) {
        (Some('.'), Some(next)) if next.is_ascii_digit() => digits_end(text, at + 1, is_decimal),
        _ => at,
    }
}

fn exponent_end(text: &str, at: usize) -> usize {
    if !matches!(first_char(text, at), Some('e' | 'E')) {
        return at;
    }
    let sign = usize::from(matches!(first_char(text, at + 1), Some('+' | '-')));
    match first_char(text, at + 1 + sign) {
        Some(digit) if digit.is_ascii_digit() => digits_end(text, at + 1 + sign, is_decimal),
        _ => at,
    }
}

fn at_boundary(text: &str, at: usize) -> bool {
    !first_char(text, at).is_some_and(is_word_part)
}

fn suffix_len(text: &str, at: usize) -> usize {
    let lead_len = 1;
    let tail = at + lead_len;
    let lead = first_char(text, at).filter(|lead| NUMBER_SUFFIX_LEADS.contains(lead));
    lead.into_iter()
        .flat_map(|_| NUMBER_SUFFIX_WIDTHS)
        .filter(|width| {
            text.get(tail..).is_some_and(|rest| rest.starts_with(width))
                && at_boundary(text, tail + width.len())
        })
        .map(|width| lead_len + width.len())
        .take(1)
        .sum()
}

fn number_end(text: &str, start: usize) -> Option<usize> {
    if !first_char(text, start)?.is_ascii_digit() {
        return None;
    }
    let end = match radix_end(text, start) {
        Some(end) => end,
        None => {
            let whole = digits_end(text, start, is_decimal);
            exponent_end(text, fraction_end(text, whole))
        }
    };
    let end = end + suffix_len(text, end);
    at_boundary(text, end).then_some(end)
}

fn string_end(text: &str, start: usize, quote: char) -> Option<usize> {
    let mut characters = text[start + quote.len_utf8()..].char_indices();
    let base = start + quote.len_utf8();
    while let Some((offset, character)) = characters.next() {
        match character {
            '\r' | '\n' => return None,
            BACKSLASH => {
                characters.next();
            }
            closing if closing == quote => return Some(base + offset + quote.len_utf8()),
            _ => {}
        }
    }
    None
}

fn opens_string(language: SyntaxLanguage, character: char) -> bool {
    match character {
        DOUBLE_QUOTE => true,
        SINGLE_QUOTE => language != SyntaxLanguage::Json,
        BACKTICK => language == SyntaxLanguage::JavaScript,
        _ => false,
    }
}

fn starts_comment(text: &str, at: usize, language: SyntaxLanguage, character: char) -> bool {
    if language.is_code() {
        return text[at..].starts_with(LINE_COMMENT);
    }
    let after_space = at == 0 || text[..at].chars().next_back().is_some_and(char::is_whitespace);
    language == SyntaxLanguage::Config && character == CONFIG_COMMENT && after_space
}

fn starts_regex(text: &str, at: usize) -> bool {
    let before = text[..at].trim_end();
    let word = before.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next();
    before.chars().next_back().is_none_or(|lead| REGEX_LEAD_CHARS.contains(lead))
        || word.is_some_and(|word| REGEX_LEAD_WORDS.contains(&word))
}

pub fn syntax_ranges(text: &str, language: SyntaxLanguage) -> Vec<SyntaxRange> {
    if text.len() > LINE_BYTES_LIMIT {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut cursor = 0;
    while let Some(character) = first_char(text, cursor) {
        if ranges.len() == SYNTAX_TOKENS_LIMIT {
            return Vec::new();
        }
        let start = cursor;
        if starts_comment(text, cursor, language, character) {
            ranges.push(SyntaxRange { range: start..text.len(), kind: SyntaxKind::Comment });
            break;
        }
        let rest = &text[cursor..];
        let blocked = language.is_code()
            && (rest.starts_with(BLOCK_COMMENT_OPEN) || rest.starts_with(BLOCK_COMMENT_CLOSE));
        if blocked
            || (language == SyntaxLanguage::JavaScript
                && character == SLASH
                && starts_regex(text, cursor))
        {
            return Vec::new();
        }
        if opens_string(language, character) {
            let Some(end) = string_end(text, cursor, character) else {
                return Vec::new();
            };
            ranges.push(SyntaxRange { range: start..end, kind: SyntaxKind::String });
            cursor = end;
        } else if is_word_start(character) {
            let end = digits_end(text, cursor, is_word_part);
            if language.keywords().contains(&&text[start..end]) {
                ranges.push(SyntaxRange { range: start..end, kind: SyntaxKind::Keyword });
            }
            cursor = end;
        } else if let Some(end) = number_end(text, cursor) {
            ranges.push(SyntaxRange { range: start..end, kind: SyntaxKind::Number });
            cursor = end;
        } else {
            cursor += character.len_utf8();
        }
    }
    ranges
}

fn word_tokens(text: &str) -> Option<Vec<Range<usize>>> {
    if text.len() > LINE_BYTES_LIMIT {
        return None;
    }
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while let Some(character) = first_char(text, cursor) {
        if tokens.len() == WORD_TOKENS_LIMIT {
            return None;
        }
        let same: fn(char) -> bool = if is_word_part(character) {
            is_word_part
        } else if character.is_whitespace() {
            char::is_whitespace
        } else {
            |_| false
        };
        let end = digits_end(text, cursor + character.len_utf8(), same);
        tokens.push(cursor..end);
        cursor = end;
    }
    Some(tokens)
}

pub fn changed_word_ranges(
    before: &str,
    after: &str,
) -> (Option<Range<usize>>, Option<Range<usize>>) {
    let (Some(old), Some(new)) = (word_tokens(before), word_tokens(after)) else {
        return (None, None);
    };
    let same =
        |left: &Range<usize>, right: &Range<usize>| before[left.clone()] == after[right.clone()];
    let first = old.iter().zip(&new).take_while(|(left, right)| same(left, right)).count();
    let trailing = old[first..]
        .iter()
        .rev()
        .zip(new[first..].iter().rev())
        .take_while(|(left, right)| same(left, right))
        .count();
    let span = |tokens: &[Range<usize>]| {
        let kept = &tokens[first..tokens.len() - trailing];
        Some(kept.first()?.start..kept.last()?.end)
    };
    (span(&old), span(&new))
}

fn is_changed(origin: DiffLineOrigin) -> bool {
    origin != DiffLineOrigin::Context
}

pub fn word_emphasis(hunk: &DiffHunk) -> Vec<Option<Range<usize>>> {
    let lines = &hunk.lines;
    let text = |index: usize| lines[index].content.trim_end_matches(['\r', '\n']);
    let mut emphasis = vec![None; lines.len()];
    let mut cursor = 0;
    while cursor < lines.len() {
        if !is_changed(lines[cursor].origin) {
            cursor += 1;
            continue;
        }
        let start = cursor;
        while cursor < lines.len() && lines[cursor].origin == DiffLineOrigin::Deletion {
            cursor += 1;
        }
        let additions = cursor;
        while cursor < lines.len() && lines[cursor].origin == DiffLineOrigin::Addition {
            cursor += 1;
        }
        let (removed, added) = (additions - start, cursor - additions);
        if removed > REPLACEMENT_LINES_LIMIT || added > REPLACEMENT_LINES_LIMIT {
            continue;
        }
        for pair in 0..removed.min(added) {
            let (before, after) = changed_word_ranges(text(start + pair), text(additions + pair));
            emphasis[start + pair] = before;
            emphasis[additions + pair] = after;
        }
    }
    emphasis
}

pub fn text_runs(text: &str, emphasis: &Emphasis) -> Vec<TextRun> {
    let syntax = emphasis.syntax(text);
    let mut bounds = vec![0, text.len()];
    let ranges = syntax.iter().map(|entry| &entry.range).chain(emphasis.changed.as_ref());
    for range in ranges {
        bounds
            .extend([range.start, range.end].into_iter().filter(|at| *at > 0 && *at < text.len()));
    }
    bounds.sort_unstable();
    bounds.dedup();
    bounds
        .windows(2)
        .map(|pair| {
            let range = pair[0]..pair[1];
            let token = syntax
                .iter()
                .find(|entry| entry.range.start <= range.start && entry.range.end >= range.end);
            let changed = emphasis
                .changed
                .as_ref()
                .is_some_and(|marked| marked.start < range.end && marked.end > range.start);
            TextRun { range, syntax: token.map(|entry| entry.kind), changed }
        })
        .collect()
}
