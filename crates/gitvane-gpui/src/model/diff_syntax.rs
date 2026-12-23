use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use gitvane_core::issue_references::{IssueReference, parse_issue_references};
use gpui_base::input::Rope;
use gpui_component::highlighter::{LanguageRegistry, SyntaxHighlighter};
use shared_types::{DiffHunk, DiffLine, DiffLineOrigin, DiffSide};

use crate::theme;

const LINE_BYTES_LIMIT: usize = 4096;
const LINE_TOKENS_LIMIT: usize = 256;
const REPLACEMENT_LINES_LIMIT: usize = 32;

pub type SyntaxLanguage = &'static str;

const FILE_NAMES: [(&str, SyntaxLanguage); 4] = [
    ("makefile", "make"),
    ("gnumakefile", "make"),
    ("makefile.am", "make"),
    ("makefile.in", "make"),
];

const EXTENSIONS: [(&str, SyntaxLanguage); 39] = [
    ("ts", "typescript"),
    ("mts", "typescript"),
    ("cts", "typescript"),
    ("tsx", "tsx"),
    ("js", "javascript"),
    ("jsx", "javascript"),
    ("mjs", "javascript"),
    ("cjs", "javascript"),
    ("rs", "rust"),
    ("json", "json"),
    ("toml", "toml"),
    ("yaml", "yaml"),
    ("yml", "yaml"),
    ("cs", "csharp"),
    ("md", "markdown"),
    ("markdown", "markdown"),
    ("py", "python"),
    ("pyi", "python"),
    ("sh", "bash"),
    ("bash", "bash"),
    ("zsh", "bash"),
    ("css", "css"),
    ("html", "html"),
    ("htm", "html"),
    ("go", "go"),
    ("c", "c"),
    ("h", "c"),
    ("cc", "cpp"),
    ("cpp", "cpp"),
    ("cxx", "cpp"),
    ("hpp", "cpp"),
    ("hh", "cpp"),
    ("hxx", "cpp"),
    ("csx", "csharp"),
    ("jsonc", "json"),
    ("scss", "css"),
    ("mdx", "markdown"),
    ("mk", "make"),
    ("make", "make"),
];

pub const CAPTURE_KINDS: [(&str, SyntaxKind); 26] = [
    ("function.macro", SyntaxKind::Macro),
    ("type.interface", SyntaxKind::Interface),
    ("type.builtin", SyntaxKind::Keyword),
    ("constant.builtin", SyntaxKind::Keyword),
    ("variable.builtin", SyntaxKind::Keyword),
    ("keyword", SyntaxKind::Keyword),
    ("boolean", SyntaxKind::Keyword),
    ("conditional", SyntaxKind::Keyword),
    ("repeat", SyntaxKind::Keyword),
    ("include", SyntaxKind::Keyword),
    ("type", SyntaxKind::Type),
    ("constructor", SyntaxKind::Type),
    ("function", SyntaxKind::Function),
    ("exception", SyntaxKind::Function),
    ("constant", SyntaxKind::Constant),
    ("label", SyntaxKind::Label),
    ("title", SyntaxKind::Keyword),
    ("string", SyntaxKind::String),
    ("text.literal", SyntaxKind::String),
    ("link_uri", SyntaxKind::String),
    ("escape", SyntaxKind::String),
    ("number", SyntaxKind::Number),
    ("comment", SyntaxKind::Comment),
    ("property", SyntaxKind::Property),
    ("attribute", SyntaxKind::Attribute),
    ("tag", SyntaxKind::Tag),
];

pub const EMBEDDED_CAPTURE: &str = "embedded";

