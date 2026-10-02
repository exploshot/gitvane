#![allow(dead_code)]

#[path = "../src/tokens.rs"]
mod tokens;

use shared_types::{DiffHunk, DiffLine, DiffLineOrigin};

const COMMENT_CASE_COUNT: usize = 5;
const EXPECTED_REFERENCE_FLOOR: usize = 1;
const EXPECTED_TEMPLATE_REFERENCE_FLOOR: usize = 1;
const EXPECTED_GO_RAW_STRING_REFERENCE_FLOOR: usize = 1;
const EXPECTED_GO_RAW_STRING_DEFINITION_FLOOR: usize = 1;
const PYTHON_TRIPLE_QUOTE_CASE_COUNT: usize = 4;
const SPACED_HUNK_COUNT: usize = 2;
const EXPECTED_SPACED_HUNK_REFERENCE_FLOOR: usize = 1;
const NESTED_MODULE_FIXTURE_DEPTH: usize = 256;
const MIN_NESTED_MODULE_FIXTURE_DEPTH: usize = 129;
const SCRIPT_STRING_CASE_COUNT: usize = 3;
const MIN_RUST_SCOPE_BUDGET_FIXTURE_LINES: usize = 1_000_000;
const NESTED_TEMPLATE_TEST_DEPTH: usize = 32;
const TEMPLATE_PAYLOAD_LINE: &str = "x\n";
const SMALL_COMMENT_STATE_BUDGET_BYTES: usize = 1024;
const MIN_NEWLINE_HEAVY_LINES: usize = 1_000_000;
const BALANCED_TEMPLATE_BRACE_PAIRS: usize = 1_000;
const MIN_BALANCED_TEMPLATE_LINES: usize = 2_000;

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
fn rejects_rust_module_scope_snapshots_past_the_nesting_limit() {
    let mut source = String::new();
    for _ in 0..NESTED_MODULE_FIXTURE_DEPTH {
        source.push_str("mod nested { mod external; ");
    }
    source.push_str(&"}".repeat(NESTED_MODULE_FIXTURE_DEPTH));
    assert!(source.matches("mod nested {").count() >= MIN_NESTED_MODULE_FIXTURE_DEPTH);

    let result = tokens::rust_module_scopes(&source);

    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "Rust module nesting exceeds the scope limit"
    ));
}

