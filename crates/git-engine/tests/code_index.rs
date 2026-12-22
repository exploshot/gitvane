use git_engine::structural_parse::StructuralLanguage;
use git_engine::{CODE_INDEX_MAX_BLOB_BYTES, SymbolKind, blob_symbols};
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
fn malformed_source_is_an_error_not_an_empty_list() {
    let (path, oid) = store(b"fn broken( {");
    let error = blob_symbols(&path, &oid, StructuralLanguage::Rust).expect_err("skipped");
    assert_eq!(skip_reason(error), CodeIndexSkip::MalformedSyntax);
}
