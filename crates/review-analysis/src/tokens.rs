use std::collections::BTreeSet;

use shared_errors::{Error, Result};
use shared_types::{DiffHunk, DiffLineOrigin};

pub(crate) const MIN_SYMBOL_BYTES: usize = 3;
const MAX_SYMBOL_BYTES: usize = 128;
const MAX_LINE_TOKENS: usize = 96;
const RUST_MACRO_PREFIX_TOKENS: usize = 3;
const MAX_FUNCTION_CONTEXT_BYTES: usize = 120;
const HUNK_HEADER_MARKER: &str = "@@";
const HUNK_HEADER_SEGMENTS: usize = 3;
const STRING_DELIMITER: char = '"';
const IDENTIFIER_JOINER: char = '_';

const RUST_EXTENSIONS: [&str; 1] = ["rs"];
const SCRIPT_EXTENSIONS: [&str; 7] = ["ts", "tsx", "js", "jsx", "mjs", "cjs", "vue"];
const PYTHON_EXTENSIONS: [&str; 1] = ["py"];
const GO_EXTENSIONS: [&str; 1] = ["go"];

const RUST_DEFINITION_KEYWORDS: [&str; 10] =
    ["fn", "struct", "enum", "trait", "impl", "type", "const", "static", "mod", "macro_rules"];
const SCRIPT_DEFINITION_KEYWORDS: [&str; 8] =
    ["function", "class", "interface", "type", "enum", "const", "let", "var"];
const PYTHON_DEFINITION_KEYWORDS: [&str; 2] = ["def", "class"];
const GO_DEFINITION_KEYWORDS: [&str; 2] = ["func", "type"];

const DEFINITION_MODIFIERS: [&str; 12] = [
    "pub",
    "export",
    "default",
    "async",
    "unsafe",
    "extern",
    "declare",
    "abstract",
    "readonly",
    "public",
    "private",
    "protected",
];

const RESERVED_TOKENS: [&str; 74] = [
    "and",
    "any",
    "assert",
    "await",
    "bool",
    "boolean",
    "box",
    "break",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "crate",
    "def",
    "default",
    "dyn",
    "else",
    "enum",
    "export",
    "extends",
    "extern",
    "f32",
    "f64",
    "false",
    "finally",
    "for",
    "func",
    "function",
    "i16",
    "i32",
    "i64",
    "impl",
    "implements",
    "import",
    "interface",
    "let",
    "loop",
    "match",
    "move",
    "mut",
    "never",
    "not",
    "null",
    "number",
    "object",
    "panic",
    "pub",
    "readonly",
    "ref",
    "return",
    "self",
    "static",
    "str",
    "string",
    "struct",
    "super",
    "switch",
    "throw",
    "trait",
    "true",
    "try",
    "type",
    "u16",
    "u32",
    "u64",
    "undefined",
    "unsafe",
    "usize",
    "var",
    "void",
    "where",
    "while",
];

const PUBLIC_SURFACE_PREFIXES: [&str; 4] = ["pub ", "pub(", "export ", "export{"];
const PUBLIC_SURFACE_MARKER: &str = "#[tauri::command]";

const RUST_MODULE_PREFIX: &str = "mod ";
const RUST_IMPORT_PREFIXES: [&str; 2] = ["use ", "pub use "];
const SCRIPT_IMPORT_MARKER: &str = "from ";
const SCRIPT_REQUIRE_MARKER: &str = "require(";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LanguageFamily {
    Rust,
    Script,
    Python,
    Go,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HunkTokens {
    pub definitions: BTreeSet<String>,
    pub references: BTreeSet<String>,
    pub import_specifiers: BTreeSet<(String, Vec<String>)>,
    pub module_specifiers: BTreeSet<(String, Vec<String>)>,
    pub public_surface: bool,
    pub function_context: Option<String>,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Default)]
pub(crate) struct RustLineScope {
    modules: Vec<String>,
    external_modules: Vec<(String, Vec<String>)>,
}

pub(crate) fn path_extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension)
}

pub(crate) fn path_stem(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    match name.split_once('.') {
        Some((stem, _)) => Some(stem),
        None => Some(name),
    }
}

pub(crate) fn path_directory(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((directory, _)) => directory,
        None => "",
    }
}

