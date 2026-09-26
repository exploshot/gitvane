use std::fs;
use std::path::Path;

use git_engine::structural_match::{match_structural_triplet, StructuralMatchOutcome};
use git_engine::structural_merge::{
    merge_structural_triplet, merge_structural_triplet_within, ChildRole, ConflictReason,
    MergePlan, MergedNode, Provenance, StructuralMergeOutcome, MAX_MERGE_STEPS,
    STRUCTURAL_MERGE_VERSION,
};
use git_engine::structural_parse::{
    parse_structural_triplet, BlobSide, ParsedTriplet, StructuralDeclineReason,
    StructuralParseOutcome,
};
use serde::Deserialize;

const CORPUS_PATH: &str = "tests/fixtures/stack_restack_source";
const MIN_CORPUS_POPULATION: usize = 1;
const VUE_EXTENSION: &str = "vue";
const RUST_PATH: &str = "src/widget.rs";
const TYPESCRIPT_PATH: &str = "src/counter.ts";
const JSON_PATH: &str = "config/settings.json";
const REPEATED_RUNS: usize = 8;
const MIN_REPEATED_RUN_POPULATION: usize = 2;
const CONFLICT_MARKER: &str = "<conflict>";

#[derive(Deserialize)]
struct Case {
    source_file: String,
    false_positive_conflict: bool,
}

