use std::fs;
use std::path::Path;

use git_engine::structural_merge::{StructuralMergeOutcome, merge_structural_triplet};
use git_engine::structural_parse::{StructuralParseOutcome, parse_structural_triplet};
use git_engine::structural_print::{PrintDeclineReason, PrintOutcome, print_merge_plan};
use serde::Deserialize;

const CORPUS: &str = "tests/fixtures/stack_restack_source";
const ADJACENT_RUST: &str = "rs_adjacent_functions";
const ADJACENT_TYPESCRIPT: &str = "ts_adjacent_exports";
const ADJACENT_JSON: &str = "json_adjacent_members";
const MOVED_RUST: &str = "rs_moved_edited_function";
const RENAMED_RUST: &str = "rs_rename_vs_edit";
const RUST_USE_GROWTH: &str = "rs_use_growth";
const TYPESCRIPT_IMPORT_GROWTH: &str = "ts_import_growth";
const SAME_BODY: &str = "rs_same_body";
const RUST_PATH: &str = "src/example.rs";

#[derive(Deserialize)]
struct Case {
    source_file: String,
}

fn fixture(case: &str) -> (String, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS).join(case);
    let descriptor: Case =
        serde_json::from_slice(&fs::read(directory.join("case.json")).expect("case descriptor"))
            .expect("valid case descriptor");
    let extension = Path::new(&descriptor.source_file)
        .extension()
        .and_then(|extension| extension.to_str())
        .expect("fixture extension");
    let read =
        |name: &str| fs::read(directory.join(format!("{name}.{extension}"))).expect("fixture side");
    (descriptor.source_file.clone(), read("base"), read("ours"), read("theirs"), read("expected"))
}

fn print(path: &str, base: &[u8], ours: &[u8], theirs: &[u8]) -> PrintOutcome {
    let triplet = match parse_structural_triplet(path, base, ours, theirs).expect("parse operation")
    {
        StructuralParseOutcome::Parsed(triplet) => triplet,
        StructuralParseOutcome::Declined(reason) => panic!("parse declined: {reason:?}"),
    };
    let plan = match merge_structural_triplet(path, &triplet).expect("merge operation") {
        StructuralMergeOutcome::Merged(plan) => plan,
        other => panic!("merge failed: {other:?}"),
    };
    print_merge_plan(&triplet, &plan).expect("print operation")
}

#[test]
fn labelled_corpus_preserves_untouched_bytes_and_matches_approved_output() {
    let cases = [
        ADJACENT_RUST,
        ADJACENT_TYPESCRIPT,
        ADJACENT_JSON,
        MOVED_RUST,
        RENAMED_RUST,
        RUST_USE_GROWTH,
        TYPESCRIPT_IMPORT_GROWTH,
    ];
    let mut observed = 0;
    for case in cases {
        let (path, base, ours, theirs, expected) = fixture(case);
        let PrintOutcome::Printed(candidate) = print(&path, &base, &ours, &theirs) else {
            panic!("printer declined {case}");
        };
        assert_eq!(candidate, expected, "{case}");
        let common_prefix =
            ours.iter().zip(candidate.iter()).take_while(|(left, right)| left == right).count();
        assert!(common_prefix > 0, "{case}");
        assert_eq!(&candidate[..common_prefix], &ours[..common_prefix], "{case}");
        let common_suffix = ours
            .iter()
            .rev()
            .zip(candidate.iter().rev())
            .take_while(|(left, right)| left == right)
            .count();
        assert!(common_suffix > 0, "{case}");
        assert_eq!(
            &candidate[candidate.len() - common_suffix..],
            &ours[ours.len() - common_suffix..],
            "{case}"
        );
        observed += 1;
    }
    assert!(observed >= 1);
    assert_eq!(observed, cases.len());
}

#[test]
fn conflict_list_declines_even_without_printing_conflict_nodes() {
    let (path, base, ours, theirs, _) = fixture(SAME_BODY);
    let triplet =
        match parse_structural_triplet(&path, &base, &ours, &theirs).expect("parse operation") {
            StructuralParseOutcome::Parsed(triplet) => triplet,
            other => panic!("parse failed: {other:?}"),
        };
    let plan = match merge_structural_triplet(&path, &triplet).expect("merge operation") {
        StructuralMergeOutcome::Conflicted(plan) => plan,
        other => panic!("expected conflict: {other:?}"),
    };
    assert!(!plan.conflicts().is_empty());
    assert_eq!(
        print_merge_plan(&triplet, &plan).expect("print operation"),
        PrintOutcome::Declined(PrintDeclineReason::UnresolvedConflict)
    );
}

#[test]
fn overlapping_frame_spans_decline() {
    let (path, base, ours, theirs, _) = fixture(ADJACENT_RUST);
    let mut triplet =
        match parse_structural_triplet(&path, &base, &ours, &theirs).expect("parse operation") {
            StructuralParseOutcome::Parsed(triplet) => triplet,
            other => panic!("parse failed: {other:?}"),
        };
    let plan = match merge_structural_triplet(&path, &triplet).expect("merge operation") {
        StructuralMergeOutcome::Merged(plan) => plan,
        other => panic!("merge failed: {other:?}"),
    };
    let root_children: Vec<_> = triplet
        .ours
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.parent == Some(0))
        .map(|(index, _)| index)
        .collect();
    assert!(root_children.len() >= 2);
    let first_end = triplet.ours.nodes[root_children[0]].span.end;
    triplet.ours.nodes[root_children[1]].span.start = first_end - 1;
    assert_eq!(
        print_merge_plan(&triplet, &plan).expect("print operation"),
        PrintOutcome::Declined(PrintDeclineReason::OverlappingSpans)
    );
}

