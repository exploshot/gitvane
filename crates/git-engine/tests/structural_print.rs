use std::fs;
use std::path::Path;

use git_engine::structural_merge::{StructuralMergeOutcome, merge_structural_triplet};
use git_engine::structural_parse::{
    StructuralLanguage, StructuralParseOutcome, parse_structural_triplet,
};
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
const VUE_PATH: &str = "src/example.vue";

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

#[test]
fn plan_language_mismatch_declines() {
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
    triplet.language = StructuralLanguage::Json;
    assert_eq!(
        print_merge_plan(&triplet, &plan).expect("print operation"),
        PrintOutcome::Declined(PrintDeclineReason::MalformedPlan)
    );
}

#[test]
fn crlf_and_comments_survive_insertions() {
    let base = b"// keep\r\nfn alpha() {}\r\n\r\nfn omega() {}\r\n";
    let ours = b"// keep\r\nfn alpha() {}\r\n\r\nfn left() {}\r\n\r\nfn omega() {}\r\n";
    let theirs = b"// keep\r\nfn alpha() {}\r\n\r\nfn right() {}\r\n\r\nfn omega() {}\r\n";
    let expected = b"// keep\r\nfn alpha() {}\r\n\r\nfn left() {}\r\n\r\nfn right() {}\r\n\r\nfn omega() {}\r\n";
    assert_eq!(print(RUST_PATH, base, ours, theirs), PrintOutcome::Printed(expected.to_vec()));
}

#[test]
fn vue_opaque_blocks_remain_byte_identical() {
    let base = b"<template><p>A</p></template>\r\n<script setup lang=\"ts\">\r\nconst alpha = 1;\r\n</script>\r\n<style>p{color:red}</style>\r\n";
    let ours = b"<template><p>A</p></template>\r\n<script setup lang=\"ts\">\r\nconst alpha = 2;\r\n</script>\r\n<style>p{color:red}</style>\r\n";
    assert_eq!(print(VUE_PATH, base, ours, base), PrintOutcome::Printed(ours.to_vec()));
}