fn parsed(path: &str, base: &str, ours: &str, theirs: &str) -> Box<ParsedTriplet> {
    match parse_structural_triplet(path, base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
        .expect("parser operation")
    {
        StructuralParseOutcome::Parsed(triplet) => triplet,
        StructuralParseOutcome::Declined(decline) => panic!("fixture declined: {decline:?}"),
    }
}

fn outcome(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
) -> (Box<ParsedTriplet>, StructuralMergeOutcome) {
    let triplet = parsed(path, base, ours, theirs);
    let outcome = merge_structural_triplet(path, &triplet).expect("merge operation");
    (triplet, outcome)
}

fn merged(
    path: &str,
    base: &str,
    ours: &str,
    theirs: &str,
) -> (Box<ParsedTriplet>, Box<MergePlan>) {
    match outcome(path, base, ours, theirs) {
        (triplet, StructuralMergeOutcome::Merged(plan)) => (triplet, plan),
        (_, other) => panic!("expected a clean merge: {other:?}"),
    }
}

fn conflicted(path: &str, base: &str, ours: &str, theirs: &str) -> Box<MergePlan> {
    match outcome(path, base, ours, theirs) {
        (_, StructuralMergeOutcome::Conflicted(plan)) => plan,
        (_, other) => panic!("expected a conflict: {other:?}"),
    }
}

fn reasons(plan: &MergePlan) -> Vec<ConflictReason> {
    plan.conflicts().iter().map(|conflict| conflict.reason).collect()
}

fn side_text(triplet: &ParsedTriplet, side: BlobSide, node: usize) -> &[u8] {
    let blob = match side {
        BlobSide::Base => &triplet.base,
        BlobSide::Ours => &triplet.ours,
        BlobSide::Theirs => &triplet.theirs,
    };
    &blob.source[blob.nodes[node].span.clone()]
}

fn render_node(triplet: &ParsedTriplet, node: &MergedNode, out: &mut Vec<u8>) {
    match node {
        MergedNode::Source { side, node, .. } => {
            out.extend_from_slice(side_text(triplet, *side, *node))
        }
        MergedNode::Rebuilt { children, separator, .. } => {
            let mut pending = false;
            for child in children {
                if let Some(separator) = separator {
                    let due = match child.role {
                        ChildRole::Token => pending && separator.trailing,
                        ChildRole::Element | ChildRole::Glue => pending,
                    };
                    if due {
                        out.extend_from_slice(separator.text.as_bytes());
                        pending = false;
                    }
                }
                render_node(triplet, &child.node, out);
                if child.role == ChildRole::Element {
                    pending = true;
                }
            }
        }
        MergedNode::Conflict { .. } => out.extend_from_slice(CONFLICT_MARKER.as_bytes()),
    }
}

fn compact(text: &[u8]) -> String {
    let kept: Vec<u8> = text.iter().copied().filter(|byte| !byte.is_ascii_whitespace()).collect();
    String::from_utf8(kept).expect("utf-8 text")
}

fn rendered(triplet: &ParsedTriplet, plan: &MergePlan) -> String {
    let mut out = Vec::new();
    render_node(triplet, plan.root(), &mut out);
    compact(&out)
}

fn sources(node: &MergedNode, into: &mut Vec<(BlobSide, usize, Provenance)>) {
    match node {
        MergedNode::Source { side, node, provenance } => into.push((*side, *node, *provenance)),
        MergedNode::Rebuilt { children, .. } => {
            children.iter().for_each(|child| sources(&child.node, into))
        }
        MergedNode::Conflict { .. } => {}
    }
}

fn provenance_of(triplet: &ParsedTriplet, plan: &MergePlan, text: &str) -> Vec<Provenance> {
    let mut all = Vec::new();
    sources(plan.root(), &mut all);
    all.into_iter()
        .filter(|(side, node, _)| {
            compact(side_text(triplet, *side, *node)) == compact(text.as_bytes())
        })
        .map(|(_, _, provenance)| provenance)
        .collect()
}

#[test]
fn checked_in_corpus_merges_false_positives_and_keeps_true_conflicts() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join(CORPUS_PATH);
    let mut cases: Vec<_> = fs::read_dir(corpus)
        .expect("corpus directory")
        .map(|entry| entry.expect("corpus entry").path())
        .filter(|path| path.join("case.json").is_file())
        .collect();
    cases.sort();
    assert!(cases.len() >= MIN_CORPUS_POPULATION);
    let (mut expected_merged, mut expected_conflicted, mut expected_declined) = (0, 0, 0);
    let (mut merged_cases, mut conflicted_cases, mut declined_cases) = (0, 0, 0);
    for directory in &cases {
        let descriptor: Case = serde_json::from_slice(
            &fs::read(directory.join("case.json")).expect("case descriptor"),
        )
        .expect("valid case descriptor");
        let extension = Path::new(&descriptor.source_file)
            .extension()
            .and_then(|extension| extension.to_str())
            .expect("source extension");
        let read = |name: &str| {
            fs::read(directory.join(format!("{name}.{extension}"))).expect("fixture side")
        };
        let (base, ours, theirs, expected) =
            (read("base"), read("ours"), read("theirs"), read("expected"));
        let parse = parse_structural_triplet(&descriptor.source_file, &base, &ours, &theirs)
            .expect("parser operation");
        if extension == VUE_EXTENSION {
            expected_declined += 1;
            match parse {
                StructuralParseOutcome::Declined(decline) => {
                    assert_eq!(decline.reason, StructuralDeclineReason::VueBoundary);
                    declined_cases += 1;
                }
                StructuralParseOutcome::Parsed(_) => panic!("vue case parsed: {directory:?}"),
            }
            continue;
        }
        let StructuralParseOutcome::Parsed(triplet) = parse else {
            panic!("case declined: {directory:?}");
        };
        let merge =
            merge_structural_triplet(&descriptor.source_file, &triplet).expect("merge operation");
        match (descriptor.false_positive_conflict, merge) {
            (true, StructuralMergeOutcome::Merged(plan)) => {
                expected_merged += 1;
                assert!(plan.conflicts().is_empty());
                assert_eq!(rendered(&triplet, &plan), compact(&expected), "{directory:?}");
                merged_cases += 1;
            }
            (false, StructuralMergeOutcome::Conflicted(plan)) => {
                expected_conflicted += 1;
                assert!(!plan.conflicts().is_empty());
                assert!(rendered(&triplet, &plan).contains(CONFLICT_MARKER));
                conflicted_cases += 1;
            }
            (expectation, other) => {
                panic!("{directory:?}: false positive {expectation}, got {other:?}")
            }
        }
    }
    assert_eq!(expected_merged + expected_conflicted + expected_declined, cases.len());
    assert_eq!(merged_cases, expected_merged);
    assert_eq!(conflicted_cases, expected_conflicted);
    assert_eq!(declined_cases, expected_declined);
    assert!(merged_cases >= MIN_CORPUS_POPULATION);
    assert!(conflicted_cases >= MIN_CORPUS_POPULATION);
}

