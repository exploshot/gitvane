use std::collections::BTreeSet;

use shared_errors::{Error, Result};
use shared_types::{DiffHunk, DiffLineOrigin};

pub(crate) const MIN_SYMBOL_BYTES: usize = 3;
const MAX_SYMBOL_BYTES: usize = 128;
const MAX_LINE_TOKENS: usize = 96;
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
const RUST_PUBLIC_MODULE_PREFIX: &str = "pub mod ";
const RUST_IMPORT_PREFIXES: [&str; 3] = ["use ", "pub use ", RUST_MODULE_PREFIX];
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
            (!path.is_empty()).then(|| (path.to_string(), *prefix == RUST_MODULE_PREFIX))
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
    let trimmed = line.trim_start();
    let remainder = trimmed
        .strip_prefix(RUST_MODULE_PREFIX)
        .or_else(|| trimmed.strip_prefix(RUST_PUBLIC_MODULE_PREFIX))?;
    let (name, body) = remainder.split_once('{')?;
    let name = name.trim();
    if name.is_empty()
        || !name.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        return None;
    }
    let (specifier, module_declaration) =
        import_specifier(LanguageFamily::Rust, body.trim_start())?;
    (!module_declaration).then(|| (specifier, name.to_string()))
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

pub(crate) fn rust_module_scopes(source: &str) -> Vec<Vec<String>> {
    let mut scopes = Vec::new();
    let mut modules = Vec::<(usize, String)>::new();
    let mut depth = 0usize;
    for line in source.lines() {
        scopes.push(modules.iter().map(|(_, name)| name.clone()).collect());
        let trimmed = line.trim_start();
        let mut declaration = trimmed
            .strip_prefix(RUST_MODULE_PREFIX)
            .or_else(|| trimmed.strip_prefix(RUST_PUBLIC_MODULE_PREFIX))
            .and_then(|remainder| {
                let name = remainder
                    .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
                    .next()?;
                (remainder.contains('{') && !name.is_empty()).then(|| name.to_string())
            });
        let mut inside_string = false;
        let mut escaped = false;
        for character in line.chars() {
            if character == '"' && !escaped {
                inside_string = !inside_string;
            }
            if !inside_string {
                match character {
                    '{' => {
                        depth += 1;
                        if let Some(name) = declaration.take() {
                            modules.push((depth, name));
                        }
                    }
                    '}' => {
                        if modules.last().is_some_and(|(module_depth, _)| *module_depth == depth) {
                            modules.pop();
                        }
                        depth = depth.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            escaped = character == '\\' && !escaped;
        }
    }
    scopes
}

pub(crate) fn tokenize_hunk(
    path: &str,
    hunk: &DiffHunk,
    module_scopes: &[Vec<String>],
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
            let inline_import =
                (family == LanguageFamily::Rust).then(|| inline_module_import(content)).flatten();
            if let Some((specifier, module_declaration)) = inline_import
                .as_ref()
                .map(|(specifier, _)| (specifier.clone(), false))
                .or_else(|| import_specifier(family, content))
            {
                let mut scope = if family == LanguageFamily::Rust {
                    let index = line
                        .new_lineno
                        .and_then(|number| number.checked_sub(1))
                        .and_then(|index| usize::try_from(index).ok())
                        .ok_or_else(|| Error::Validation {
                            reason: "review Rust import line has no valid source position"
                                .to_string(),
                        })?;
                    module_scopes.get(index).cloned().ok_or_else(|| Error::Validation {
                        reason: "review Rust import module scope is unavailable".to_string(),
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
