use git_engine::{CODE_INDEX_MAX_BLOB_BYTES, CodeIndexReader, SymbolKind, code_symbols};
use git2::Repository;
use shared_errors::{CodeIndexSkip, Error};

use crate::common::scratch_repo_path;

const RUST_FIXTURE: &str = "pub struct Point {\n    x: i32,\n}\n\nimpl Point {\n    pub fn new(x: i32) -> Self {\n        Self { x }\n    }\n}\n\npub enum Shape {\n    Dot,\n}\n\npub trait Draw {\n    fn draw(&self);\n}\n\npub fn render() {}\n\nconst LIMIT: usize = 3;\n";

fn skip_reason(error: Error) -> CodeIndexSkip {
    match error {
        Error::CodeIndexSkipped { reason } => reason,
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn rust_fixture_yields_exact_ordered_symbols() {
    let symbols = code_symbols("shape.rs", RUST_FIXTURE).expect("symbols");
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
    let path = scratch_repo_path("code-index");
    let oid = Repository::init(&path).expect("init").blob(&content).expect("blob");
    let reader = CodeIndexReader::open(path.to_str().expect("path")).expect("reader");
    let error = reader.text(&oid.to_string()).expect_err("skipped");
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
    let error = code_symbols("broken.rs", "fn broken( {").expect_err("skipped");
    assert_eq!(skip_reason(error), CodeIndexSkip::MalformedSyntax);
}