#[test]
fn adjacent_insertions_merge_in_side_order_with_provenance() {
    let (triplet, plan) = merged(
        RUST_PATH,
        "fn alpha() {}\n\nfn omega() {}\n",
        "fn alpha() {}\n\nfn left() {}\n\nfn omega() {}\n",
        "fn alpha() {}\n\nfn right() {}\n\nfn omega() {}\n",
    );
    assert_eq!(plan.version(), STRUCTURAL_MERGE_VERSION);
    assert_eq!(
        rendered(&triplet, &plan),
        compact(b"fn alpha() {} fn left() {} fn right() {} fn omega() {}")
    );
    assert_eq!(provenance_of(&triplet, &plan, "fn left() {}"), vec![Provenance::Ours]);
    assert_eq!(provenance_of(&triplet, &plan, "fn right() {}"), vec![Provenance::Theirs]);
    assert_eq!(provenance_of(&triplet, &plan, "fn alpha() {}"), vec![Provenance::Unchanged]);
}

#[test]
fn rust_use_lists_grow_by_unique_item() {
    let (triplet, plan) = merged(
        RUST_PATH,
        "use std::collections::BTreeMap;\n",
        "use std::collections::{BTreeMap, BTreeSet};\n",
        "use std::collections::{BTreeMap, HashMap};\n",
    );
    assert_eq!(
        rendered(&triplet, &plan),
        compact(b"use std::collections::{BTreeMap, BTreeSet, HashMap};")
    );
    let (triplet, plan) =
        merged(RUST_PATH, "use a::{b};\n", "use a::{b, c};\n", "use a::{d, b};\n");
    assert_eq!(rendered(&triplet, &plan), compact(b"use a::{d, b, c};"));
}

#[test]
fn typescript_named_imports_grow_by_unique_item() {
    let (triplet, plan) = merged(
        TYPESCRIPT_PATH,
        "import { alpha } from \"./parts\";\n",
        "import { alpha, beta } from \"./parts\";\n",
        "import { alpha, gamma } from \"./parts\";\n",
    );
    assert_eq!(
        rendered(&triplet, &plan),
        compact(b"import { alpha, beta, gamma } from \"./parts\";")
    );
}

#[test]
fn typescript_named_import_alias_edits_key_by_imported_name() {
    let base = "import { foo } from \"./parts\";\n";
    let ours = "import { foo as a } from \"./parts\";\n";
    let theirs = "import { foo as b } from \"./parts\";\n";
    let plan = conflicted(TYPESCRIPT_PATH, base, ours, theirs);
    assert_eq!(reasons(&plan), vec![ConflictReason::BothEdited]);

    let (triplet, plan) = merged(TYPESCRIPT_PATH, base, ours, ours);
    assert_eq!(rendered(&triplet, &plan), compact(ours.as_bytes()));
}

#[test]
fn whitespace_heavy_use_path_exhausts_a_low_budget() {
    let path = "std         ::         collections";
    let triplet = parsed(
        RUST_PATH,
        &format!("use {path}::{{BTreeMap}};\n"),
        &format!("use {path}::{{BTreeMap, BTreeSet}};\n"),
        &format!("use {path}::{{BTreeMap, HashMap}};\n"),
    );
    let comparisons = match match_structural_triplet(RUST_PATH, &triplet).expect("match") {
        StructuralMatchOutcome::Matched(matching) => matching.comparisons(),
        StructuralMatchOutcome::Declined(decline) => panic!("matcher declined: {decline:?}"),
    };
    assert!(comparisons > 0);
    assert!(matches!(
        merge_structural_triplet_within(RUST_PATH, &triplet, comparisons).expect("merge"),
        StructuralMergeOutcome::Declined(_)
    ));
}