pub(crate) fn language_family(path: &str) -> LanguageFamily {
    let Some(extension) = path_extension(path) else {
        return LanguageFamily::Unknown;
    };
    let extension = extension.to_ascii_lowercase();
    if RUST_EXTENSIONS.contains(&extension.as_str()) {
        return LanguageFamily::Rust;
    }
    if SCRIPT_EXTENSIONS.contains(&extension.as_str()) {
        return LanguageFamily::Script;
    }
    if PYTHON_EXTENSIONS.contains(&extension.as_str()) {
        return LanguageFamily::Python;
    }
    if GO_EXTENSIONS.contains(&extension.as_str()) {
        return LanguageFamily::Go;
    }
    LanguageFamily::Unknown
}

fn definition_keywords(family: LanguageFamily) -> &'static [&'static str] {
    match family {
        LanguageFamily::Rust => &RUST_DEFINITION_KEYWORDS,
        LanguageFamily::Script => &SCRIPT_DEFINITION_KEYWORDS,
        LanguageFamily::Python => &PYTHON_DEFINITION_KEYWORDS,
        LanguageFamily::Go => &GO_DEFINITION_KEYWORDS,
        LanguageFamily::Unknown => &[],
    }
}

fn usable_symbol(token: &str) -> bool {
    token.len() >= MIN_SYMBOL_BYTES
        && token.len() <= MAX_SYMBOL_BYTES
        && !token.starts_with(|character: char| character.is_ascii_digit())
        && !RESERVED_TOKENS.contains(&token)
}

fn identifiers(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut inside_string = false;
    for character in line.chars() {
        if character == STRING_DELIMITER {
            inside_string = !inside_string;
            current.clear();
            continue;
        }
        let part =
            !inside_string && (character.is_ascii_alphanumeric() || character == IDENTIFIER_JOINER);
        if part {
            if current.len() < MAX_SYMBOL_BYTES {
                current.push(character);
            }
            continue;
        }
        if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
            if tokens.len() >= MAX_LINE_TOKENS {
                return tokens;
            }
        }
    }
    if !current.is_empty() && tokens.len() < MAX_LINE_TOKENS {
        tokens.push(current);
    }
    tokens
}

fn assignment_target(line: &str) -> Option<&str> {
    let mut previous = char::from(0);
    let mut cursor = line.char_indices().peekable();
    while let Some((index, character)) = cursor.next() {
        if character != '=' {
            previous = character;
            continue;
        }
        let next = cursor.peek().map(|(_, value)| *value);
        let comparison =
            matches!(previous, '=' | '!' | '<' | '>') || matches!(next, Some('=') | Some('>'));
        if comparison {
            previous = character;
            continue;
        }
        return line.get(..index);
    }
    None
}

fn arrow_definition(family: LanguageFamily, line: &str) -> Option<String> {
    if family != LanguageFamily::Script || !line.contains("=>") {
        return None;
    }
    let target = assignment_target(line)?;
    let tokens = identifiers(target);
    let mut named = tokens.iter().filter(|token| !DEFINITION_MODIFIERS.contains(&token.as_str()));
    let symbol = named.next_back()?;
    if tokens.len() > DEFINITION_MODIFIERS.len() + 1 || !usable_symbol(symbol) {
        return None;
    }
    Some(symbol.clone())
}

fn keyword_definition(family: LanguageFamily, tokens: &[String]) -> Option<String> {
    let keywords = definition_keywords(family);
    for (index, token) in tokens.iter().enumerate() {
        if keywords.contains(&token.as_str()) {
            let symbol = tokens.get(index + 1)?;
            return usable_symbol(symbol).then(|| symbol.clone());
        }
        if !DEFINITION_MODIFIERS.contains(&token.as_str()) {
            return None;
        }
    }
    None
}

fn public_surface_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    PUBLIC_SURFACE_PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix))
        || trimmed.contains(PUBLIC_SURFACE_MARKER)
}

fn quoted_specifier(line: &str) -> Option<String> {
    let mut specifier = String::new();
    let mut inside = false;
    for character in line.chars() {
        if matches!(character, '"' | '\'') {
            if inside {
                return (!specifier.is_empty()).then_some(specifier);
            }
            inside = true;
            continue;
        }
        if inside {
            specifier.push(character);
        }
    }
    None
}