thread_local! {
    static HIGHLIGHTERS: RefCell<HashMap<SyntaxLanguage, SyntaxHighlighter>> =
        RefCell::new(HashMap::new());
    static FAILURES: RefCell<Vec<SyntaxFailure>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxFailure {
    UnresolvedLanguage(SyntaxLanguage),
    Oversize(SyntaxLanguage),
    UnbuildableTheme,
}

pub fn record_syntax_failure(failure: SyntaxFailure) {
    FAILURES.with_borrow_mut(|failures| {
        if !failures.contains(&failure) {
            failures.push(failure);
        }
    });
}

pub fn take_syntax_failures() -> Vec<SyntaxFailure> {
    FAILURES.with_borrow_mut(std::mem::take)
}

fn language_resolves(language: SyntaxLanguage) -> bool {
    LanguageRegistry::singleton().language(language).is_some_and(|config| config.has_grammar())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntaxKind {
    Keyword,
    String,
    Number,
    Comment,
    Type,
    Interface,
    Function,
    Macro,
    Property,
    Attribute,
    Tag,
    Constant,
    Label,
}

impl SyntaxKind {
    pub const ALL: [Self; 13] = [
        Self::Keyword,
        Self::String,
        Self::Number,
        Self::Comment,
        Self::Type,
        Self::Interface,
        Self::Function,
        Self::Macro,
        Self::Property,
        Self::Attribute,
        Self::Tag,
        Self::Constant,
        Self::Label,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::String => "string",
            Self::Number => "number",
            Self::Comment => "comment",
            Self::Type => "type",
            Self::Interface => "interface",
            Self::Function => "function",
            Self::Macro => "macro",
            Self::Property => "property",
            Self::Attribute => "attribute",
            Self::Tag => "tag",
            Self::Constant => "constant",
            Self::Label => "label",
        }
    }

    fn of_capture(name: &str) -> Option<Self> {
        CAPTURE_KINDS
            .iter()
            .find(|(prefix, _)| {
                name.strip_prefix(prefix)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            })
            .map(|(_, kind)| *kind)
    }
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

#[derive(Debug, PartialEq, Eq)]
struct SideSyntax {
    language: SyntaxLanguage,
    text: String,
    lines: Vec<Range<usize>>,
    ranges: OnceLock<Vec<Vec<SyntaxRange>>>,
}

impl SideSyntax {
    fn new<'a>(language: SyntaxLanguage, lines: impl Iterator<Item = Cow<'a, str>>) -> Self {
        let mut text = String::new();
        let mut spans = Vec::new();
        for line in lines {
            let start = text.len();
            text.push_str(&line);
            spans.push(start..text.len());
            text.push('\n');
        }
        Self { language, text, lines: spans, ranges: OnceLock::new() }
    }

    fn line(&self, index: usize) -> &[SyntaxRange] {
        self.ranges.get_or_init(|| self.highlight())[index].as_slice()
    }

    fn highlight(&self) -> Vec<Vec<SyntaxRange>> {
        if self.text.len() > theme::SYNTAX_SIDE_BYTES_LIMIT {
            record_syntax_failure(SyntaxFailure::Oversize(self.language));
            return vec![Vec::new(); self.lines.len()];
        }
        let mut captures = HIGHLIGHTERS.with_borrow_mut(|cache| {
            cache
                .entry(self.language)
                .or_insert_with(|| SyntaxHighlighter::new(self.language))
                .capture_names(&Rope::from_str(&self.text))
        });
        captures.sort_by_key(|(range, _)| (range.start, Reverse(range.end)));
        let mut kinds: Vec<Option<SyntaxKind>> = vec![None; self.text.len()];
        for (range, name) in captures {
            let kind = SyntaxKind::of_capture(&name);
            if kind.is_some() || name == EMBEDDED_CAPTURE {
                kinds[range.start.min(self.text.len())..range.end.min(self.text.len())].fill(kind);
            }
        }
        self.lines
            .iter()
            .map(|line| {
                if line.len() > LINE_BYTES_LIMIT {
                    return Vec::new();
                }
                let mut offset = 0;
                kinds[line.clone()]
                    .chunk_by(|left, right| left == right)
                    .filter_map(|chunk| {
                        let range = offset..offset + chunk.len();
                        offset = range.end;
                        chunk[0].map(|kind| SyntaxRange { range, kind })
                    })
                    .take(LINE_TOKENS_LIMIT)
                    .collect()
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSyntax(Arc<SideSyntax>);

impl SourceSyntax {
    pub fn parse(language: SyntaxLanguage, text: &str) -> Option<Self> {
        if text.len() > theme::SYNTAX_SIDE_BYTES_LIMIT || !language_resolves(language) {
            return None;
        }
        let side = SideSyntax::new(language, text.lines().map(Cow::Borrowed));
        side.ranges.get_or_init(|| side.highlight());
        Some(Self(Arc::new(side)))
    }
}

#[derive(Debug, Clone)]
struct TextCache<T>(OnceLock<Arc<(String, Vec<T>)>>);

impl<T> Default for TextCache<T> {
    fn default() -> Self {
        Self(OnceLock::new())
    }
}

impl<T> PartialEq for TextCache<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<T> Eq for TextCache<T> {}

impl<T: Clone> TextCache<T> {
    fn of(&self, text: &str, compute: impl Fn() -> Vec<T>) -> Cow<'_, [T]> {
        let (cached, values) = &**self.0.get_or_init(|| Arc::new((text.to_owned(), compute())));
        if cached == text { Cow::Borrowed(values) } else { Cow::Owned(compute()) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Emphasis {
    side: Option<(Arc<SideSyntax>, usize)>,
    old_side: Option<(Arc<SideSyntax>, usize)>,
    shifted: Option<Arc<(SyntaxLanguage, Vec<SyntaxRange>)>>,
    pub changed: Option<Range<usize>>,
    runs: TextCache<TextRun>,
    comments: TextCache<IssueReference>,
}

impl Emphasis {
    pub fn with_changed(self, changed: Option<Range<usize>>) -> Self {
        Self { changed, runs: TextCache::default(), ..self }
    }

    pub(super) fn sourced(&self, source: &SourceSyntax, line: u32, text: &str) -> Option<Self> {
        let index = usize::try_from(line).ok()?.checked_sub(1)?;
        let span = source.0.lines.get(index)?.clone();
        (source.0.text.get(span)? == text).then(|| Self {
            side: Some((Arc::clone(&source.0), index)),
            old_side: None,
            shifted: None,
            changed: self.changed.clone(),
            runs: TextCache::default(),
            comments: TextCache::default(),
        })
    }

    pub(super) fn sourced_tabbed(
        &self,
        source: &SourceSyntax,
        line: u32,
        raw: &str,
    ) -> Option<Self> {
        let index = usize::try_from(line).ok()?.checked_sub(1)?;
        let span = source.0.lines.get(index)?.clone();
        (source.0.text.get(span)? == raw).then(|| Self {
            side: None,
            old_side: None,
            shifted: Some(Arc::new((
                source.0.language,
                tab_shifted(source.0.line(index), raw, theme::DIFF_TAB_WIDTH),
            ))),
            changed: self.changed.clone(),
            runs: TextCache::default(),
            comments: TextCache::default(),
        })
    }

    pub fn on_old_side(&self) -> Self {
        Self {
            side: self.old_side.clone(),
            old_side: None,
            shifted: None,
            changed: self.changed.clone(),
            runs: TextCache::default(),
            comments: TextCache::default(),
        }
    }

    pub fn language(&self) -> Option<SyntaxLanguage> {
        if let Some(shifted) = &self.shifted {
            return Some(shifted.0);
        }
        self.side.as_ref().map(|(side, _)| side.language)
    }

    pub fn syntax(&self) -> &[SyntaxRange] {
        if let Some(shifted) = &self.shifted {
            return &shifted.1;
        }
        match &self.side {
            Some((side, index)) => side.line(*index),
            None => &[],
        }
    }

    pub fn comment_references(&self, text: &str) -> Cow<'_, [IssueReference]> {
        self.comments.of(text, || {
            let comments: Vec<&Range<usize>> = self
                .syntax()
                .iter()
                .filter(|entry| entry.kind == SyntaxKind::Comment)
                .map(|entry| &entry.range)
                .collect();
            if comments.is_empty() {
                return Vec::new();
            }
            parse_issue_references(text)
                .into_iter()
                .filter(|reference| {
                    comments.iter().any(|comment| {
                        comment.start <= reference.range.start && comment.end >= reference.range.end
                    })
                })
                .collect()
        })
    }
}

pub fn text_emphases<'a>(
    language: Option<SyntaxLanguage>,
    texts: impl Iterator<Item = &'a str>,
) -> Vec<Emphasis> {
    let texts: Vec<Cow<str>> = texts.map(Cow::Borrowed).collect();
    let Some(language) = language else {
        return vec![Emphasis::default(); texts.len()];
    };
    if !language_resolves(language) {
        record_syntax_failure(SyntaxFailure::UnresolvedLanguage(language));
        return vec![Emphasis::default(); texts.len()];
    }
    let count = texts.len();
    let side = Arc::new(SideSyntax::new(language, texts.into_iter()));
    (0..count)
        .map(|index| Emphasis { side: Some((Arc::clone(&side), index)), ..Emphasis::default() })
        .collect()
}

pub fn syntax_emphases(
    language: Option<SyntaxLanguage>,
    lines: &[DiffLine],
    text: fn(&DiffLine) -> Cow<'_, str>,
) -> Vec<Emphasis> {
    let Some(language) = language else {
        return vec![Emphasis::default(); lines.len()];
    };
    if !language_resolves(language) {
        record_syntax_failure(SyntaxFailure::UnresolvedLanguage(language));
        return vec![Emphasis::default(); lines.len()];
    }
    let removed = Arc::new(SideSyntax::new(
        language,
        lines.iter().filter(|line| line.origin != DiffLineOrigin::Addition).map(text),
    ));
    let added = Arc::new(SideSyntax::new(
        language,
        lines.iter().filter(|line| line.origin != DiffLineOrigin::Deletion).map(text),
    ));
    let (mut old, mut new) = (0, 0);
    lines
        .iter()
        .map(|line| {
            let (side, old_side) = match line.origin {
                DiffLineOrigin::Deletion => {
                    old += 1;
                    (Some((Arc::clone(&removed), old - 1)), None)
                }
                DiffLineOrigin::Addition => {
                    new += 1;
                    (Some((Arc::clone(&added), new - 1)), None)
                }
                DiffLineOrigin::Context => {
                    old += 1;
                    new += 1;
                    (Some((Arc::clone(&added), new - 1)), Some((Arc::clone(&removed), old - 1)))
                }
            };
            Emphasis { side, old_side, ..Emphasis::default() }
        })
        .collect()
}

fn tab_shifted(ranges: &[SyntaxRange], raw: &str, tab_width: usize) -> Vec<SyntaxRange> {
    let mut map = Vec::with_capacity(raw.len() + 1);
    let mut expanded = 0usize;
    for byte in raw.bytes() {
        map.push(expanded);
        expanded += if byte == b'\t' { tab_width } else { 1 };
    }
    map.push(expanded);
    ranges
        .iter()
        .filter_map(|entry| {
            let start = *map.get(entry.range.start)?;
            let end = *map.get(entry.range.end)?;
            Some(SyntaxRange { range: start..end, kind: entry.kind })
        })
        .collect()
}

fn apply_cached_sources(
    lines: &[DiffLine],
    base: Vec<Emphasis>,
    sources: [Option<SourceSyntax>; 2],
) -> (Vec<Emphasis>, bool) {
    let mut changed = false;
    let applied = lines
        .iter()
        .zip(base)
        .map(|(line, emphasis)| {
            let side =
                if line.origin == DiffLineOrigin::Deletion { DiffSide::Old } else { DiffSide::New };
            let lineno = match side {
                DiffSide::Old => line.old_lineno,
                DiffSide::New => line.new_lineno,
            };
            let source = match side {
                DiffSide::Old => sources[0].clone(),
                DiffSide::New => sources[1].clone(),
            };
            let raw = line.content.trim_end_matches(['\r', '\n']);
            match lineno
                .zip(source)
                .and_then(|(lineno, source)| emphasis.sourced_tabbed(&source, lineno, raw))
            {
                Some(sourced) if sourced != emphasis => {
                    changed = true;
                    sourced
                }
                _ => emphasis,
            }
        })
        .collect();
    (applied, changed)
}

pub fn sourced_emphases(
    language: Option<SyntaxLanguage>,
    lines: &[DiffLine],
    text: fn(&DiffLine) -> Cow<'_, str>,
    mut whole_file: impl FnMut(SyntaxLanguage, DiffSide) -> Option<SourceSyntax>,
) -> Vec<Emphasis> {
    let fallback = syntax_emphases(language, lines, text);
    let Some(language) = language else {
        return fallback;
    };
    let sources = [whole_file(language, DiffSide::Old), whole_file(language, DiffSide::New)];
    apply_cached_sources(lines, fallback, sources).0
}

pub fn recolor_sourced(
    lines: &[DiffLine],
    emphases: Vec<Emphasis>,
    sources: [Option<SourceSyntax>; 2],
) -> Option<Vec<Emphasis>> {
    let (applied, changed) = apply_cached_sources(lines, emphases, sources);
    changed.then_some(applied)
}

pub fn syntax_language(path: &str) -> Option<SyntaxLanguage> {
    let name = path.rsplit('/').next()?;
    FILE_NAMES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .or_else(|| {
            let (_, extension) = name.rsplit_once('.')?;
            EXTENSIONS.iter().find(|(known, _)| known.eq_ignore_ascii_case(extension))
        })
        .map(|(_, language)| *language)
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

fn word_tokens(text: &str) -> Option<Vec<Range<usize>>> {
    if text.len() > LINE_BYTES_LIMIT {
        return None;
    }
    let mut tokens = Vec::new();
    let mut cursor = 0;
    while let Some(character) = first_char(text, cursor) {
        if tokens.len() == LINE_TOKENS_LIMIT {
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

pub fn text_runs<'a>(text: &str, emphasis: &'a Emphasis) -> Cow<'a, [TextRun]> {
    emphasis.runs.of(text, || compute_runs(text, emphasis))
}

fn compute_runs(text: &str, emphasis: &Emphasis) -> Vec<TextRun> {
    let syntax = emphasis.syntax();
    let mut bounds = vec![0, text.len()];
    let ranges = syntax.iter().map(|entry| &entry.range).chain(emphasis.changed.as_ref());
    for range in ranges {
        bounds
            .extend([range.start, range.end].into_iter().filter(|at| *at > 0 && *at < text.len()));
    }
    bounds.sort_unstable();
    bounds.dedup();
    let mut from = 0;
    bounds
        .windows(2)
        .map(|pair| {
            let range = pair[0]..pair[1];
            from +=
                syntax[from..].iter().take_while(|entry| entry.range.end <= range.start).count();
            let token = syntax[from..]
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