#[test]
fn json_object_members_merge_by_key() {
    let (triplet, plan) = merged(
        JSON_PATH,
        "{\"a\": 1, \"b\": 2}",
        "{\"a\": 10, \"b\": 2, \"c\": 3}",
        "{\"a\": 1, \"b\": 20, \"d\": 4}",
    );
    assert_eq!(rendered(&triplet, &plan), "{\"a\":10,\"b\":20,\"c\":3,\"d\":4}");
}

#[test]
fn novel_keyed_items_in_one_gap_use_key_order() {
    let base = "{\"a\": 1}";
    let ours = "{\"a\": 1, \"z\": 2, \"m\": 3}";
    let theirs = "{\"a\": 1, \"b\": 4}";
    let (triplet, plan) = merged(JSON_PATH, base, ours, theirs);
    assert_eq!(rendered(&triplet, &plan), "{\"a\":1,\"b\":4,\"m\":3,\"z\":2}");
    let (swapped, swapped_plan) = merged(JSON_PATH, base, theirs, ours);
    assert_eq!(rendered(&swapped, &swapped_plan), rendered(&triplet, &plan));
}

#[test]
fn json_array_elements_merge_by_base_anchors() {
    let (triplet, plan) = merged(JSON_PATH, "[1, 2, 3]", "[1, 20, 3]", "[1, 2, 30]");
    assert_eq!(rendered(&triplet, &plan), "[1,20,30]");
    let (triplet, plan) = merged(JSON_PATH, "[1, 2]", "[0, 1, 2]", "[1, 2, 3]");
    assert_eq!(rendered(&triplet, &plan), "[0,1,2,3]");
    let plan = conflicted(JSON_PATH, "[1, 2]", "[1, 5, 2]", "[1, 6, 2]");
    assert_eq!(reasons(&plan), vec![ConflictReason::InsertionOrder]);
}

#[test]
fn same_body_edits_conflict_inside_their_entity() {
    let plan = conflicted(
        RUST_PATH,
        "fn calculate(value: i32) -> i32 {\n    value + 1\n}\n",
        "fn calculate(value: i32) -> i32 {\n    value + 2\n}\n",
        "fn calculate(value: i32) -> i32 {\n    value + 3\n}\n",
    );
    assert_eq!(reasons(&plan), vec![ConflictReason::BothEdited]);
    let conflict = &plan.conflicts()[0];
    assert!(conflict.base_entity.is_some());
    assert!(conflict.base.is_some() && conflict.ours.is_some() && conflict.theirs.is_some());
}

#[test]
fn unclassified_syntax_stays_atomic() {
    let plan = conflicted(
        RUST_PATH,
        "fn run() {\n    call(1, 2);\n}\n",
        "fn run() {\n    call(10, 2);\n}\n",
        "fn run() {\n    call(1, 20);\n}\n",
    );
    assert_eq!(reasons(&plan), vec![ConflictReason::BothEdited]);
}

#[test]
fn delete_against_edit_conflicts() {
    let plan = conflicted(
        RUST_PATH,
        "fn keep() {}\n\nfn gone() -> u8 {\n    1\n}\n",
        "fn keep() {}\n",
        "fn keep() {}\n\nfn gone() -> u8 {\n    2\n}\n",
    );
    assert_eq!(reasons(&plan), vec![ConflictReason::DeleteEdit]);
    let conflict = &plan.conflicts()[0];
    assert!(conflict.ours.is_none() && conflict.theirs.is_some() && conflict.base.is_some());
    let plan = conflicted(JSON_PATH, "{\"a\": 1, \"b\": 2}", "{\"a\": 1}", "{\"a\": 1, \"b\": 3}");
    assert_eq!(reasons(&plan), vec![ConflictReason::DeleteEdit]);
}

#[test]
fn move_against_edit_conflicts() {
    let plan = conflicted(
        RUST_PATH,
        "mod a {\n    fn f() -> u8 {\n        1\n    }\n}\n\nmod b {}\n",
        "mod a {}\n\nmod b {\n    fn f() -> u8 {\n        1\n    }\n}\n",
        "mod a {\n    fn f() -> u8 {\n        2\n    }\n}\n\nmod b {}\n",
    );
    assert!(reasons(&plan).contains(&ConflictReason::MoveEdit));
}

