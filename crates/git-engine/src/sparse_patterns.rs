use std::path::PathBuf;

use git2::{ErrorCode, Repository};
use shared_errors::Error;

const OPERATION: &str = "sparse_patterns";
const SPARSE_CHECKOUT_CONFIG: &str = "core.sparseCheckout";
const SPARSE_CHECKOUT_FILE: &str = "info/sparse-checkout";
const MAX_SPARSE_FILE_BYTES: u64 = 10 * 1024 * 1024;
const SPARSE_FILE_TOO_LARGE: &str = "sparse-checkout pattern file is too large";
const SPARSE_FILE_UNREADABLE: &str = "sparse-checkout pattern file is unreadable";
const DOUBLE_STAR: &[u8] = b"**";

#[derive(Debug)]
pub(crate) struct SparsePatterns {
    enabled: bool,
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    negated: bool,
    directory_only: bool,
    anchored: bool,
    segments: Vec<Segment>,
}

#[derive(Debug)]
enum Segment {
    DoubleStar,
    Tokens(Vec<Token>),
}

#[derive(Debug, Clone)]
enum Token {
    Literal(u8),
    AnyChar,
    Star,
    Class { negated: bool, items: Vec<ClassItem> },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Char(u8),
    Range(u8, u8),
}

impl SparsePatterns {
    pub(crate) fn load(repo: &Repository) -> Result<Self, Error> {
        let enabled = match repo
            .config()
            .map_err(|error| crate::repository::git_err(OPERATION, error))?
            .get_bool(SPARSE_CHECKOUT_CONFIG)
        {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(crate::repository::git_err(OPERATION, error)),
        };
        if !enabled {
            return Ok(Self { enabled: false, patterns: Vec::new() });
        }
        let path = sparse_checkout_path(repo);
        let patterns = match read_bounded(&path)? {
            Some(contents) => contents.lines().filter_map(parse_line).collect(),
            None => return Ok(Self { enabled: false, patterns: Vec::new() }),
        };
        Ok(Self { enabled: true, patterns })
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn included(&self, path: &[u8], is_directory: bool) -> bool {
        if !self.enabled {
            return true;
        }
        let segments = split_segments(path);
        let mut included = false;
        for pattern in &self.patterns {
            let self_match =
                (!pattern.directory_only || is_directory) && pattern_matches(pattern, &segments);
            let ancestor_match = pattern.directory_only && ancestor_matches(pattern, &segments);
            if self_match || ancestor_match {
                included = !pattern.negated;
            }
        }
        included
    }
}

fn sparse_checkout_path(repo: &Repository) -> PathBuf {
    repo.path().join(SPARSE_CHECKOUT_FILE)
}

fn read_bounded(path: &std::path::Path) -> Result<Option<String>, Error> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() }),
    };
    if !metadata.is_file() {
        return Err(Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() });
    }
    if metadata.len() > MAX_SPARSE_FILE_BYTES {
        return Err(Error::Validation { reason: SPARSE_FILE_TOO_LARGE.to_owned() });
    }
    let contents = std::fs::read_to_string(path)
        .map_err(|_| Error::Validation { reason: SPARSE_FILE_UNREADABLE.to_owned() })?;
    Ok(Some(contents))
}

fn parse_line(line: &str) -> Option<Pattern> {
    let line = line.trim_end_matches(['\r', '\n']);
    let line = trim_trailing_unescaped_spaces(line);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut rest = line.as_str();
    let negated = if let Some(stripped) = rest.strip_prefix('!') {
        rest = stripped;
        true
    } else {
        false
    };
    if rest.is_empty() {
        return None;
    }
    let directory_only = rest.ends_with('/') && rest.len() > 1;
    let body = if directory_only { &rest[..rest.len() - 1] } else { rest };
    let anchored = unescaped_contains_slash(body);
    let body = match body.strip_prefix('/') {
        Some(stripped) => stripped,
        None => body,
    };
    let segments = body.split('/').map(|segment| parse_segment(segment.as_bytes())).collect();
    Some(Pattern { negated, directory_only, anchored, segments })
}

fn trim_trailing_unescaped_spaces(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut index = end - 1;
        let mut backslashes = 0usize;
        while index > 0 && bytes[index - 1] == b'\\' {
            backslashes += 1;
            index -= 1;
        }
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn unescaped_contains_slash(body: &str) -> bool {
    let bytes = body.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if index + 1 < bytes.len() => index += 2,
            b'/' => return true,
            _ => index += 1,
        }
    }
    false
}

fn parse_segment(raw: &[u8]) -> Segment {
    if raw == DOUBLE_STAR {
        return Segment::DoubleStar;
    }
    Segment::Tokens(tokenize(raw))
}

