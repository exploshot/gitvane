use std::collections::BTreeSet;
use std::sync::Arc;

use shared_errors::{Error, Result};
use shared_types::{DiffHunk, DiffLineOrigin};

pub(crate) const MIN_SYMBOL_BYTES: usize = 3;
const MAX_SYMBOL_BYTES: usize = 128;
const MAX_LINE_TOKENS: usize = 96;
const RUST_MACRO_INVOCATION_GROUP_OFFSET: usize = 2;
const RUST_MACRO_DEFINITION_GROUP_OFFSET: usize = 3;
const MAX_FUNCTION_CONTEXT_BYTES: usize = 120;
const MAX_RUST_IMPORT_NESTING_DEPTH: usize = 64;
const MAX_RUST_MODULE_NESTING: usize = 128;
const MAX_RUST_SCOPE_SNAPSHOT_BYTES: usize = 1024 * 1024;
const MAX_RUST_LINE_SCOPE_BYTES: usize = 16 * 1024 * 1024;
const HUNK_HEADER_MARKER: &str = "@@";
const HUNK_HEADER_SEGMENTS: usize = 3;
const STRING_DELIMITER: char = '"';
const IDENTIFIER_JOINER: char = '_';
const SCRIPT_SIDE_EFFECT_IMPORT_PREFIX: &str = "import ";
const PYTHON_TRIPLE_QUOTE_WIDTH: usize = 3;

const RUST_EXTENSIONS: [&str; 1] = ["rs"];
const SCRIPT_EXTENSIONS: [&str; 7] = ["ts", "tsx", "js", "jsx", "mjs", "cjs", "vue"];
const PYTHON_EXTENSIONS: [&str; 3] = ["py", "pyi", "pyw"];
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

const SCRIPT_IMPORT_MARKER: &str = "from ";
const SCRIPT_REQUIRE_MARKER: &str = "require(";
const PYTHON_COMMENT_MARKER: char = '#';
const MAX_TEMPLATE_STATE_DEPTH: usize = 64;
pub(crate) const MAX_COMMENT_LINE_STATE_BYTES: usize = 16 * 1024 * 1024;
const COMMENT_LINE_STATES_ALLOCATION_FAILURE_REASON: &str =
    "review comment line states cannot be allocated";
const COMMENT_LINE_STATES_ALLOCATION_LIMIT_REASON: &str =
    "review comment line states exceed the allocation limit";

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
    external_modules: Vec<(String, Vec<String>)>,
    imports: Vec<(String, Vec<String>)>,
    pub(crate) unreadable_import: Option<String>,
    lex_state: RustLexState,
}

#[derive(Clone, Default)]
pub(crate) struct CommentLineStates {
    checkpoints: Vec<(usize, CommentLexState)>,
    line_count: usize,
}

impl CommentLineStates {
    fn state_at(&self, line_index: usize) -> Option<&CommentLexState> {
        let checkpoint = self.checkpoints.partition_point(|(line, _)| *line <= line_index);
        checkpoint
            .checked_sub(1)
            .and_then(|index| self.checkpoints.get(index))
            .map(|(_, state)| state)
    }

    pub(crate) fn is_multiline_string_line(&self, line_number: u32) -> bool {
        usize::try_from(line_number)
            .ok()
            .and_then(|line| line.checked_sub(1))
            .filter(|line| *line <= self.line_count)
            .and_then(|line| self.state_at(line))
            .is_some_and(|state| {
                state.python_triple_quote.is_some()
                    || !state.template_states.is_empty()
                    || state.template_overflow
                    || state.go_raw_string
            })
    }
}

pub(crate) fn path_extension(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension)
}