#[test]
fn rename_and_body_edit_take_each_side() {
    let (triplet, plan) = merged(
        RUST_PATH,
        "fn calculate(value: i32) -> i32 {\n    value + 1\n}\n",
        "fn compute(value: i32) -> i32 {\n    value + 1\n}\n",
        "fn calculate(value: i32) -> i32 {\n    value + 2\n}\n",
    );
    assert_eq!(rendered(&triplet, &plan), compact(b"fn compute(value: i32) -> i32 { value + 2 }"));
    let mut all = Vec::new();
    sources(plan.root(), &mut all);
    assert!(!all.is_empty());
    assert!(all.iter().any(|(_, _, provenance)| *provenance == Provenance::Ours));
    assert!(all.iter().any(|(_, _, provenance)| *provenance == Provenance::Theirs));
}

#[test]
fn duplicate_keys_conflict_unless_identical() {
    let plan = conflicted(
        RUST_PATH,
        "fn alpha() {}\n",
        "fn alpha() {}\n\nfn helper() -> u8 {\n    1\n}\n",
        "fn alpha() {}\n\nfn helper() -> u8 {\n    2\n}\n",
    );
    assert_eq!(reasons(&plan), vec![ConflictReason::DuplicateKey]);
    let (triplet, plan) = merged(
        RUST_PATH,
        "fn alpha() {}\n",
        "fn alpha() {}\n\nfn helper() {}\n",
        "fn alpha() {}\n\nfn helper() {}\n",
    );
    assert_eq!(rendered(&triplet, &plan), compact(b"fn alpha() {} fn helper() {}"));
    let plan = conflicted(RUST_PATH, "use a::{b};\n", "use a::{b, c, c};\n", "use a::{b, d};\n");
    assert_eq!(reasons(&plan), vec![ConflictReason::DuplicateKey]);
}

#[test]
fn concurrent_insertions_order_is_deterministic() {
    let base = "fn alpha() {}\n";
    let ours = "fn alpha() {}\n\nfn b1() {}\n\nfn b2() {}\n";
    let theirs = "fn alpha() {}\n\nfn c1() {}\n";
    let (triplet, first) = merged(RUST_PATH, base, ours, theirs);
    assert_eq!(
        rendered(&triplet, &first),
        compact(b"fn alpha() {} fn b1() {} fn b2() {} fn c1() {}")
    );
    let runs: Vec<_> =
        (0..REPEATED_RUNS).map(|_| merged(RUST_PATH, base, ours, theirs).1).collect();
    assert!(runs.len() >= MIN_REPEATED_RUN_POPULATION);
    assert!(runs.iter().all(|plan| *plan == first));
}

#[test]
fn exhausted_budget_declines_with_a_typed_reason() {
    let triplet = parsed(
        RUST_PATH,
        "fn alpha() {}\n\nfn omega() {}\n",
        "fn alpha() {}\n\nfn left() {}\n\nfn omega() {}\n",
        "fn alpha() {}\n\nfn right() {}\n\nfn omega() {}\n",
    );
    let comparisons = match match_structural_triplet(RUST_PATH, &triplet).expect("match") {
        StructuralMatchOutcome::Matched(matching) => matching.comparisons(),
        StructuralMatchOutcome::Declined(decline) => panic!("matcher declined: {decline:?}"),
    };
    assert!(comparisons > 0);
    for limit in [comparisons, comparisons - 1] {
        match merge_structural_triplet_within(RUST_PATH, &triplet, limit).expect("merge") {
            StructuralMergeOutcome::Declined(decline) => {
                assert_eq!(decline.reason, StructuralDeclineReason::ComparisonBudget)
            }
            other => panic!("expected a budget decline at {limit}: {other:?}"),
        }
    }
    match merge_structural_triplet_within(RUST_PATH, &triplet, MAX_MERGE_STEPS).expect("merge") {
        StructuralMergeOutcome::Merged(plan) => assert!(plan.steps() > comparisons),
        other => panic!("expected a clean merge: {other:?}"),
    }
}
