use std::time::Duration;

use git_engine::structural_parse::StructuralLanguage;
use git_engine::{
    BlobSymbol, CODE_INDEX_MAX_BLOB_BYTES, CODE_INDEX_MAX_CHUNK_BYTES, CodeIndexLimits, SymbolKind,
    blob_symbols, blob_symbols_with_limits,
};
use git2::Repository;
use shared_errors::{CodeIndexSkip, Error};

use crate::common::scratch_repo_path;

const RUST_FIXTURE: &str = "pub struct Point {\n    x: i32,\n}\n\nimpl Point {\n    pub fn new(x: i32) -> Self {\n        Self { x }\n    }\n}\n\npub enum Shape {\n    Dot,\n}\n\npub trait Draw {\n    fn draw(&self);\n}\n\npub fn render() {}\n\nconst LIMIT: usize = 3;\n";

fn store(content: &[u8]) -> (String, String) {
    let path = scratch_repo_path("code-index");
    let repository = Repository::init(&path).expect("init");
    let oid = repository.blob(content).expect("blob");
    (path.to_str().expect("path").to_owned(), oid.to_string())
}

fn skip_reason(error: Error) -> CodeIndexSkip {
    match error {
        Error::CodeIndexSkipped { reason } => reason,
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn rust_fixture_yields_exact_ordered_symbols() {
    let (path, oid) = store(RUST_FIXTURE.as_bytes());
    let symbols = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect("symbols");
    assert_eq!(symbols.len(), 7);
    let summary: Vec<(&str, SymbolKind, usize, usize)> = symbols
        .iter()
        .map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.lines.start, symbol.lines.end))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Point", SymbolKind::Struct, 1, 3),
            ("Point", SymbolKind::Impl, 5, 9),
            ("new", SymbolKind::Function, 6, 8),
            ("Shape", SymbolKind::Enum, 11, 13),
            ("Draw", SymbolKind::Trait, 15, 17),
            ("render", SymbolKind::Function, 19, 19),
            ("LIMIT", SymbolKind::Constant, 21, 21),
        ]
    );
}

#[test]
fn symbol_chunks_stay_within_the_chunk_limit() {
    let body = "    let value = 1;\n".repeat(600);
    let source = format!("fn big() {{\n{body}}}\n");
    let (path, oid) = store(source.as_bytes());
    let symbols = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect("symbols");
    assert_eq!(symbols.len(), 1);
    let symbol: &BlobSymbol = &symbols[0];
    assert!(symbol.bytes.len() > CODE_INDEX_MAX_CHUNK_BYTES);
    assert_eq!(symbol.chunk.len(), CODE_INDEX_MAX_CHUNK_BYTES);
    assert_eq!(symbol.chunk.start, symbol.bytes.start);
}

#[test]
fn binary_blob_is_skipped_with_typed_reason() {
    let (path, oid) = store(&[0x7f, 0x45, 0x00, 0x01, 0x02]);
    let error = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect_err("skipped");
    assert_eq!(skip_reason(error), CodeIndexSkip::Binary);
}

#[test]
fn oversize_blob_is_skipped_with_typed_reason() {
    let content = vec![b' '; CODE_INDEX_MAX_BLOB_BYTES + 1];
    let (path, oid) = store(&content);
    let error = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect_err("skipped");
    assert_eq!(
        skip_reason(error),
        CodeIndexSkip::Oversize {
            bytes: CODE_INDEX_MAX_BLOB_BYTES + 1,
            limit: CODE_INDEX_MAX_BLOB_BYTES
        }
    );
}

#[test]
fn parse_timeout_returns_typed_error() {
    let source = "fn item() { let value = 1; }\n".repeat(12_000);
    let (path, oid) = store(source.as_bytes());
    let limits =
        CodeIndexLimits { parse_timeout: Duration::from_nanos(1), ..CodeIndexLimits::default() };
    let error = blob_symbols_with_limits(&path, &oid, StructuralLanguage::Rust, limits)
        .expect_err("timeout");
    assert_eq!(skip_reason(error), CodeIndexSkip::ParseTimeout);
}

#[test]
fn malformed_source_is_an_error_not_an_empty_list() {
    let (path, oid) = store(b"fn broken( {");
    let error = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect_err("skipped");
    assert_eq!(skip_reason(error), CodeIndexSkip::MalformedSyntax);
}