pub(crate) fn path_stem(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    match name.rsplit_once('.') {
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

fn identifiers(line: &str, family: LanguageFamily, initial_state: CommentLexState) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut inside_string = initial_state.quote;
    let mut escaped = initial_state.escaped;
    for character in line.chars() {
        if inside_string.is_some() && escaped {
            escaped = false;
            continue;
        }
        if inside_string.is_some() && character == '\\' {
            escaped = true;
            continue;
        }
        if inside_string == Some(character) {
            inside_string = None;
            current.clear();
            continue;
        }
        if inside_string.is_none()
            && (character == STRING_DELIMITER
                || (family == LanguageFamily::Script && matches!(character, '\'' | '`'))
                || (matches!(family, LanguageFamily::Python | LanguageFamily::Go)
                    && character == '\''))
        {
            inside_string = Some(character);
            current.clear();
            continue;
        }
        let part = inside_string.is_none()
            && (character.is_ascii_alphanumeric() || character == IDENTIFIER_JOINER);
        if part {
            if current.len() <= MAX_SYMBOL_BYTES {
                current.push(character);
            }
            continue;
        }
        if !current.is_empty() && current.len() <= MAX_SYMBOL_BYTES {
            tokens.push(std::mem::take(&mut current));
            if tokens.len() >= MAX_LINE_TOKENS {
                return tokens;
            }
        }
        current.clear();
    }
    if !current.is_empty() && current.len() <= MAX_SYMBOL_BYTES && tokens.len() < MAX_LINE_TOKENS {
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

fn arrow_definition(
    family: LanguageFamily,
    line: &str,
    initial_state: CommentLexState,
) -> Option<String> {
    if family != LanguageFamily::Script || !line.contains("=>") {
        return None;
    }
    let target = assignment_target(line)?;
    let tokens = identifiers(target, family, initial_state);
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

fn rust_keyword_definition(code: &str, tokens: &[String]) -> Option<String> {
    let trimmed = code.trim_start();
    if let Some(visibility) = trimmed.strip_prefix("pub(") {
        let end = visibility.find(')')?;
        return keyword_definition(
            LanguageFamily::Rust,
            &identifiers(&visibility[end + 1..], LanguageFamily::Rust, CommentLexState::default()),
        );
    }
    keyword_definition(LanguageFamily::Rust, tokens)
}

fn public_surface_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    PUBLIC_SURFACE_PREFIXES.iter().any(|prefix| trimmed.starts_with(prefix))
        || trimmed.contains(PUBLIC_SURFACE_MARKER)
}

fn quoted_specifier(expression: &str) -> Option<String> {
    let expression = expression.trim_start();
    let quote = expression.chars().next().filter(|character| matches!(character, '"' | '\''))?;
    let content = expression.strip_prefix(quote)?;
    let end = content.find(quote)?;
    (!content[..end].is_empty()).then(|| content[..end].to_string())
}

fn import_specifier(family: LanguageFamily, line: &str) -> Option<(String, bool)> {
    let trimmed = line.trim();
    match family {
        LanguageFamily::Rust => None,
        LanguageFamily::Script => {
            let declaration_specifier = (trimmed.starts_with("import ")
                || trimmed.starts_with("export "))
            .then(|| trimmed.split_once(SCRIPT_IMPORT_MARKER).map(|(_, expression)| expression))
            .flatten();
            let expression = declaration_specifier
                .or_else(|| {
                    trimmed.split_once(SCRIPT_REQUIRE_MARKER).map(|(_, expression)| expression)
                })
                .or_else(|| {
                    trimmed.split_once(SCRIPT_IMPORT_MARKER).map(|(_, expression)| expression)
                })
                .or_else(|| trimmed.strip_prefix(SCRIPT_SIDE_EFFECT_IMPORT_PREFIX))?;
            quoted_specifier(expression).map(|specifier| (specifier, false))
        }
        LanguageFamily::Python | LanguageFamily::Go | LanguageFamily::Unknown => None,
    }
}

fn collect_rust_imports(tree: &syn::UseTree, imports: &mut Vec<String>) {
    let mut pending = vec![(tree, Vec::<String>::new())];
    while let Some((tree, mut prefix)) = pending.pop() {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                pending.push((&path.tree, prefix));
            }
            syn::UseTree::Name(name) => {
                prefix.push(name.ident.to_string());
                imports.push(prefix.join("::"));
            }
            syn::UseTree::Rename(rename) => {
                prefix.push(rename.ident.to_string());
                imports.push(prefix.join("::"));
            }
            syn::UseTree::Glob(_) => imports.push(prefix.join("::")),
            syn::UseTree::Group(group) => {
                for tree in group.items.iter().rev() {
                    pending.push((tree, prefix.clone()));
                }
            }
        }
    }
}

fn rust_import_specifiers(source: &str) -> Result<Vec<String>> {
    let mut nesting_depth = 0;
    for character in source.bytes() {
        match character {
            b'{' => {
                nesting_depth += 1;
                if nesting_depth > MAX_RUST_IMPORT_NESTING_DEPTH {
                    return Err(Error::Validation {
                        reason: format!(
                            "review Rust import exceeds maximum nesting depth of {MAX_RUST_IMPORT_NESTING_DEPTH}"
                        ),
                    });
                }
            }
            b'}' if nesting_depth > 0 => nesting_depth -= 1,
            _ => {}
        }
    }
    let item = syn::parse_str::<syn::ItemUse>(&format!("{source};")).map_err(|error| {
        Error::Validation { reason: format!("review Rust import cannot be parsed: {error}") }
    })?;
    let mut imports = Vec::new();
    collect_rust_imports(&item.tree, &mut imports);
    Ok(imports)
}

#[derive(Clone, Copy, Default)]
enum RustLexState {
    #[default]
    Code,
    BlockComment(usize),
    String(bool),
    RawString(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateState {
    Text,
    Expression(usize),
}

#[derive(Clone, Default)]
struct TemplateStack(Option<Arc<TemplateNode>>);

#[derive(PartialEq, Eq)]
struct TemplateNode {
    state: TemplateState,
    parent: Option<Arc<TemplateNode>>,
    depth: usize,
}

impl TemplateStack {
    fn same_as(&self, other: &Self) -> bool {
        self.0 == other.0
    }

    fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |node| node.depth)
    }

    fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn last(&self) -> Option<TemplateState> {
        self.0.as_ref().map(|node| node.state)
    }

    fn push(&mut self, state: TemplateState) {
        let depth = self.len() + 1;
        self.0 = Some(Arc::new(TemplateNode { state, parent: self.0.clone(), depth }));
    }

    fn pop(&mut self) {
        self.0 = self.0.as_ref().and_then(|node| node.parent.clone());
    }

    fn replace_last(&mut self, state: TemplateState) {
        if let Some(node) = &self.0 {
            self.0 = Some(Arc::new(TemplateNode {
                state,
                parent: node.parent.clone(),
                depth: node.depth,
            }));
        }
    }
}

#[derive(Clone, Default)]
struct CommentLexState {
    block_comment: bool,
    quote: Option<char>,
    python_triple_quote: Option<char>,
    template_states: TemplateStack,
    template_overflow: bool,
    go_raw_string: bool,
    escaped: bool,
}

impl CommentLexState {
    fn same_as(&self, other: &Self) -> bool {
        self.block_comment == other.block_comment
            && self.quote == other.quote
            && self.python_triple_quote == other.python_triple_quote
            && self.template_states.same_as(&other.template_states)
            && self.template_overflow == other.template_overflow
            && self.go_raw_string == other.go_raw_string
            && self.escaped == other.escaped
    }
}

fn push_comment_checkpoint(
    checkpoints: &mut Vec<(usize, CommentLexState)>,
    line: usize,
    state: &CommentLexState,
    remaining_bytes: &mut usize,
) -> Result<()> {
    if checkpoints.last().is_some_and(|(_, previous)| previous.same_as(state)) {
        return Ok(());
    }
    let previous_capacity = checkpoints.capacity();
    checkpoints.try_reserve(1).map_err(|_| Error::Validation {
        reason: COMMENT_LINE_STATES_ALLOCATION_FAILURE_REASON.to_string(),
    })?;
    let allocated_bytes = (checkpoints.capacity() - previous_capacity)
        .checked_mul(std::mem::size_of::<(usize, CommentLexState)>())
        .ok_or_else(|| Error::Validation {
            reason: COMMENT_LINE_STATES_ALLOCATION_LIMIT_REASON.to_string(),
        })?;
    *remaining_bytes = remaining_bytes.checked_sub(allocated_bytes).ok_or_else(|| {
        Error::Validation { reason: COMMENT_LINE_STATES_ALLOCATION_LIMIT_REASON.to_string() }
    })?;
    checkpoints.push((line, state.clone()));
    Ok(())
}

pub(crate) fn comment_line_states(
    family: LanguageFamily,
    source: &str,
    remaining_bytes: &mut usize,
) -> Result<CommentLineStates> {
    let mut checkpoints = Vec::new();
    let mut rust_state = RustLexState::Code;
    let mut comment_state = CommentLexState::default();
    let mut line_count = 0;
    for (line_index, line) in source.lines().enumerate() {
        line_count = line_index + 1;
        push_comment_checkpoint(&mut checkpoints, line_index, &comment_state, remaining_bytes)?;
        let _ = comment_free_line(family, line, &mut rust_state, &mut comment_state);
    }
    push_comment_checkpoint(&mut checkpoints, line_count, &comment_state, remaining_bytes)?;
    Ok(CommentLineStates { checkpoints, line_count })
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

#[derive(Clone, Copy)]
struct RustLocatedToken<'a> {
    kind: RustCodeToken<'a>,
    start: usize,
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

fn rust_code_tokens(code: &str) -> Vec<RustLocatedToken<'_>> {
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
            tokens.push(RustLocatedToken { kind: RustCodeToken::Word(&code[start..index]), start });
            continue;
        }
        let kind = match bytes[index] {
            b'{' => RustCodeToken::OpenBrace,
            b'}' => RustCodeToken::CloseBrace,
            b'(' => RustCodeToken::OpenParen,
            b')' => RustCodeToken::CloseParen,
            b'[' => RustCodeToken::OpenBracket,
            b']' => RustCodeToken::CloseBracket,
            b'!' => RustCodeToken::Bang,
            b';' => RustCodeToken::Semicolon,
            _ => RustCodeToken::Other,
        };
        tokens.push(RustLocatedToken { kind, start: index });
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

fn comment_free_line(
    family: LanguageFamily,
    line: &str,
    rust_state: &mut RustLexState,
    comment_state: &mut CommentLexState,
) -> String {
    if family == LanguageFamily::Rust {
        return rust_code_line(line, rust_state);
    }
    let bytes = line.as_bytes();
    let mut code = vec![b' '; bytes.len()];
    let mut index = 0;
    while index < bytes.len() {
        if family == LanguageFamily::Script && comment_state.template_overflow {
            break;
        }
        if family == LanguageFamily::Script
            && matches!(comment_state.template_states.last(), Some(TemplateState::Text))
        {
            if bytes[index] == b'`' {
                comment_state.template_states.pop();
                index += 1;
            } else if bytes[index] == b'\\' {
                index = index.saturating_add(2).min(bytes.len());
            } else if bytes.get(index..index + 2) == Some(b"${") {
                if comment_state.template_states.len() >= MAX_TEMPLATE_STATE_DEPTH {
                    comment_state.template_overflow = true;
                    break;
                }
                comment_state.template_states.push(TemplateState::Expression(0));
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if family == LanguageFamily::Go && comment_state.go_raw_string {
            if bytes[index] == b'`' {
                comment_state.go_raw_string = false;
            }
            index += 1;
            continue;
        }
        if let Some(quote) = comment_state.python_triple_quote {
            let delimiter = [quote as u8; PYTHON_TRIPLE_QUOTE_WIDTH];
            if bytes.get(index..index + PYTHON_TRIPLE_QUOTE_WIDTH) == Some(delimiter.as_slice()) {
                comment_state.python_triple_quote = None;
                index += PYTHON_TRIPLE_QUOTE_WIDTH;
            } else {
                index += 1;
            }
            continue;
        }
        if comment_state.block_comment {
            if bytes.get(index..index + 2) == Some(b"*/") {
                comment_state.block_comment = false;
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        let character = char::from(bytes[index]);
        if let Some(quote) = comment_state.quote {
            code[index] = bytes[index];
            if comment_state.escaped {
                comment_state.escaped = false;
            } else if character == '\\' {
                comment_state.escaped = true;
            } else if character == quote {
                comment_state.quote = None;
            }
            index += 1;
            continue;
        }
        if family == LanguageFamily::Go && character == '`' {
            comment_state.go_raw_string = true;
            index += 1;
            continue;
        }
        if family == LanguageFamily::Python
            && (character == '\'' || character == '"')
            && bytes.get(index..index + PYTHON_TRIPLE_QUOTE_WIDTH)
                == Some([character as u8; PYTHON_TRIPLE_QUOTE_WIDTH].as_slice())
        {
            comment_state.python_triple_quote = Some(character);
            index += PYTHON_TRIPLE_QUOTE_WIDTH;
            continue;
        }
        if character == '"'
            || (family == LanguageFamily::Go && character == '\'')
            || (family == LanguageFamily::Script && character == '\'')
            || (family == LanguageFamily::Python && character == '\'')
        {
            comment_state.quote = Some(character);
            code[index] = bytes[index];
            index += 1;
            continue;
        }
        if family == LanguageFamily::Script && character == '`' {
            if comment_state.template_states.len() >= MAX_TEMPLATE_STATE_DEPTH {
                comment_state.template_overflow = true;
                break;
            }
            comment_state.template_states.push(TemplateState::Text);
            index += 1;
            continue;
        }
        if family == LanguageFamily::Script
            && let Some(TemplateState::Expression(depth)) = comment_state.template_states.last()
        {
            if character == '}' {
                if depth == 0 {
                    comment_state.template_states.pop();
                } else {
                    comment_state
                        .template_states
                        .replace_last(TemplateState::Expression(depth - 1));
                    code[index] = bytes[index];
                }
                index += 1;
                continue;
            }
            if character == '{' {
                comment_state
                    .template_states
                    .replace_last(TemplateState::Expression(depth.saturating_add(1)));
            }
        }
        if family == LanguageFamily::Python && character == PYTHON_COMMENT_MARKER {
            break;
        }
        if family == LanguageFamily::Script || family == LanguageFamily::Go {
            if bytes.get(index..index + 2) == Some(b"//") {
                break;
            }
            if bytes.get(index..index + 2) == Some(b"/*") {
                comment_state.block_comment = true;
                index += 2;
                continue;
            }
            code[index] = bytes[index];
        } else {
            code[index] = bytes[index];
        }
        index += 1;
    }
    String::from_utf8_lossy(&code).into_owned()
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

fn reserve_rust_scope_snapshot(bytes: usize, allocated_bytes: &mut usize) -> Result<()> {
    let total_bytes = allocated_bytes.checked_add(bytes).ok_or_else(|| Error::Validation {
        reason: "Rust scope snapshot size overflowed".into(),
    })?;
    if total_bytes > MAX_RUST_SCOPE_SNAPSHOT_BYTES {
        return Err(Error::Validation {
            reason: "Rust scope snapshots exceed the allocation limit".into(),
        });
    }
    *allocated_bytes = total_bytes;
    Ok(())
}

fn rust_scope_snapshot(
    modules: &[(usize, String)],
    allocated_bytes: &mut usize,
) -> Result<Vec<String>> {
    let vector_bytes =
        modules.len().checked_mul(std::mem::size_of::<String>()).ok_or_else(|| {
            Error::Validation { reason: "Rust scope snapshot size overflowed".into() }
        })?;
    let name_bytes = modules.iter().try_fold(0usize, |total, (_, name)| {
        total.checked_add(name.len()).ok_or_else(|| Error::Validation {
            reason: "Rust scope snapshot size overflowed".into(),
        })
    })?;
    let snapshot_bytes = vector_bytes.checked_add(name_bytes).ok_or_else(|| Error::Validation {
        reason: "Rust scope snapshot size overflowed".into(),
    })?;
    reserve_rust_scope_snapshot(snapshot_bytes, allocated_bytes)?;
    Ok(modules.iter().map(|(_, name)| name.clone()).collect())
}

fn clone_rust_scope_snapshot(scope: &[String], allocated_bytes: &mut usize) -> Result<Vec<String>> {
    let vector_bytes = scope.len().checked_mul(std::mem::size_of::<String>()).ok_or_else(|| {
        Error::Validation { reason: "Rust scope snapshot size overflowed".into() }
    })?;
    let name_bytes = scope.iter().try_fold(0usize, |total, name| {
        total.checked_add(name.len()).ok_or_else(|| Error::Validation {
            reason: "Rust scope snapshot size overflowed".into(),
        })
    })?;
    let snapshot_bytes = vector_bytes.checked_add(name_bytes).ok_or_else(|| Error::Validation {
        reason: "Rust scope snapshot size overflowed".into(),
    })?;
    reserve_rust_scope_snapshot(snapshot_bytes, allocated_bytes)?;
    Ok(scope.to_vec())
}

fn precise_capture(code: &str) -> bool {
    code.strip_prefix("use").is_some_and(|rest| rest.trim_start().starts_with('<'))
}

fn record_rust_import(
    line: &mut RustLineScope,
    source: &str,
    scope: &[String],
    allocated_bytes: &mut usize,
) -> Result<()> {
    match rust_import_specifiers(source) {
        Ok(specifiers) => {
            for specifier in specifiers {
                let scope = clone_rust_scope_snapshot(scope, allocated_bytes)?;
                line.imports.push((specifier, scope));
            }
        }
        Err(error) => line.unreadable_import = Some(error.to_string()),
    }
    Ok(())
}

pub(crate) fn rust_module_scopes(source: &str) -> Result<Vec<RustLineScope>> {
    let line_count = source.lines().count();
    let scope_bytes = line_count
        .checked_mul(std::mem::size_of::<RustLineScope>())
        .ok_or_else(|| Error::Validation { reason: "Rust line scope size overflowed".into() })?;
    if scope_bytes > MAX_RUST_LINE_SCOPE_BYTES {
        return Err(Error::Validation {
            reason: "Rust line scopes exceed the allocation limit".into(),
        });
    }
    let mut scopes = Vec::with_capacity(line_count);
    let mut modules = Vec::<(usize, String)>::new();
    let mut depth = 0usize;
    let mut state = RustLexState::Code;
    let mut awaiting_name = false;
    let mut pending_module = None;
    let mut pending_import: Option<(usize, String, Vec<String>)> = None;
    let mut macro_delimiters = Vec::new();
    let mut awaiting_macro_group = false;
    let mut scope_snapshot_bytes = 0usize;
    for line in source.lines() {
        scopes.push(RustLineScope {
            external_modules: Vec::new(),
            imports: Vec::new(),
            unreadable_import: None,
            lex_state: state,
        });
        let line_index = scopes.len() - 1;
        let code = rust_code_line(line, &mut state);
        let code_tokens = rust_code_tokens(&code);
        let mut index = 0;
        if let Some((start_line, mut import, scope)) = pending_import.take() {
            if let Some((semicolon_index, semicolon)) = code_tokens
                .iter()
                .enumerate()
                .find(|(_, token)| token.kind == RustCodeToken::Semicolon)
            {
                import.push('\n');
                import.push_str(&code[..semicolon.start]);
                record_rust_import(
                    &mut scopes[start_line],
                    &import,
                    &scope,
                    &mut scope_snapshot_bytes,
                )?;
                index = semicolon_index + 1;
            } else {
                import.push('\n');
                import.push_str(&code);
                pending_import = Some((start_line, import, scope));
            }
        }
        if pending_import.is_some() {
            continue;
        }
        while let Some(located) = code_tokens.get(index).copied() {
            let token = located.kind;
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
            if awaiting_macro_group {
                awaiting_macro_group = false;
                if let Some(close) = rust_group_close(token) {
                    macro_delimiters.push(close);
                    index += 1;
                    continue;
                }
            }
            let macro_name = token == RustCodeToken::Word("macro_rules")
                && code_tokens.get(index + 1).map(|next| next.kind) == Some(RustCodeToken::Bang)
                && matches!(
                    code_tokens.get(index + 2).map(|next| next.kind),
                    Some(RustCodeToken::Word(_))
                );
            let group_offset = if macro_name {
                RUST_MACRO_DEFINITION_GROUP_OFFSET
            } else {
                RUST_MACRO_INVOCATION_GROUP_OFFSET
            };
            let group_index = index + group_offset;
            if matches!(token, RustCodeToken::Word(_))
                && code_tokens.get(index + 1).map(|next| next.kind) == Some(RustCodeToken::Bang)
            {
                if let Some(close) =
                    code_tokens.get(group_index).and_then(|next| rust_group_close(next.kind))
                {
                    macro_delimiters.push(close);
                    pending_module = None;
                    awaiting_name = false;
                    index = group_index + 1;
                    continue;
                }
                if code_tokens.get(group_index).is_none() {
                    awaiting_macro_group = true;
                    pending_module = None;
                    awaiting_name = false;
                    index = group_index;
                    continue;
                }
            }
            match token {
                RustCodeToken::Word(name) if awaiting_name => {
                    pending_module = Some((
                        line_index,
                        name.to_string(),
                        rust_scope_snapshot(&modules, &mut scope_snapshot_bytes)?,
                    ));
                    awaiting_name = false;
                }
                RustCodeToken::Word("mod") => {
                    pending_module = None;
                    awaiting_name = true;
                }
                RustCodeToken::Word("use") if !precise_capture(&code[located.start..]) => {
                    if let Some(end) = code_tokens
                        .iter()
                        .skip(index + 1)
                        .find(|next| next.kind == RustCodeToken::Semicolon)
                        .map(|next| next.start)
                        && let Some(source) = code.get(located.start..end)
                    {
                        let scope = rust_scope_snapshot(&modules, &mut scope_snapshot_bytes)?;
                        record_rust_import(
                            &mut scopes[line_index],
                            source,
                            &scope,
                            &mut scope_snapshot_bytes,
                        )?;
                    } else {
                        let scope = rust_scope_snapshot(&modules, &mut scope_snapshot_bytes)?;
                        pending_import =
                            Some((line_index, code[located.start..].to_string(), scope));
                        break;
                    }
                    pending_module = None;
                    awaiting_name = false;
                }
                RustCodeToken::OpenBrace => {
                    depth += 1;
                    if let Some((_, name, _)) = pending_module.take() {
                        if modules.len() >= MAX_RUST_MODULE_NESTING {
                            return Err(Error::Validation {
                                reason: "Rust module nesting exceeds the scope limit".into(),
                            });
                        }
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
    Ok(scopes)
}

pub(crate) fn tokenize_hunk(
    path: &str,
    hunk: &DiffHunk,
    module_scopes: &[RustLineScope],
    comment_line_states: Option<&CommentLineStates>,
) -> Result<HunkTokens> {
    let family = language_family(path);
    let mut tokens =
        HunkTokens { function_context: function_context(&hunk.header), ..HunkTokens::default() };
    let mut comment_lex_state = CommentLexState::default();
    if family != LanguageFamily::Rust
        && let Some(states) = comment_line_states
    {
        let preceding_lines = usize::try_from(hunk.new_start.saturating_sub(1)).map_err(|_| {
            Error::Validation { reason: "review hunk line index does not fit in usize".to_string() }
        })?;
        let state_index = preceding_lines.min(states.line_count);
        comment_lex_state = states.state_at(state_index).cloned().ok_or_else(|| {
            Error::Validation { reason: "review comment lexer state is unavailable".to_string() }
        })?;
    }
    for line in &hunk.lines {
        let content = line.content.as_str();
        match line.origin {
            DiffLineOrigin::Addition => tokens.additions = tokens.additions.saturating_add(1),
            DiffLineOrigin::Deletion => {
                tokens.deletions = tokens.deletions.saturating_add(1);
                continue;
            }
            DiffLineOrigin::Context => {}
        }
        let line_scope_index = line
            .new_lineno
            .and_then(|number| number.checked_sub(1))
            .map(usize::try_from)
            .transpose()
            .map_err(|_| Error::Validation {
                reason: "review Rust line index does not fit in usize".to_string(),
            })?;
        let line_scope = line_scope_index.and_then(|index| module_scopes.get(index));
        let mut rust_lex_state = if family == LanguageFamily::Rust {
            line_scope
                .ok_or_else(|| Error::Validation {
                    reason: "review Rust import module scope is unavailable".to_string(),
                })?
                .lex_state
        } else {
            RustLexState::Code
        };
        let initial_state = comment_lex_state.clone();
        let code = comment_free_line(family, content, &mut rust_lex_state, &mut comment_lex_state);
        if line.origin == DiffLineOrigin::Context {
            continue;
        }
        if family == LanguageFamily::Rust {
            let line_scope = line_scope.ok_or_else(|| Error::Validation {
                reason: "review Rust import module scope is unavailable".to_string(),
            })?;
            tokens.import_specifiers.extend(line_scope.imports.iter().cloned());
            tokens.module_specifiers.extend(line_scope.external_modules.iter().cloned());
        } else if let Some((specifier, module_declaration)) = import_specifier(family, &code) {
            if module_declaration {
                tokens.module_specifiers.insert((specifier, Vec::new()));
            } else {
                tokens.import_specifiers.insert((specifier, Vec::new()));
            }
        }
        tokens.public_surface = tokens.public_surface || public_surface_line(&code);
        let line_tokens = identifiers(&code, family, initial_state.clone());
        let defined = if family == LanguageFamily::Rust {
            rust_keyword_definition(&code, &line_tokens)
        } else {
            keyword_definition(family, &line_tokens)
        }
        .or_else(|| arrow_definition(family, &code, initial_state));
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
    if tokens.definitions.is_empty()
        && let Some(stem) = path_stem(path).filter(|stem| usable_symbol(stem))
        && tokens.references.remove(stem)
    {
        tokens.definitions.insert(stem.to_string());
    }
    Ok(tokens)
}