fn tokenize(bytes: &[u8]) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if index + 1 < bytes.len() => {
                tokens.push(Token::Literal(bytes[index + 1]));
                index += 2;
            }
            b'\\' => {
                tokens.push(Token::Literal(b'\\'));
                index += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                index += 1;
                while index < bytes.len() && bytes[index] == b'*' {
                    index += 1;
                }
            }
            b'?' => {
                tokens.push(Token::AnyChar);
                index += 1;
            }
            b'[' => match parse_class(&bytes[index..]) {
                Some((token, consumed)) => {
                    tokens.push(token);
                    index += consumed;
                }
                None => {
                    tokens.push(Token::Literal(b'['));
                    index += 1;
                }
            },
            byte => {
                tokens.push(Token::Literal(byte));
                index += 1;
            }
        }
    }
    tokens
}

fn parse_class(bytes: &[u8]) -> Option<(Token, usize)> {
    let mut index = 1usize;
    let negated = matches!(bytes.get(index), Some(b'!') | Some(b'^'));
    if negated {
        index += 1;
    }
    let mut items = Vec::new();
    let mut first = true;
    loop {
        let byte = *bytes.get(index)?;
        if byte == b']' && !first {
            index += 1;
            break;
        }
        first = false;
        if bytes.get(index + 1) == Some(&b'-') {
            if let Some(&end) = bytes.get(index + 2) {
                if end != b']' {
                    items.push(ClassItem::Range(byte, end));
                    index += 3;
                    continue;
                }
            }
        }
        items.push(ClassItem::Char(byte));
        index += 1;
    }
    if items.is_empty() {
        return None;
    }
    Some((Token::Class { negated, items }, index))
}

fn split_segments(path: &[u8]) -> Vec<&[u8]> {
    path.split(|&byte| byte == b'/').filter(|segment| !segment.is_empty()).collect()
}

fn pattern_matches(pattern: &Pattern, path_segments: &[&[u8]]) -> bool {
    if pattern.anchored {
        let segments: Vec<&[u8]> = pattern.segments.iter().map(Vec::as_slice).collect();
        segments_match(&segments, path_segments)
    } else {
        unanchored_match(&pattern.segments, path_segments)
    }
}

fn unanchored_match(segments: &[Segment], path_segments: &[&[u8]]) -> bool {
    for start in 0..=path_segments.len() {
        if segments_match(segments, &path_segments[start..]) {
            return true;
        }
    }
    false
}

fn ancestor_matches(pattern: &Pattern, path_segments: &[&[u8]]) -> bool {
    for depth in 1..path_segments.len() {
        if pattern_matches(pattern, &path_segments[..depth]) {
            return true;
        }
    }
    false
}

fn segments_match(pattern_segments: &[Segment], text_segments: &[&[u8]]) -> bool {
    let pattern_len = pattern_segments.len();
    let text_len = text_segments.len();
    let mut table = vec![vec![false; text_len + 1]; pattern_len + 1];
    table[0][0] = true;
    for pattern_index in 1..=pattern_len {
        if matches!(pattern_segments[pattern_index - 1], Segment::DoubleStar) {
            table[pattern_index][0] = table[pattern_index - 1][0];
        }
    }
    for pattern_index in 1..=pattern_len {
        for text_index in 1..=text_len {
            table[pattern_index][text_index] = match &pattern_segments[pattern_index - 1] {
                Segment::DoubleStar => {
                    table[pattern_index - 1][text_index] || table[pattern_index][text_index - 1]
                }
                Segment::Tokens(tokens) => {
                    table[pattern_index - 1][text_index - 1]
                        && segment_matches(tokens, text_segments[text_index - 1])
                }
            };
        }
    }
    table[pattern_len][text_len]
}

fn segment_matches(tokens: &[Token], text: &[u8]) -> bool {
    let token_len = tokens.len();
    let text_len = text.len();
    let mut table = vec![vec![false; text_len + 1]; token_len + 1];
    table[0][0] = true;
    for token_index in 1..=token_len {
        if let Token::Star = tokens[token_index - 1] {
            table[token_index][0] = table[token_index - 1][0];
        }
    }
    for token_index in 1..=token_len {
        for text_index in 1..=text_len {
            table[token_index][text_index] = match &tokens[token_index - 1] {
                Token::Star => {
                    table[token_index - 1][text_index] || table[token_index][text_index - 1]
                }
                Token::AnyChar => table[token_index - 1][text_index - 1],
                Token::Literal(expected) => {
                    table[token_index - 1][text_index - 1] && *expected == text[text_index - 1]
                }
                Token::Class { negated, items } => {
                    table[token_index - 1][text_index - 1]
                        && class_matches(items, *negated, text[text_index - 1])
                }
            };
        }
    }
    table[token_len][text_len]
}

fn class_matches(items: &[ClassItem], negated: bool, byte: u8) -> bool {
    let hit = items.iter().any(|item| match item {
        ClassItem::Char(expected) => *expected == byte,
        ClassItem::Range(low, high) => *low <= byte && byte <= *high,
    });
    hit != negated
}