fn import_specifier(family: LanguageFamily, line: &str) -> Option<(String, bool)> {
    let trimmed = line.trim();
    match family {
        LanguageFamily::Rust => {
            let prefix =
                RUST_IMPORT_PREFIXES.iter().find(|prefix| trimmed.starts_with(**prefix))?;
            let remainder = trimmed.get(prefix.len()..)?;
            let path = remainder.split([';', '{', ' ']).next()?.trim_end_matches(':');
            if path.is_empty() {
                return None;
            }
            Some((path.to_string(), false))
        }
        LanguageFamily::Script => {
            if !trimmed.contains(SCRIPT_IMPORT_MARKER) && !trimmed.contains(SCRIPT_REQUIRE_MARKER) {
                return None;
            }
            quoted_specifier(trimmed).map(|specifier| (specifier, false))
        }
        LanguageFamily::Python | LanguageFamily::Go | LanguageFamily::Unknown => None,
    }
}

fn inline_module_import(line: &str) -> Option<(String, String)> {
    let mut state = RustLexState::Code;
    let code = rust_code_line(line, &mut state);
    let (name, body) = rust_inline_module_declaration(&code)?;
    let (specifier, module_declaration) =
        import_specifier(LanguageFamily::Rust, body.trim_start())?;
    (!module_declaration).then(|| (specifier, name.to_string()))
}

#[derive(Clone, Copy)]
enum RustLexState {
    Code,
    BlockComment(usize),
    String(bool),
    RawString(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RustCodeToken<'a> {
    Word(&'a str),
    OpenBrace,
    CloseBrace,
    OpenParen,
    CloseParen,
    OpenBracket,
    CloseBracket,
    Bang,
    Semicolon,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RustGroupDelimiter {
    Brace,
    Paren,
    Bracket,
}

fn rust_group_close(token: RustCodeToken<'_>) -> Option<RustGroupDelimiter> {
    match token {
        RustCodeToken::OpenBrace => Some(RustGroupDelimiter::Brace),
        RustCodeToken::OpenParen => Some(RustGroupDelimiter::Paren),
        RustCodeToken::OpenBracket => Some(RustGroupDelimiter::Bracket),
        _ => None,
    }
}

fn rust_group_closes(token: RustCodeToken<'_>, delimiter: RustGroupDelimiter) -> bool {
    matches!(
        (token, delimiter),
        (RustCodeToken::CloseBrace, RustGroupDelimiter::Brace)
            | (RustCodeToken::CloseParen, RustGroupDelimiter::Paren)
            | (RustCodeToken::CloseBracket, RustGroupDelimiter::Bracket)
    )
}

fn rust_code_tokens(code: &str) -> Vec<RustCodeToken<'_>> {
    let mut tokens = Vec::new();
    let mut index = 0;
    let bytes = code.as_bytes();
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            tokens.push(RustCodeToken::Word(&code[start..index]));
            continue;
        }
        tokens.push(match bytes[index] {
            b'{' => RustCodeToken::OpenBrace,
            b'}' => RustCodeToken::CloseBrace,
            b'(' => RustCodeToken::OpenParen,
            b')' => RustCodeToken::CloseParen,
            b'[' => RustCodeToken::OpenBracket,
            b']' => RustCodeToken::CloseBracket,
            b'!' => RustCodeToken::Bang,
            b';' => RustCodeToken::Semicolon,
            _ => RustCodeToken::Other,
        });
        index += 1;
    }
    tokens
}

fn rust_char_end(line: &str, index: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut next = index.checked_add(1)?;
    match bytes.get(next)? {
        b'\\' => {
            next += 1;
            match bytes.get(next)? {
                b'u' if bytes.get(next + 1) == Some(&b'{') => {
                    next += 2;
                    while bytes
                        .get(next)
                        .is_some_and(|byte| byte.is_ascii_hexdigit() || *byte == b'_')
                    {
                        next += 1;
                    }
                    if bytes.get(next) != Some(&b'}') {
                        return None;
                    }
                    next += 1;
                }
                b'x' => next += 3,
                _ => next += 1,
            }
        }
        b'\'' | b'\n' => return None,
        _ => next += line.get(next..)?.chars().next()?.len_utf8(),
    }
    (bytes.get(next) == Some(&b'\'')).then_some(next + 1)
}

fn rust_raw_string_start(bytes: &[u8], index: usize) -> Option<(usize, usize)> {
    if index > 0 && (bytes[index - 1].is_ascii_alphanumeric() || bytes[index - 1] == b'_') {
        return None;
    }
    let start = if bytes.get(index..index + 2) == Some(&b"br"[..]) {
        index + 2
    } else if bytes.get(index) == Some(&b'r') {
        index + 1
    } else {
        return None;
    };
    let hashes = bytes[start..].iter().take_while(|byte| **byte == b'#').count();
    (bytes.get(start + hashes) == Some(&b'"')).then_some((start + hashes + 1, hashes))
}

