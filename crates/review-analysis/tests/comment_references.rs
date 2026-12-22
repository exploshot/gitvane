#![allow(dead_code)]

#[path = "../src/tokens.rs"]
mod tokens;

use shared_types::{DiffHunk, DiffLine, DiffLineOrigin};

const COMMENT_CASE_COUNT: usize = 5;
const EXPECTED_REFERENCE_FLOOR: usize = 1;
const PYTHON_TRIPLE_QUOTE_CASE_COUNT: usize = 4;
const SCRIPT_STRING_CASE_COUNT: usize = 3;
const SMALL_COMMENT_STATE_BUDGET_BYTES: usize = 1024;
const MIN_NEWLINE_HEAVY_LINES: usize = 1_000_000;
const BALANCED_TEMPLATE_BRACE_PAIRS: usize = 1_000;
const MIN_BALANCED_TEMPLATE_LINES: usize = 1_000;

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
    let scopes = tokens::rust_module_scopes(&scopes_source).expect("scope scan succeeds");
    let mut comment_state_budget = tokens::MAX_COMMENT_LINE_STATE_BYTES;
    let comment_states = tokens::comment_line_states(
        tokens::language_family(path),
        &scopes_source,
        &mut comment_state_budget,
    )
    .expect("comment state scan succeeds");
    tokens::tokenize_hunk(path, &hunk, &scopes, Some(&comment_states))
        .expect("hunk tokenization succeeds")
}

fn tokenize_late_hunk(source: &str, first_line: usize) -> tokens::HunkTokens {
    let source_lines = source.lines().collect::<Vec<_>>();
    let lines = source_lines
        .iter()
        .enumerate()
        .skip(first_line - 1)
        .map(|(index, content)| DiffLine {
            origin: DiffLineOrigin::Addition,
            old_lineno: None,
            new_lineno: Some(u32::try_from(index + 1).expect("line number fits")),
            content: (*content).to_string(),
            raw_content: Vec::new(),
        })
        .collect();
    let hunk = DiffHunk {
        selection: None,
        header: String::new(),
        old_start: 0,
        old_lines: 0,
        new_start: u32::try_from(first_line).expect("first line fits"),
        new_lines: u32::try_from(source_lines.len() - first_line + 1).expect("hunk size fits"),
        lines,
    };
    let scopes = tokens::rust_module_scopes(source).expect("scope scan succeeds");
    tokens::tokenize_hunk("src/file.rs", &hunk, &scopes, None).expect("hunk tokenization succeeds")
}

#[test]
fn newline_heavy_revisions_share_a_bounded_comment_state_budget() {
    let source = "\n".repeat(git_engine::MAX_BLOB_TEXT_BYTES - 1);
    let line_count = source.lines().count();
    assert_eq!(line_count, source.len());
    assert!(line_count >= MIN_NEWLINE_HEAVY_LINES);

    let mut remaining_bytes = SMALL_COMMENT_STATE_BUDGET_BYTES;
    let script_states =
        tokens::comment_line_states(tokens::LanguageFamily::Script, &source, &mut remaining_bytes)
            .expect("newline-heavy script state scan fits the small budget");
    let one_table_bytes = SMALL_COMMENT_STATE_BUDGET_BYTES - remaining_bytes;
    let python_states =
        tokens::comment_line_states(tokens::LanguageFamily::Python, &source, &mut remaining_bytes)
            .expect("newline-heavy Python state scan fits the shared budget");
    assert!(one_table_bytes > 0);
    assert!(one_table_bytes * 2 <= SMALL_COMMENT_STATE_BUDGET_BYTES);
    assert_eq!(remaining_bytes, SMALL_COMMENT_STATE_BUDGET_BYTES - one_table_bytes * 2);
    assert!(!script_states.is_multiline_string_line(u32::try_from(line_count).expect("line fits")));
    assert!(!python_states.is_multiline_string_line(u32::try_from(line_count).expect("line fits")));

    let balanced_template_source =
        format!("const value = `${{\n{}", "{}\n".repeat(BALANCED_TEMPLATE_BRACE_PAIRS));
    let balanced_template_line_count = balanced_template_source.lines().count();
    assert!(balanced_template_line_count >= MIN_BALANCED_TEMPLATE_LINES);
    let mut balanced_template_budget = SMALL_COMMENT_STATE_BUDGET_BYTES;
    let balanced_template_states = tokens::comment_line_states(
        tokens::LanguageFamily::Script,
        &balanced_template_source,
        &mut balanced_template_budget,
    )
    .expect("balanced template braces reuse structurally equal states");
    assert!(balanced_template_budget > 0);
    assert!(
        balanced_template_states.is_multiline_string_line(
            u32::try_from(balanced_template_line_count).expect("line fits")
        )
    );

    let mut shared_budget = one_table_bytes * 2 - 1;
    tokens::comment_line_states(tokens::LanguageFamily::Script, "\n", &mut shared_budget)
        .expect("first revision fits the shared budget");
    let second_revision =
        tokens::comment_line_states(tokens::LanguageFamily::Python, "\n", &mut shared_budget);
    assert!(matches!(
        second_revision,
        Err(shared_errors::Error::Validation { reason })
            if reason == "review comment line states exceed the allocation limit"
    ));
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
fn script_string_content_does_not_create_symbol_references() {
    let cases = [
        vec!["const label = 'widgetName'; const value = liveSource;"],
        vec!["const label = `widgetName`; const value = liveSource;"],
        vec!["const label = `", "widgetName", "`; const value = liveSource;"],
    ];
    assert_eq!(cases.len(), SCRIPT_STRING_CASE_COUNT);

    for source_lines in cases {
        let tokens = tokenize("src/consumer.js", &source_lines);
        assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
        assert!(tokens.references.contains("liveSource"));
        assert!(!tokens.references.contains("widgetName"));
    }
}

#[test]
fn python_triple_quoted_strings_do_not_create_symbol_references() {
    let cases = [
        vec!["text = \"\"\"", "billing_client", "\"\"\"", "live = source_value"],
        vec!["text = '''", "billing_client", "'''", "live = source_value"],
        vec!["text = \"\"\"billing_client\"\"\"", "live = source_value"],
        vec!["text = '''billing_client'''", "live = source_value"],
    ];
    assert_eq!(cases.len(), PYTHON_TRIPLE_QUOTE_CASE_COUNT);

    for source_lines in cases {
        let tokens = tokenize("src/file.py", &source_lines);
        assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
        assert!(!tokens.references.contains("billing_client"));
        assert!(tokens.references.contains("source_value"));
    }
}

#[test]
fn rust_hunk_inside_outer_block_comment_uses_revision_lexical_state() {
    let tokens = tokenize_late_hunk(
        "/*\nexisting comment\nphantom_dependency\n*/\nlet live_value = source_value;\n",
        3,
    );

    assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
    assert!(!tokens.references.contains("phantom_dependency"));
    assert!(tokens.references.contains("source_value"));
}
