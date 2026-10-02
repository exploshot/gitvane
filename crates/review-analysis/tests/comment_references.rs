#![allow(dead_code)]

#[path = "../src/tokens.rs"]
mod tokens;

use shared_types::{DiffHunk, DiffLine, DiffLineOrigin};

const COMMENT_CASE_COUNT: usize = 5;
const EXPECTED_REFERENCE_FLOOR: usize = 1;
const EXPECTED_TEMPLATE_REFERENCE_FLOOR: usize = 1;

fn tokenize(path: &str, source_lines: &[&str]) -> tokens::HunkTokens {
    let lines = source_lines
        .iter()
        .enumerate()
        .map(|(index, content)| DiffLine {
            origin: DiffLineOrigin::Addition,
            old_lineno: None,
            new_lineno: u32::try_from(index + 1).ok(),
            content: (*content).to_string(),
            raw_content: Vec::new(),
        })
        .collect();
    let hunk = DiffHunk {
        selection: None,
        header: String::new(),
        old_start: 0,
        old_lines: 0,
        new_start: 1,
        new_lines: u32::try_from(source_lines.len()).unwrap_or_default(),
        lines,
    };
    let scopes_source = source_lines.join("\n");
    let scopes = tokens::rust_module_scopes(&scopes_source);
    tokens::tokenize_hunk(path, &hunk, &scopes).expect("hunk tokenization succeeds")
}

#[test]
fn comment_identifiers_do_not_create_symbol_references() {
    let cases = [
        ("src/file.rs", vec!["let live_value = source_value; // phantom_dependency"]),
        ("src/file.ts", vec!["const live_value = source_value; /* phantom_dependency */"]),
        ("src/file.py", vec!["live_value = source_value # phantom_dependency"]),
        ("src/file.go", vec!["live_value := source_value // phantom_dependency"]),
        ("src/block.rs", vec!["let live_value = source_value; /*", "phantom_dependency", "*/"]),
    ];
    assert_eq!(cases.len(), COMMENT_CASE_COUNT);

    for (path, source_lines) in cases {
        let tokens = tokenize(path, &source_lines);
        assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
        assert!(!tokens.references.contains("phantom_dependency"));
        assert!(tokens.references.contains("source_value"));
    }
}

#[test]
fn template_literal_slashes_do_not_hide_following_code() {
    let tokens = tokenize(
        "src/file.ts",
        &["const endpoint = `https://example.test`; const live_value = source_value;"],
    );

    assert!(tokens.references.len() >= EXPECTED_TEMPLATE_REFERENCE_FLOOR);
    assert!(tokens.references.contains("source_value"));
}

#[test]
fn escaped_quotes_do_not_expose_string_contents_as_references() {
    let tokens = tokenize(
        "src/file.ts",
        &[r#"const message = "escaped \" phantom_dependency"; const live_value = source_value;"#],
    );

    assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
    assert!(!tokens.references.contains("phantom_dependency"));
    assert!(tokens.references.contains("source_value"));
}