fn rust_code_line(line: &str, state: &mut RustLexState) -> String {
    let bytes = line.as_bytes();
    let mut code = vec![b' '; bytes.len()];
    let mut index = 0;
    while index < bytes.len() {
        match *state {
            RustLexState::BlockComment(depth) => {
                if bytes.get(index..index + 2) == Some(&b"/*"[..]) {
                    *state = RustLexState::BlockComment(depth + 1);
                    index += 2;
                } else if bytes.get(index..index + 2) == Some(&b"*/"[..]) {
                    *state = if depth == 1 {
                        RustLexState::Code
                    } else {
                        RustLexState::BlockComment(depth - 1)
                    };
                    index += 2;
                } else {
                    index += 1;
                }
            }
            RustLexState::String(escaped) => {
                *state = match bytes[index] {
                    b'"' if !escaped => RustLexState::Code,
                    b'\\' if !escaped => RustLexState::String(true),
                    _ => RustLexState::String(false),
                };
                index += 1;
            }
            RustLexState::RawString(hashes) => {
                if bytes[index] == b'"'
                    && bytes
                        .get(index + 1..index + 1 + hashes)
                        .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'#'))
                {
                    *state = RustLexState::Code;
                    index += 1 + hashes;
                } else {
                    index += 1;
                }
            }
            RustLexState::Code => {
                if bytes.get(index..index + 2) == Some(&b"//"[..]) {
                    break;
                }
                if bytes.get(index..index + 2) == Some(&b"/*"[..]) {
                    *state = RustLexState::BlockComment(1);
                    index += 2;
                } else if let Some((next, hashes)) = rust_raw_string_start(bytes, index) {
                    *state = RustLexState::RawString(hashes);
                    index = next;
                } else if bytes[index] == b'"' {
                    *state = RustLexState::String(false);
                    index += 1;
                } else if bytes[index] == b'\'' {
                    if let Some(end) = rust_char_end(line, index) {
                        index = end;
                    } else {
                        code[index] = bytes[index];
                        index += 1;
                    }
                } else {
                    code[index] = bytes[index];
                    index += 1;
                }
            }
        }
    }
    line.char_indices()
        .map(|(index, character)| if code[index] == b' ' { ' ' } else { character })
        .collect()
}

fn rust_inline_module_declaration(line: &str) -> Option<(&str, &str)> {
    let mut remainder = line.trim_start();
    if let Some(public) = remainder.strip_prefix("pub") {
        remainder = if let Some(restricted) = public.strip_prefix('(') {
            restricted.split_once(')')?.1.trim_start()
        } else if public.chars().next().is_some_and(char::is_whitespace) {
            public.trim_start()
        } else {
            return None;
        };
    }
    let remainder = remainder.strip_prefix(RUST_MODULE_PREFIX)?;
    let name = remainder
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .next()?;
    if name.is_empty() {
        return None;
    }
    let body = remainder.get(name.len()..)?.trim_start().strip_prefix('{')?;
    Some((name, body))
}

pub(crate) fn function_context(header: &str) -> Option<String> {
    let context = header.splitn(HUNK_HEADER_SEGMENTS, HUNK_HEADER_MARKER).nth(2)?.trim();
    if context.is_empty() || context.chars().any(char::is_control) {
        return None;
    }
    let bounded = context
        .char_indices()
        .take_while(|(index, character)| index + character.len_utf8() <= MAX_FUNCTION_CONTEXT_BYTES)
        .map(|(_, character)| character)
        .collect::<String>();
    (!bounded.is_empty()).then_some(bounded)
}

