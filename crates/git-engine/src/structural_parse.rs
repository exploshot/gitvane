use std::collections::BTreeSet;
use std::ops::{ControlFlow, Range};
use std::time::{Duration, Instant};

use shared_errors::{Error, Result};
use tree_sitter::{Language, Node, ParseOptions, Parser, Point, Tree};

pub const MAX_STRUCTURAL_BLOB_BYTES: usize = 1024 * 1024;
pub const MAX_STRUCTURAL_NODES: usize = 64_000;
pub const MAX_STRUCTURAL_DEPTH: usize = 128;

pub(crate) const MAX_STRUCTURAL_PARSE_DURATION: Duration = Duration::from_secs(2);

const SCRIPT_OPEN: &str = "<script";
const SCRIPT_CLOSE: &str = "</script>";
const TEMPLATE_OPEN: &str = "<template>";
const TEMPLATE_OPEN_PREFIX: &str = "<template";
const TEMPLATE_CLOSE: &str = "</template>";
const STYLE_OPEN: &str = "<style>";
const STYLE_CLOSE: &str = "</style>";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralLanguage {
    Rust,
    TypeScript,
    Tsx,
    Json,
    VueScript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlobSide {
    Base,
    Ours,
    Theirs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralDeclineReason {
    UnsupportedPath,
    Oversize,
    Binary,
    InvalidUtf8,
    MalformedSyntax,
    NodeBudget,
    ParseTimeout,
    Cancelled,
    DuplicateJsonKey,
    VueBoundary,
    OpaqueVueChange,
    ComparisonBudget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructuralDecline {
    pub side: Option<BlobSide>,
    pub reason: StructuralDeclineReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNode {
    pub kind: String,
    pub span: Range<usize>,
    pub parent: Option<usize>,
    pub named: bool,
    pub field: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBlob {
    pub source: Vec<u8>,
    pub parse_span: Range<usize>,
    pub nodes: Vec<ParsedNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTriplet {
    pub language: StructuralLanguage,
    pub base: ParsedBlob,
    pub ours: ParsedBlob,
    pub theirs: ParsedBlob,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralParseOutcome {
    Parsed(Box<ParsedTriplet>),
    Declined(StructuralDecline),
}

struct ParsedSource {
    blob: ParsedBlob,
    language: StructuralLanguage,
}

pub fn parse_structural_triplet(
    path: &str,
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
) -> Result<StructuralParseOutcome> {
    parse_structural_triplet_with_cancel(path, base, ours, theirs, &|| false)
}

pub fn parse_structural_triplet_with_cancel<F: Fn() -> bool>(
    path: &str,
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    is_cancelled: &F,
) -> Result<StructuralParseOutcome> {
    let language = match language_for_path(path) {
        Some(language) => language,
        None => return Ok(decline(None, StructuralDeclineReason::UnsupportedPath)),
    };
    let base = match parse_source(language, base, is_cancelled)? {
        Ok(parsed) => parsed,
        Err(reason) => return Ok(decline(Some(BlobSide::Base), reason)),
    };
    let ours = match parse_source(language, ours, is_cancelled)? {
        Ok(parsed) => parsed,
        Err(reason) => return Ok(decline(Some(BlobSide::Ours), reason)),
    };
    let theirs = match parse_source(language, theirs, is_cancelled)? {
        Ok(parsed) => parsed,
        Err(reason) => return Ok(decline(Some(BlobSide::Theirs), reason)),
    };
    if language == StructuralLanguage::VueScript {
        let base_prefix = &base.blob.source[..base.blob.parse_span.start];
        let base_suffix = &base.blob.source[base.blob.parse_span.end..];
        for side in [&ours, &theirs] {
            if side.language != base.language
                || &side.blob.source[..side.blob.parse_span.start] != base_prefix
                || &side.blob.source[side.blob.parse_span.end..] != base_suffix
            {
                return Ok(decline(None, StructuralDeclineReason::OpaqueVueChange));
            }
        }
    }
    Ok(StructuralParseOutcome::Parsed(Box::new(ParsedTriplet {
        language,
        base: base.blob,
        ours: ours.blob,
        theirs: theirs.blob,
    })))
}

fn decline(side: Option<BlobSide>, reason: StructuralDeclineReason) -> StructuralParseOutcome {
    StructuralParseOutcome::Declined(StructuralDecline { side, reason })
}

pub(crate) fn language_for_path(path: &str) -> Option<StructuralLanguage> {
    if path.ends_with(".rs") {
        Some(StructuralLanguage::Rust)
    } else if path.ends_with(".ts") {
        Some(StructuralLanguage::TypeScript)
    } else if path.ends_with(".tsx") {
        Some(StructuralLanguage::Tsx)
    } else if path.ends_with(".json") {
        Some(StructuralLanguage::Json)
    } else if path.ends_with(".vue") {
        Some(StructuralLanguage::VueScript)
    } else {
        None
    }
}

fn parse_source<F: Fn() -> bool>(
    language: StructuralLanguage,
    source: &[u8],
    is_cancelled: &F,
) -> Result<std::result::Result<ParsedSource, StructuralDeclineReason>> {
    if is_cancelled() {
        return Ok(Err(StructuralDeclineReason::Cancelled));
    }
    if source.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Ok(Err(StructuralDeclineReason::Oversize));
    }
    if source.contains(&0) {
        return Ok(Err(StructuralDeclineReason::Binary));
    }
    let text = match std::str::from_utf8(source) {
        Ok(text) => text,
        Err(_) => return Ok(Err(StructuralDeclineReason::InvalidUtf8)),
    };
    let (parse_span, effective_language) = if language == StructuralLanguage::VueScript {
        match vue_script_span(text) {
            Some((span, script_language)) => (span, script_language),
            None => return Ok(Err(StructuralDeclineReason::VueBoundary)),
        }
    } else {
        (0..source.len(), language)
    };
    let parsed_bytes = &source[parse_span.clone()];
    let (tree, started) =
        match parse_tree(grammar_for(effective_language), parsed_bytes, is_cancelled)? {
            Parsed::Tree { tree, started } => (tree, started),
            Parsed::Declined(reason) => return Ok(Err(reason)),
        };
    let root = tree.root_node();
    if root.has_error() || root.is_missing() {
        return Ok(Err(StructuralDeclineReason::MalformedSyntax));
    }
    let nodes = match collect_nodes(root, parse_span.start, started, is_cancelled)? {
        Ok(nodes) => nodes,
        Err(reason) => return Ok(Err(reason)),
    };
    if effective_language == StructuralLanguage::Json {
        if serde_json::from_slice::<serde_json::Value>(parsed_bytes).is_err() {
            return Ok(Err(StructuralDeclineReason::MalformedSyntax));
        }
        if has_duplicate_json_keys(root, parsed_bytes)? {
            return Ok(Err(StructuralDeclineReason::DuplicateJsonKey));
        }
    }
    if let Some(reason) = interruption(started, is_cancelled) {
        return Ok(Err(reason));
    }
    Ok(Ok(ParsedSource {
        blob: ParsedBlob { source: source.to_vec(), parse_span, nodes },
        language: effective_language,
    }))
}

pub(crate) enum Parsed {
    Tree { tree: Tree, started: Instant },
    Declined(StructuralDeclineReason),
}

pub(crate) fn parse_tree<F: Fn() -> bool>(
    grammar: Language,
    source: &[u8],
    cancelled: &F,
) -> Result<Parsed> {
    if cancelled() {
        return Ok(Parsed::Declined(StructuralDeclineReason::Cancelled));
    }
    if source.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Ok(Parsed::Declined(StructuralDeclineReason::Oversize));
    }
    if source.contains(&0) {
        return Ok(Parsed::Declined(StructuralDeclineReason::Binary));
    }
    if std::str::from_utf8(source).is_err() {
        return Ok(Parsed::Declined(StructuralDeclineReason::InvalidUtf8));
    }
    let mut parser = Parser::new();
    parser.set_language(&grammar).map_err(|error| Error::Git {
        operation: "set_syntax_language",
        detail: error.to_string(),
    })?;
    let started = Instant::now();
    let mut interrupted = None;
    let mut on_progress = |_: &tree_sitter::ParseState| {
        interrupted = interruption(started, cancelled);
        if interrupted.is_some() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    let mut read = |offset: usize, _: Point| &source[offset..];
    let tree = parser.parse_with_options(
        &mut read,
        None,
        Some(ParseOptions::new().progress_callback(&mut on_progress)),
    );
    if let Some(reason) = interrupted.or_else(|| interruption(started, cancelled)) {
        return Ok(Parsed::Declined(reason));
    }
    let tree = tree.ok_or_else(|| Error::CodeIndexSkipped {
        reason: shared_errors::CodeIndexSkip::TreeInconsistent,
    })?;
    Ok(Parsed::Tree { tree, started })
}

pub(crate) fn syntax_declined(reason: StructuralDeclineReason, bytes: usize) -> Error {
    use shared_errors::CodeIndexSkip;
    let reason = match reason {
        StructuralDeclineReason::Oversize => {
            CodeIndexSkip::Oversize { bytes, limit: MAX_STRUCTURAL_BLOB_BYTES }
        }
        StructuralDeclineReason::Binary => CodeIndexSkip::Binary,
        StructuralDeclineReason::InvalidUtf8 => CodeIndexSkip::NotUtf8,
        StructuralDeclineReason::ParseTimeout => CodeIndexSkip::ParseTimeout,
        StructuralDeclineReason::NodeBudget => CodeIndexSkip::NodeBudget,
        _ => {
            return Error::Git {
                operation: "parse_syntax_tree",
                detail: format!("unexpected parse decline: {reason:?}"),
            };
        }
    };
    Error::CodeIndexSkipped { reason }
}

fn interruption<F: Fn() -> bool>(
    started: Instant,
    is_cancelled: &F,
) -> Option<StructuralDeclineReason> {
    if is_cancelled() {
        return Some(StructuralDeclineReason::Cancelled);
    }
    (started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION)
        .then_some(StructuralDeclineReason::ParseTimeout)
}

pub(crate) fn grammar_for(language: StructuralLanguage) -> Language {
    match language {
        StructuralLanguage::Rust => tree_sitter_rust::LANGUAGE.into(),
        StructuralLanguage::TypeScript | StructuralLanguage::VueScript => {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        }
        StructuralLanguage::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        StructuralLanguage::Json => tree_sitter_json::LANGUAGE.into(),
    }
}

fn collect_nodes<F: Fn() -> bool>(
    root: Node<'_>,
    offset: usize,
    started: Instant,
    is_cancelled: &F,
) -> Result<std::result::Result<Vec<ParsedNode>, StructuralDeclineReason>> {
    let mut nodes = Vec::new();
    let mut pending = vec![(root, None, None, 0)];
    while let Some((node, parent, field, depth)) = pending.pop() {
        if is_cancelled() {
            return Ok(Err(StructuralDeclineReason::Cancelled));
        }
        if started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION {
            return Ok(Err(StructuralDeclineReason::ParseTimeout));
        }
        if nodes.len() >= MAX_STRUCTURAL_NODES || depth > MAX_STRUCTURAL_DEPTH {
            return Ok(Err(StructuralDeclineReason::NodeBudget));
        }
        let index = nodes.len();
        nodes.push(ParsedNode {
            kind: node.kind().to_owned(),
            span: (offset + node.start_byte())..(offset + node.end_byte()),
            parent,
            named: node.is_named(),
            field,
        });
        let child_count = node.child_count();
        let child_count_usize = usize::try_from(child_count).map_err(|error| Error::Git {
            operation: "walk_structural_tree",
            detail: error.to_string(),
        })?;
        if child_count_usize > MAX_STRUCTURAL_NODES - nodes.len() - pending.len() {
            return Ok(Err(StructuralDeclineReason::NodeBudget));
        }
        for child_index in (0..child_count).rev() {
            let child = node.child(child_index).ok_or_else(|| Error::Git {
                operation: "walk_structural_tree",
                detail: format!("missing child {child_index} in {}", node.kind()),
            })?;
            let field = node.field_name_for_child(child_index).map(str::to_owned);
            pending.push((child, Some(index), field, depth + 1));
        }
    }
    Ok(Ok(nodes))
}

fn has_duplicate_json_keys(root: Node<'_>, bytes: &[u8]) -> Result<bool> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.kind() == "object" {
            let mut keys = BTreeSet::new();
            let mut cursor = node.walk();
            for pair in node.named_children(&mut cursor) {
                if pair.kind() != "pair" {
                    return Err(Error::Git {
                        operation: "inspect_structural_json",
                        detail: format!("unexpected object child {}", pair.kind()),
                    });
                }
                let key = pair.child_by_field_name("key").ok_or_else(|| Error::Git {
                    operation: "inspect_structural_json",
                    detail: "JSON pair has no key".to_owned(),
                })?;
                let decoded: String =
                    serde_json::from_slice(&bytes[key.byte_range()]).map_err(|error| {
                        Error::Git {
                            operation: "inspect_structural_json",
                            detail: error.to_string(),
                        }
                    })?;
                if !keys.insert(decoded) {
                    return Ok(true);
                }
            }
        }
        for child_index in (0..node.named_child_count()).rev() {
            let child_index = u32::try_from(child_index).map_err(|error| Error::Git {
                operation: "walk_structural_json",
                detail: error.to_string(),
            })?;
            let child = node.named_child(child_index).ok_or_else(|| Error::Git {
                operation: "walk_structural_json",
                detail: format!("missing named child {child_index} in {}", node.kind()),
            })?;
            pending.push(child);
        }
    }
    Ok(false)
}

fn vue_script_span(source: &str) -> Option<(Range<usize>, StructuralLanguage)> {
    let mut position = 0;
    let mut script = None;
    while position < source.len() {
        let rest = &source[position..];
        let whitespace = rest.len() - rest.trim_start_matches(char::is_whitespace).len();
        position += whitespace;
        if position == source.len() {
            break;
        }
        let rest = &source[position..];
        let (open_end, close_tag, script_language) = if rest.starts_with(TEMPLATE_OPEN) {
            (position + TEMPLATE_OPEN.len(), TEMPLATE_CLOSE, None)
        } else if rest.starts_with(STYLE_OPEN) {
            (position + STYLE_OPEN.len(), STYLE_CLOSE, None)
        } else if rest.starts_with(SCRIPT_OPEN) {
            let open_end = position + rest.find('>')? + 1;
            let opening = &source[position..open_end];
            let language = match opening {
                "<script>" | "<script setup>" => StructuralLanguage::TypeScript,
                "<script lang=\"ts\">" | "<script setup lang=\"ts\">" => {
                    StructuralLanguage::TypeScript
                }
                "<script lang=\"tsx\">" | "<script setup lang=\"tsx\">" => StructuralLanguage::Tsx,
                _ => return None,
            };
            (open_end, SCRIPT_CLOSE, Some(language))
        } else {
            return None;
        };
        let close_start = open_end
            + find_vue_close_tag(&source[open_end..], close_tag, close_tag == TEMPLATE_CLOSE)?;
        if let Some(language) = script_language {
            if script.is_some() {
                return None;
            }
            script = Some((open_end..close_start, language));
        }
        position = close_start + close_tag.len();
    }
    script
}

fn find_vue_close_tag(source: &str, close_tag: &str, comments_are_markup: bool) -> Option<usize> {
    let mut position = 0;
    let mut nested_templates = 0;
    let bytes = source.as_bytes();
    while position < source.len() {
        if comments_are_markup && bytes[position..].starts_with(b"{{") {
            let interpolation_start = position + "{{".len();
            position = interpolation_start + source[interpolation_start..].find("}}")? + "}}".len();
            continue;
        }
        if bytes[position] != b'<' {
            position += 1;
            continue;
        }
        if comments_are_markup && source[position..].starts_with("<!--") {
            let comment_end = position + "<!--".len();
            position = comment_end + source[comment_end..].find("-->")? + "-->".len();
        } else if source[position..].starts_with(close_tag) {
            if nested_templates == 0 {
                return Some(position);
            }
            nested_templates -= 1;
            position += close_tag.len();
        } else if comments_are_markup
            && source[position..].starts_with(TEMPLATE_OPEN_PREFIX)
            && bytes
                .get(position + TEMPLATE_OPEN_PREFIX.len())
                .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(*byte, b'>' | b'/'))
        {
            let (open_end, self_closing) =
                find_vue_tag_end(&source[position..], TEMPLATE_OPEN_PREFIX.len())?;
            if !self_closing {
                nested_templates += 1;
            }
            position += open_end;
        } else if comments_are_markup
            && bytes
                .get(position + 1)
                .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'/')
        {
            position += find_vue_tag_end(&source[position..], 1)?.0;
        } else {
            position += 1;
        }
    }
    None
}

fn find_vue_tag_end(source: &str, attributes_start: usize) -> Option<(usize, bool)> {
    let mut quote = None;
    for (index, byte) in source.bytes().enumerate().skip(attributes_start) {
        match quote {
            Some(delimiter) if byte == delimiter => quote = None,
            Some(_) => {}
            None => match byte {
                b'\'' | b'"' => quote = Some(byte),
                b'>' => return Some((index + 1, source[..index].trim_end().ends_with('/'))),
                _ => {}
            },
        }
    }
    None
}