#[test]
fn syntax_regression_declines() {
    let source = b"fn alpha() {}\n";
    let mut triplet = match parse_structural_triplet(RUST_PATH, source, source, source)
        .expect("parse operation")
    {
        StructuralParseOutcome::Parsed(triplet) => triplet,
        other => panic!("parse failed: {other:?}"),
    };
    let plan = match merge_structural_triplet(RUST_PATH, &triplet).expect("merge operation") {
        StructuralMergeOutcome::Merged(plan) => plan,
        other => panic!("merge failed: {other:?}"),
    };
    triplet.ours.source[0] = b'{';
    assert_eq!(
        print_merge_plan(&triplet, &plan).expect("print operation"),
        PrintOutcome::Declined(PrintDeclineReason::SyntaxRegression)
    );
}

fn resolve(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let parsed =
        parse_structural_triplet(RUST_PATH, base.as_bytes(), ours.as_bytes(), theirs.as_bytes());
    let StructuralParseOutcome::Parsed(triplet) = parsed.expect("parse operation") else {
        panic!("parse declined: {base}");
    };
    let StructuralMergeOutcome::Merged(plan) =
        merge_structural_triplet(RUST_PATH, &triplet).expect("merge operation")
    else {
        return None;
    };
    match print_merge_plan(&triplet, &plan).expect("print operation") {
        PrintOutcome::Printed(text) => Some(String::from_utf8(text).expect("utf-8 text")),
        PrintOutcome::Declined(_) => None,
    }
}

#[test]
fn neighbouring_changes_keep_blank_lines_comments_and_line_endings() {
    let base = concat!(
        "use std::fmt;\nuse crate::names::{ALPHA, OMEGA};\n\n",
        "fn first() -> u8 {\n    1\n}\n\n",
        "fn second() -> u8 {\n    1\n}\n\n\n",
        "// Reads one value.\n#[inline]\nfn third() -> u8 {\n    1\n}\n"
    );
    let ours = base.replace("ALPHA, OMEGA", "ALPHA, LEFT, OMEGA");
    let theirs = base.replace("ALPHA, OMEGA", "ALPHA, OMEGA, RIGHT").replace('1', "2");
    let expected = theirs.replace("ALPHA, OMEGA", "ALPHA, LEFT, OMEGA");
    for (line_ending, last) in [("\n", "\n"), ("\r\n", "\r\n"), ("\n", "")] {
        let [base, ours, theirs, expected] =
            [base, ours.as_str(), theirs.as_str(), expected.as_str()]
                .map(|text| format!("{}{last}", text.trim_end().replace('\n', line_ending)));
        assert_eq!(
            print(RUST_PATH, base.as_bytes(), ours.as_bytes(), theirs.as_bytes()),
            PrintOutcome::Printed(expected.into_bytes())
        );
    }
    let functions = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n";
    let variants = "enum Kind {\n    // letters\n    A, B,\n    // digits\n    One, Two,\n}\n";
    let constants = "const A: u8 = 1; // a\nconst B: u8 = 1;\nconst C: u8 = 1;\n";
    let tests = "#[test]\nfn a() {}\n\n#[test]\nfn b() {}\n\nfn helper() {}\n";
    let cases = [
        (variants, variants.replace("One, ", ""), variants.replace("One, ", "One, Half, "), None),
        (
            tests,
            tests.replace("#[test]\nfn a() {}\n\n", ""),
            tests.replace("#[test]\nfn b() {}\n\n", ""),
            None,
        ),
        (
            constants,
            constants.replace("const B: u8 = 1;\n", ""),
            constants.replace("const B: u8 = 1;", "const B: u8 = 1; // b"),
            None,
        ),
        (
            functions,
            functions.replace("fn b() {}\n\n", ""),
            functions.replace("fn b", "#[cfg(test)]\nfn b"),
            None,
        ),
        (
            functions,
            functions.replace("fn b() {}\n\n", ""),
            functions.replace("\n\nfn b", "\n\n\nfn b"),
            None,
        ),
        (
            functions,
            "fn a() {}\n\nfn c() {}\n\nfn b() {}\n".to_owned(),
            functions.replace("fn b", "// Second.\nfn b"),
            None,
        ),
        (
            functions,
            functions.replace("fn b", "fn left() {}\n\nfn b"),
            functions.replace("fn b", "/// Right.\nfn right() {}\n\nfn b"),
            Some(functions.replace("fn b", "fn left() {}\n\n/// Right.\nfn right() {}\n\nfn b")),
        ),
    ];
    for (base, ours, theirs, expected) in cases {
        if expected.is_none() {
            assert_eq!(resolve(base, &theirs, &ours), None, "{theirs}{ours}");
        }
        assert_eq!(resolve(base, &ours, &theirs), expected, "{ours}{theirs}");
    }
    for glue in ["#[derive(Debug)]", "#[test]", "// Note."] {
        let base = format!("{glue}\nfn a() {{}}\n\n{glue}\nfn b() {{}}\n");
        let deleted = format!("{glue}\nfn b() {{}}\n");
        let changed = base.replacen(glue, "#[derive(Debug, Clone)]", 1);
        let removed = base.replacen(&format!("{glue}\n"), "", 1);
        for other in [changed, removed] {
            assert_eq!(resolve(&base, &deleted, &other), None, "{other}");
            assert_eq!(resolve(&base, &other, &deleted), None, "{other}");
        }
        let edited = |text: &str| text.replace("fn b() {}", "fn b() -> u8 {\n    1\n}");
        assert_eq!(resolve(&base, &deleted, &edited(&base)), Some(edited(&deleted)));
    }
}