pub(crate) fn rust_module_scopes(source: &str) -> Vec<RustLineScope> {
    let mut scopes = Vec::new();
    let mut modules = Vec::<(usize, String)>::new();
    let mut depth = 0usize;
    let mut state = RustLexState::Code;
    let mut awaiting_name = false;
    let mut pending_module = None;
    let mut macro_delimiters = Vec::new();
    for line in source.lines() {
        scopes.push(RustLineScope {
            modules: modules.iter().map(|(_, name)| name.clone()).collect(),
            external_modules: Vec::new(),
        });
        let line_index = scopes.len() - 1;
        let code = rust_code_line(line, &mut state);
        let code_tokens = rust_code_tokens(&code);
        let mut index = 0;
        while let Some(token) = code_tokens.get(index).copied() {
            if !macro_delimiters.is_empty() {
                if let Some(close) = rust_group_close(token) {
                    macro_delimiters.push(close);
                } else if macro_delimiters
                    .last()
                    .is_some_and(|delimiter| rust_group_closes(token, *delimiter))
                {
                    macro_delimiters.pop();
                }
                index += 1;
                continue;
            }
            if matches!(token, RustCodeToken::Word(_))
                && code_tokens.get(index + 1) == Some(&RustCodeToken::Bang)
            {
                if let Some(close) = code_tokens.get(index + 2).copied().and_then(rust_group_close)
                {
                    macro_delimiters.push(close);
                    pending_module = None;
                    awaiting_name = false;
                    index += RUST_MACRO_PREFIX_TOKENS;
                    continue;
                }
            }
            match token {
                RustCodeToken::Word(name) if awaiting_name => {
                    pending_module = Some((
                        line_index,
                        name.to_string(),
                        modules.iter().map(|(_, module)| module.clone()).collect::<Vec<_>>(),
                    ));
                    awaiting_name = false;
                }
                RustCodeToken::Word("mod") => {
                    pending_module = None;
                    awaiting_name = true;
                }
                RustCodeToken::OpenBrace => {
                    depth += 1;
                    if let Some((_, name, _)) = pending_module.take() {
                        modules.push((depth, name));
                    }
                    awaiting_name = false;
                }
                RustCodeToken::Semicolon => {
                    if let Some((start_line, name, scope)) = pending_module.take() {
                        scopes[start_line].external_modules.push((name, scope));
                    }
                    awaiting_name = false;
                }
                RustCodeToken::CloseBrace => {
                    if modules.last().is_some_and(|(module_depth, _)| *module_depth == depth) {
                        modules.pop();
                    }
                    depth = depth.saturating_sub(1);
                    pending_module = None;
                    awaiting_name = false;
                }
                _ => {
                    pending_module = None;
                    awaiting_name = false;
                }
            }
            index += 1;
        }
    }
    scopes
}

pub(crate) fn tokenize_hunk(
    path: &str,
    hunk: &DiffHunk,
    module_scopes: &[RustLineScope],
) -> Result<HunkTokens> {
    let family = language_family(path);
    let mut tokens =
        HunkTokens { function_context: function_context(&hunk.header), ..HunkTokens::default() };
    for line in &hunk.lines {
        let content = line.content.as_str();
        match line.origin {
            DiffLineOrigin::Addition => tokens.additions = tokens.additions.saturating_add(1),
            DiffLineOrigin::Deletion => tokens.deletions = tokens.deletions.saturating_add(1),
            DiffLineOrigin::Context => continue,
        }
        if line.origin == DiffLineOrigin::Addition {
            let line_scope = line
                .new_lineno
                .and_then(|number| number.checked_sub(1))
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| module_scopes.get(index));
            let inline_import =
                (family == LanguageFamily::Rust).then(|| inline_module_import(content)).flatten();
            if let Some((specifier, module_declaration)) = inline_import
                .as_ref()
                .map(|(specifier, _)| (specifier.clone(), false))
                .or_else(|| import_specifier(family, content))
            {
                let mut scope = if family == LanguageFamily::Rust {
                    line_scope.map(|line| line.modules.clone()).ok_or_else(|| {
                        Error::Validation {
                            reason: "review Rust import module scope is unavailable".to_string(),
                        }
                    })?
                } else {
                    Vec::new()
                };
                if let Some((_, module)) = inline_import {
                    scope.push(module);
                }
                if module_declaration {
                    tokens.module_specifiers.insert((specifier, scope));
                } else {
                    tokens.import_specifiers.insert((specifier, scope));
                }
            }
            if family == LanguageFamily::Rust {
                if let Some(line_scope) = line_scope {
                    tokens.module_specifiers.extend(line_scope.external_modules.iter().cloned());
                }
            }
            tokens.public_surface = tokens.public_surface || public_surface_line(content);
        }
        let line_tokens = identifiers(content);
        let defined =
            keyword_definition(family, &line_tokens).or_else(|| arrow_definition(family, content));
        for token in &line_tokens {
            if !usable_symbol(token) || Some(token) == defined.as_ref() {
                continue;
            }
            tokens.references.insert(token.clone());
        }
        if let Some(symbol) = defined {
            tokens.references.remove(&symbol);
            tokens.definitions.insert(symbol);
        }
    }
    if tokens.definitions.is_empty() {
        if let Some(stem) = path_stem(path).filter(|stem| usable_symbol(stem)) {
            if tokens.references.remove(stem) {
                tokens.definitions.insert(stem.to_string());
            }
        }
    }
    Ok(tokens)
}
