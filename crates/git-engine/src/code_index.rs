use std::ops::Range;
use std::time::{Duration, Instant};

use shared_errors::{CodeIndexSkip, Error, Result};
use tree_sitter::{Node, ParseOptions, Parser, Point};

use crate::repository::open_repository;
use crate::structural_identity::BlobOid;
use crate::structural_parse::{
    MAX_STRUCTURAL_DEPTH, MAX_STRUCTURAL_NODES, MAX_STRUCTURAL_PARSE_DURATION, StructuralLanguage,
    grammar_for,
};

pub const CODE_INDEX_MAX_BLOB_BYTES: usize = 512 * 1024;
pub const CODE_INDEX_MAX_CHUNK_BYTES: usize = 4 * 1024;

const FIRST_LINE_NUMBER: usize = 1;
const JSON_KEY_KIND: &str = "pair";
const JSON_DOCUMENT_KIND: &str = "document";
const NAME_FIELD: &str = "name";
const KEY_FIELD: &str = "key";
const IMPL_TYPE_FIELD: &str = "type";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Enum,
    Union,
    Trait,
    Impl,
    Module,
    Constant,
    Static,
    TypeAlias,
    Macro,
    Class,
    Interface,
    Key,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobSymbol {
    pub name: String,
    pub kind: SymbolKind,
    pub bytes: Range<usize>,
    pub lines: Range<usize>,
    pub chunk: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeIndexLimits {
    pub max_blob_bytes: usize,
    pub max_chunk_bytes: usize,
    pub parse_timeout: Duration,
}

impl Default for CodeIndexLimits {
    fn default() -> Self {
        Self {
            max_blob_bytes: CODE_INDEX_MAX_BLOB_BYTES,
            max_chunk_bytes: CODE_INDEX_MAX_CHUNK_BYTES,
            parse_timeout: MAX_STRUCTURAL_PARSE_DURATION,
        }
    }
}

pub fn blob_symbols(
    repo_path: &str,
    blob_oid: &str,
    language: StructuralLanguage,
) -> Result<Vec<BlobSymbol>> {
    blob_symbols_with_limits(repo_path, blob_oid, language, CodeIndexLimits::default())
}

pub fn blob_symbols_with_limits(
    repo_path: &str,
    blob_oid: &str,
    language: StructuralLanguage,
    limits: CodeIndexLimits,
) -> Result<Vec<BlobSymbol>> {
    let blob_oid = BlobOid::parse(blob_oid)?;
    let repository = open_repository(repo_path)?;
    let oid = crate::validation::parse_repository_oid(&repository, blob_oid.as_str()).map_err(
        |error| Error::Git { operation: "parse_code_index_oid", detail: error.to_string() },
    )?;
    let odb = repository.odb().map_err(|error| Error::Git {
        operation: "open_code_index_odb",
        detail: error.to_string(),
    })?;
    let (size, _) = odb.read_header(oid).map_err(|error| Error::Git {
        operation: "read_code_index_header",
        detail: error.to_string(),
    })?;
    if size > limits.max_blob_bytes {
        return Err(skipped(CodeIndexSkip::Oversize { bytes: size, limit: limits.max_blob_bytes }));
    }
    let blob = repository.find_blob(oid).map_err(|error| Error::Git {
        operation: "read_code_index_blob",
        detail: error.to_string(),
    })?;
    extract_symbols(blob.content(), language, limits)
}

fn skipped(reason: CodeIndexSkip) -> Error {
    Error::CodeIndexSkipped { reason }
}

fn extract_symbols(
    source: &[u8],
    language: StructuralLanguage,
    limits: CodeIndexLimits,
) -> Result<Vec<BlobSymbol>> {
    if language == StructuralLanguage::VueScript {
        return Err(skipped(CodeIndexSkip::UnsupportedLanguage));
    }
    if source.len() > limits.max_blob_bytes {
        return Err(skipped(CodeIndexSkip::Oversize {
            bytes: source.len(),
            limit: limits.max_blob_bytes,
        }));
    }
    if source.contains(&0) {
        return Err(skipped(CodeIndexSkip::Binary));
    }
    let text = std::str::from_utf8(source).map_err(|_| skipped(CodeIndexSkip::NotUtf8))?;
    let mut parser = Parser::new();
    parser.set_language(&grammar_for(language)).map_err(|error| Error::Git {
        operation: "set_code_index_language",
        detail: error.to_string(),
    })?;
    let started = Instant::now();
    let mut timed_out = false;
    let mut on_progress = |_: &tree_sitter::ParseState| {
        if started.elapsed() >= limits.parse_timeout {
            timed_out = true;
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    };
    let mut read = |offset: usize, _: Point| &source[offset..];
    let tree = parser.parse_with_options(
        &mut read,
        None,
        Some(ParseOptions::new().progress_callback(&mut on_progress)),
    );
    if timed_out || started.elapsed() >= limits.parse_timeout {
        return Err(skipped(CodeIndexSkip::ParseTimeout));
    }
    let tree = tree.ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
    let root = tree.root_node();
    if root.has_error() || root.is_missing() {
        return Err(skipped(CodeIndexSkip::MalformedSyntax));
    }
    collect_symbols(root, text, language, limits, started)
}

fn collect_symbols(
    root: Node<'_>,
    text: &str,
    language: StructuralLanguage,
    limits: CodeIndexLimits,
    started: Instant,
) -> Result<Vec<BlobSymbol>> {
    let mut symbols = Vec::new();
    let mut visited = 0usize;
    let mut pending = vec![(root, 0usize)];
    while let Some((node, depth)) = pending.pop() {
        visited += 1;
        if visited > MAX_STRUCTURAL_NODES || depth > MAX_STRUCTURAL_DEPTH {
            return Err(skipped(CodeIndexSkip::NodeBudget));
        }
        if started.elapsed() >= limits.parse_timeout {
            return Err(skipped(CodeIndexSkip::ParseTimeout));
        }
        if let Some(kind) = symbol_kind(language, node)
            && let Some(symbol) = build_symbol(node, kind, language, text, limits)?
        {
            symbols.push(symbol);
        }
        let count = node.child_count();
        for index in (0..count).rev() {
            let child =
                node.child(index).ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
            pending.push((child, depth + 1));
        }
    }
    Ok(symbols)
}

fn symbol_kind(language: StructuralLanguage, node: Node<'_>) -> Option<SymbolKind> {
    let kind = node.kind();
    match language {
        StructuralLanguage::Rust => match kind {
            "function_item" => Some(SymbolKind::Function),
            "struct_item" => Some(SymbolKind::Struct),
            "enum_item" => Some(SymbolKind::Enum),
            "union_item" => Some(SymbolKind::Union),
            "trait_item" => Some(SymbolKind::Trait),
            "impl_item" => Some(SymbolKind::Impl),
            "mod_item" => Some(SymbolKind::Module),
            "const_item" => Some(SymbolKind::Constant),
            "static_item" => Some(SymbolKind::Static),
            "type_item" => Some(SymbolKind::TypeAlias),
            "macro_definition" => Some(SymbolKind::Macro),
            _ => None,
        },
        StructuralLanguage::TypeScript | StructuralLanguage::Tsx => match kind {
            "function_declaration" => Some(SymbolKind::Function),
            "method_definition" => Some(SymbolKind::Method),
            "class_declaration" | "abstract_class_declaration" => Some(SymbolKind::Class),
            "interface_declaration" => Some(SymbolKind::Interface),
            "type_alias_declaration" => Some(SymbolKind::TypeAlias),
            "enum_declaration" => Some(SymbolKind::Enum),
            "internal_module" => Some(SymbolKind::Module),
            _ => None,
        },
        StructuralLanguage::Json => (kind == JSON_KEY_KIND
            && node
                .parent()
                .and_then(|object| object.parent())
                .is_some_and(|document| document.kind() == JSON_DOCUMENT_KIND))
        .then_some(SymbolKind::Key),
        StructuralLanguage::VueScript => None,
    }
}

fn name_node<'tree>(node: Node<'tree>, kind: SymbolKind) -> Option<Node<'tree>> {
    let field = match kind {
        SymbolKind::Impl => IMPL_TYPE_FIELD,
        SymbolKind::Key => KEY_FIELD,
        _ => NAME_FIELD,
    };
    node.child_by_field_name(field)
}

fn build_symbol(
    node: Node<'_>,
    kind: SymbolKind,
    language: StructuralLanguage,
    text: &str,
    limits: CodeIndexLimits,
) -> Result<Option<BlobSymbol>> {
    let Some(name_syntax) = name_node(node, kind) else {
        return Ok(None);
    };
    let raw = name_syntax
        .utf8_text(text.as_bytes())
        .map_err(|_| skipped(CodeIndexSkip::TreeInconsistent))?;
    let name = if language == StructuralLanguage::Json {
        serde_json::from_str::<String>(raw).map_err(|_| skipped(CodeIndexSkip::TreeInconsistent))?
    } else {
        raw.to_owned()
    };
    let bytes = node.start_byte()..node.end_byte();
    let lines = (node.start_position().row + FIRST_LINE_NUMBER)
        ..(node.end_position().row + FIRST_LINE_NUMBER);
    let mut chunk_end = bytes.end.min(bytes.start + limits.max_chunk_bytes);
    while !text.is_char_boundary(chunk_end) {
        chunk_end -= 1;
    }
    Ok(Some(BlobSymbol { name, kind, chunk: bytes.start..chunk_end, bytes, lines }))
}