#[test]
fn rejects_rust_line_scopes_past_the_allocation_limit() {
    let source = ";\n".repeat(git_engine::MAX_BLOB_TEXT_BYTES / ";\n".len());
    let line_count = source.lines().count();
    assert_eq!(source.len(), git_engine::MAX_BLOB_TEXT_BYTES);
    assert!(line_count >= MIN_RUST_SCOPE_BUDGET_FIXTURE_LINES);

    let result = tokens::rust_module_scopes(&source);

    assert!(matches!(
        result,
        Err(shared_errors::Error::Validation { reason })
            if reason == "Rust line scopes exceed the allocation limit"
    ));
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
        format!("const value = `${{\n{}", "{\n}\n".repeat(BALANCED_TEMPLATE_BRACE_PAIRS));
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
fn spaced_script_hunks_share_precomputed_comment_states() {
    let source = concat!(
        "/* first comment\n",
        "phantom_first\n",
        "*/\n",
        "const first_value = first_source;\n",
        "\n",
        "/* second comment\n",
        "phantom_second\n",
        "*/\n",
        "const second_value = second_source;\n",
    );
    let mut comment_state_budget = tokens::MAX_COMMENT_LINE_STATE_BYTES;
    let states = tokens::comment_line_states(
        tokens::LanguageFamily::Script,
        source,
        &mut comment_state_budget,
    )
    .expect("comment state scan succeeds");
    let scopes = Vec::new();
    let hunks = [
        (4, "const first_value = first_source;", "first_source", "phantom_first"),
        (9, "const second_value = second_source;", "second_source", "phantom_second"),
    ];
    assert_eq!(hunks.len(), SPACED_HUNK_COUNT);
    let mut population = 0usize;
    for (line_number, content, expected, hidden) in hunks {
        let line = DiffLine {
            origin: DiffLineOrigin::Addition,
            old_lineno: None,
            new_lineno: Some(line_number),
            content: content.to_string(),
            raw_content: Vec::new(),
        };
        let hunk = DiffHunk {
            selection: None,
            header: String::new(),
            old_start: 0,
            old_lines: 0,
            new_start: line_number,
            new_lines: 1,
            lines: vec![line],
        };
        let tokens = tokens::tokenize_hunk("src/file.ts", &hunk, &scopes, Some(&states))
            .expect("script hunk tokenization succeeds");
        population += tokens.references.len();
        assert!(tokens.references.len() >= EXPECTED_SPACED_HUNK_REFERENCE_FLOOR);
        assert!(tokens.references.contains(expected));
        assert!(!tokens.references.contains(hidden));
    }
    assert!(population >= EXPECTED_SPACED_HUNK_REFERENCE_FLOOR);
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
fn nested_template_line_snapshots_share_the_template_stack() {
    let template_prefix = "`${".repeat(NESTED_TEMPLATE_TEST_DEPTH);
    let payload_lines =
        (git_engine::MAX_BLOB_TEXT_BYTES - template_prefix.len()) / TEMPLATE_PAYLOAD_LINE.len();
    let mut source = String::with_capacity(git_engine::MAX_BLOB_TEXT_BYTES);
    source.push_str(&template_prefix);
    source.push_str(&TEMPLATE_PAYLOAD_LINE.repeat(payload_lines));
    let line_count = source.lines().count();
    assert!(source.len() >= git_engine::MAX_BLOB_TEXT_BYTES - 1);
    assert!(line_count > NESTED_TEMPLATE_TEST_DEPTH);

    let mut comment_state_budget = tokens::MAX_COMMENT_LINE_STATE_BYTES;
    let states = tokens::comment_line_states(
        tokens::LanguageFamily::Script,
        &source,
        &mut comment_state_budget,
    )
    .expect("comment state scan succeeds");
    let snapshot_line = u32::try_from(line_count / 2).expect("line number fits");

    assert!(states.is_multiline_string_line(snapshot_line));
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
fn go_raw_string_identifiers_do_not_create_symbol_references() {
    let tokens = tokenize(
        "src/file.go",
        &[
            "type BillingClient struct {}",
            "message := `",
            "BillingClient phantom_dependency",
            "`",
            "live_value := source_value",
        ],
    );

    assert!(tokens.references.len() >= EXPECTED_GO_RAW_STRING_REFERENCE_FLOOR);
    assert!(tokens.definitions.len() >= EXPECTED_GO_RAW_STRING_DEFINITION_FLOOR);
    assert!(tokens.definitions.contains("BillingClient"));
    assert!(tokens.references.contains("source_value"));
    assert!(!tokens.references.contains("BillingClient"));
    assert!(!tokens.references.contains("phantom_dependency"));
}

#[test]
fn go_backticks_inside_interpreted_literals_do_not_start_raw_state() {
    let tokens = tokenize(
        "src/file.go",
        &[
            "message := \"embedded ` text\"; live_value := source_value",
            "marker := '`'; rune_value := rune_source",
        ],
    );

    assert!(tokens.references.len() >= EXPECTED_GO_RAW_STRING_REFERENCE_FLOOR);
    assert!(tokens.references.contains("source_value"));
    assert!(tokens.references.contains("rune_source"));
}

#[test]
fn go_backticks_inside_block_comments_do_not_start_raw_state() {
    let tokens = tokenize(
        "src/file.go",
        &["/* embedded ` phantom_dependency */", "live_value := source_value"],
    );

    assert!(tokens.references.len() >= EXPECTED_GO_RAW_STRING_REFERENCE_FLOOR);
    assert!(tokens.references.contains("source_value"));
    assert!(!tokens.references.contains("phantom_dependency"));
}

#[test]
fn unterminated_go_raw_string_masks_contents_through_end_of_file() {
    let tokens = tokenize(
        "src/file.go",
        &["live_value := source_value", "message := `", "phantom_dependency"],
    );

    assert!(tokens.references.len() >= EXPECTED_GO_RAW_STRING_REFERENCE_FLOOR);
    assert!(tokens.references.contains("source_value"));
    assert!(!tokens.references.contains("phantom_dependency"));
}

#[test]
fn single_quoted_comment_markers_do_not_hide_following_code() {
    let tokens = tokenize(
        "src/file.ts",
        &[
            "const marker = '/*';",
            r#"const escaped = 'escaped \' /*';"#,
            "const live_value = source_value;",
        ],
    );

    assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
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

#[test]
fn rust_hunk_inside_outer_raw_string_uses_revision_lexical_state() {
    let tokens = tokenize_late_hunk(
        "let text = r###\"\nexisting content\nphantom_dependency\n\"###;\nlet live_value = source_value;\n",
        3,
    );

    assert!(tokens.references.len() >= EXPECTED_REFERENCE_FLOOR);
    assert!(!tokens.references.contains("phantom_dependency"));
    assert!(tokens.references.contains("source_value"));
}
