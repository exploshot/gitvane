use std::ops::Range;
use std::path::Path;
use std::time::Instant;

use git2::{AttrCheckFlags, AttrValue, Repository};
use shared_errors::{CodeIndexSkip, Error, Result};
use tree_sitter::{Node, ParseOptions, Parser, Point};

use crate::diff::head_tree;
use crate::file_inspection::tracked_files;
use crate::repository::{git_err, open_repository};
use crate::structural_parse::{
    MAX_STRUCTURAL_DEPTH, MAX_STRUCTURAL_NODES, MAX_STRUCTURAL_PARSE_DURATION, StructuralLanguage,
    grammar_for, language_for_path,
};

pub const CODE_INDEX_MAX_BLOB_BYTES: usize = 512 * 1024;
const REGULAR_FILE_MODES: [i32; 2] = [0o100_644, 0o100_755];
const LINGUIST_ATTRIBUTES: [&str; 2] = ["linguist-vendored", "linguist-generated"];
const ATTRIBUTE_TRUE: &str = "true";
const ATTRIBUTE_FALSE: &str = "false";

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
    pub lines: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexableFile {
    pub path: String,
    pub blob_oid: String,
}

pub struct CodeIndexReader {
    repository: Repository,
}

impl CodeIndexReader {
    pub fn open(repo_path: &str) -> Result<Self> {
        Ok(Self { repository: open_repository(repo_path)? })
    }

    pub fn head_tree(&self) -> Result<Option<String>> {
        Ok(head_tree(&self.repository)?.map(|tree| tree.id().to_string()))
    }

    pub fn tree_files(&self, tree: &str) -> Result<Vec<IndexableFile>> {
        Ok(tracked_files(&self.repository, Some(tree))?
            .into_iter()
            .filter(|file| REGULAR_FILE_MODES.contains(&file.mode))
            .filter_map(|file| {
                let path = std::str::from_utf8(&file.path).ok()?.to_owned();
                Some(IndexableFile { path, blob_oid: file.id.to_string() })
            })
            .collect())
    }

    pub fn is_ignored(&self, path: &str) -> Result<bool> {
        self.repository
            .is_path_ignored(Path::new(path))
            .map_err(|error| git_err("check_code_index_ignore", error))
    }

    pub fn linguist_exclusion(&self, path: &str) -> Result<Option<bool>> {
        let mut decided = None;
        for name in LINGUIST_ATTRIBUTES {
            let value = self
                .repository
                .get_attr_bytes(Path::new(path), name, AttrCheckFlags::FILE_THEN_INDEX)
                .map_err(|error| git_err("read_code_index_attribute", error))?;
            match AttrValue::from_bytes(value) {
                AttrValue::True | AttrValue::String(ATTRIBUTE_TRUE) => return Ok(Some(true)),
                AttrValue::False | AttrValue::String(ATTRIBUTE_FALSE) => decided = Some(false),
                _ => {}
            }
        }
        Ok(decided)
    }

    pub fn text(&self, blob_oid: &str) -> Result<String> {
        let oid = crate::validation::parse_repository_oid(&self.repository, blob_oid)
            .map_err(|error| git_err("parse_code_index_oid", error))?;
        let odb = self.repository.odb().map_err(|error| git_err("open_code_index_odb", error))?;
        let size = match odb.read_header(oid) {
            Ok((size, _)) => size,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return Err(skipped(CodeIndexSkip::Absent));
            }
            Err(error) => return Err(git_err("read_code_index_header", error)),
        };
        if size > CODE_INDEX_MAX_BLOB_BYTES {
            return Err(skipped(CodeIndexSkip::Oversize {
                bytes: size,
                limit: CODE_INDEX_MAX_BLOB_BYTES,
            }));
        }
        let blob = self
            .repository
            .find_blob(oid)
            .map_err(|error| git_err("read_code_index_blob", error))?;
        if blob.content().contains(&0) {
            return Err(skipped(CodeIndexSkip::Binary));
        }
        std::str::from_utf8(blob.content())
            .map(str::to_owned)
            .map_err(|_| skipped(CodeIndexSkip::NotUtf8))
    }
}

fn skipped(reason: CodeIndexSkip) -> Error {
    Error::CodeIndexSkipped { reason }
}

pub fn code_symbols(path: &str, text: &str) -> Result<Vec<BlobSymbol>> {
    let language = language_for_path(path)
        .filter(|language| *language != StructuralLanguage::VueScript)
        .ok_or_else(|| skipped(CodeIndexSkip::UnsupportedLanguage))?;
    let source = text.as_bytes();
    let mut parser = Parser::new();
    parser.set_language(&grammar_for(language)).map_err(|error| Error::Git {
        operation: "set_code_index_language",
        detail: error.to_string(),
    })?;
    let started = Instant::now();
    let mut timed_out = false;
    let mut on_progress = |_: &tree_sitter::ParseState| {
        if started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION {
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
    if timed_out || started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION {
        return Err(skipped(CodeIndexSkip::ParseTimeout));
    }
    let tree = tree.ok_or_else(|| skipped(CodeIndexSkip::TreeInconsistent))?;
    let root = tree.root_node();
    if root.has_error() || root.is_missing() {
        return Err(skipped(CodeIndexSkip::MalformedSyntax));
    }
    collect_symbols(root, text, language, started)
}

fn collect_symbols(
    root: Node<'_>,
    text: &str,
    language: StructuralLanguage,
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
        if started.elapsed() >= MAX_STRUCTURAL_PARSE_DURATION {
            return Err(skipped(CodeIndexSkip::ParseTimeout));
        }
        if let Some(kind) = symbol_kind(language, node)
            && let Some(symbol) = build_symbol(node, kind, language, text)?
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
    let lines = (node.start_position().row + FIRST_LINE_NUMBER)
        ..(node.end_position().row + FIRST_LINE_NUMBER);
    Ok(Some(BlobSymbol { name, kind, lines }))
}
