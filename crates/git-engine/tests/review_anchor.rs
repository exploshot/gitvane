use git_engine::{
    AnchorReconciliationRequest, AnchorRequest, RevisionText, build_anchor, reconcile_anchor,
};
use shared_errors::{Error, ReviewAnchorRejection};
use shared_types::{
    AnchorConfidence, AnchorOrphanReason, AnchorPathMapping, AnchorResolution, DiffSide,
    HeadTransition, ReviewAnchor,
};

const ALPHA_PATH: &str = "src/alpha.rs";
const RENAMED_PATH: &str = "src/renamed.rs";
const TRAVERSING_PATH: &str = "../outside/alpha.rs";
const PREVIOUS_BASE_OID: &str = "1111111111222222222233333333334444444444";
const PREVIOUS_HEAD_OID: &str = "5555555555666666666677777777778888888888";
const NEXT_BASE_OID: &str = "99999999990000000000aaaaaaaaaabbbbbbbbbb";
const NEXT_HEAD_OID: &str = "ccccccccccddddddddddeeeeeeeeeeffffffffff";
const TARGET_LINE: &str = "    let three = 3;";
const ANCHOR_LINE: u32 = 4;
const CONTEXT_WINDOW: usize = 3;
const MINIMUM_VARIANT_COUNT: usize = 1;
const DELETION_START_INDEX: usize = 2;
const DELETION_END_INDEX: usize = 5;

const PREVIOUS_LINES: [&str; 8] = [
    "fn alpha() {",
    "    let one = 1;",
    "    let two = 2;",
    TARGET_LINE,
    "    let four = 4;",
    "    let five = 5;",
    "    let six = 6;",
    "}",
];

const INSERTED_LINES: [&str; 2] = ["use std::fmt;", ""];

const DUPLICATED_TARGET_LINES: [&str; 12] = [
    "fn beta() {",
    "    let a = 1;",
    "    let b = 2;",
    TARGET_LINE,
    "    let c = 3;",
    "}",
    "fn gamma() {",
    "    let d = 4;",
    "    let e = 5;",
    TARGET_LINE,
    "    let f = 6;",
    "}",
];

fn revision(lines: &[&str]) -> RevisionText {
    let text = format!("{}\n", lines.join("\n"));
    RevisionText::from_text(&text).expect("fixture revision must parse")
}

fn deleted_span_lines() -> Vec<&'static str> {
    let mut lines = Vec::new();
    lines.extend_from_slice(&PREVIOUS_LINES[..DELETION_START_INDEX]);
    lines.extend_from_slice(&PREVIOUS_LINES[DELETION_END_INDEX..]);
    lines
}

fn inserted_above_lines() -> Vec<&'static str> {
    let mut lines = INSERTED_LINES.to_vec();
    lines.extend_from_slice(&PREVIOUS_LINES);
    lines
}

fn previous_anchor(previous: &RevisionText) -> ReviewAnchor {
    let request = AnchorRequest {
        file_path: ALPHA_PATH,
        side: DiffSide::New,
        line_start: ANCHOR_LINE,
        line_end: ANCHOR_LINE,
        base_oid: PREVIOUS_BASE_OID,
        head_oid: PREVIOUS_HEAD_OID,
    };
    build_anchor(&request, previous).expect("fixture anchor must build")
}

fn transition(renames: Vec<AnchorPathMapping>) -> HeadTransition {
    HeadTransition {
        previous_base_oid: PREVIOUS_BASE_OID.to_string(),
        previous_head_oid: PREVIOUS_HEAD_OID.to_string(),
        next_base_oid: NEXT_BASE_OID.to_string(),
        next_head_oid: NEXT_HEAD_OID.to_string(),
        renames,
    }
}

fn reconcile_against(next: Option<&RevisionText>) -> AnchorResolution {
    reconcile_result(next, Vec::new()).expect("reconciliation must classify the anchor")
}

fn reconcile_result(
    next: Option<&RevisionText>,
    renames: Vec<AnchorPathMapping>,
) -> Result<AnchorResolution, Error> {
    let previous = revision(&PREVIOUS_LINES);
    let anchor = previous_anchor(&previous);
    let transition = transition(renames);
    reconcile_anchor(&AnchorReconciliationRequest {
        anchor: &anchor,
        transition: &transition,
        previous: &previous,
        next,
    })
}

fn rejection(error: Error) -> ReviewAnchorRejection {
    match error {
        Error::ReviewAnchor { reason } => reason,
        other => panic!("expected a review anchor rejection: {other:?}"),
    }
}

#[test]
fn insertion_above_relocates_the_anchor_by_the_inserted_lines() {
    let next = revision(&inserted_above_lines());
    assert_eq!(next.line_count(), PREVIOUS_LINES.len() + INSERTED_LINES.len());
    match reconcile_against(Some(&next)) {
        AnchorResolution::Relocated { anchor, confidence, line_shift } => {
            let inserted =
                u32::try_from(INSERTED_LINES.len()).expect("fixture length must convert");
            assert_eq!(line_shift, i64::from(inserted));
            assert_eq!(confidence, AnchorConfidence::ContextExact);
            assert_eq!(anchor.line_start, ANCHOR_LINE + inserted);
            assert_eq!(anchor.file_path, ALPHA_PATH);
        }
        other => panic!("an insertion above the anchor must relocate it: {other:?}"),
    }
}

#[test]
fn deletion_spanning_the_anchor_orphans_it_with_the_previous_text() {
    let next = revision(&deleted_span_lines());
    match reconcile_against(Some(&next)) {
        AnchorResolution::Orphaned { previous, reason, snippet } => {
            assert_eq!(reason, AnchorOrphanReason::TargetContentChanged);
            assert_eq!(previous.line_start, ANCHOR_LINE);
            assert_eq!(snippet.target, vec![TARGET_LINE.to_string()]);
            assert_eq!(snippet.leading_context.len(), CONTEXT_WINDOW);
            assert_eq!(snippet.trailing_context.len(), CONTEXT_WINDOW);
        }
        other => panic!("a deletion spanning the anchor must orphan it: {other:?}"),
    }
}

#[test]
fn rename_carries_the_anchor_to_the_successor_path() {
    let next = revision(&PREVIOUS_LINES);
    let renames = vec![AnchorPathMapping {
        previous_path: ALPHA_PATH.to_string(),
        next_path: RENAMED_PATH.to_string(),
    }];
    let resolution =
        reconcile_result(Some(&next), renames).expect("a rename must classify the anchor");
    match resolution {
        AnchorResolution::Relocated { anchor, confidence, line_shift } => {
            assert_eq!(anchor.file_path, RENAMED_PATH);
            assert_eq!(anchor.line_start, ANCHOR_LINE);
            assert_eq!(line_shift, 0);
            assert_eq!(confidence, AnchorConfidence::ContextExact);
        }
        other => panic!("a rename must relocate the anchor: {other:?}"),
    }
}

#[test]
fn duplicated_target_orphans_rather_than_guessing() {
    let next = revision(&DUPLICATED_TARGET_LINES);
    let occurrences = DUPLICATED_TARGET_LINES.iter().filter(|line| **line == TARGET_LINE).count();
    assert!(occurrences > MINIMUM_VARIANT_COUNT, "the fixture must duplicate the anchored line");
    match reconcile_against(Some(&next)) {
        AnchorResolution::Orphaned { reason, .. } => {
            assert_eq!(reason, AnchorOrphanReason::AmbiguousMatch);
        }
        other => panic!("a duplicated target must orphan the anchor: {other:?}"),
    }
}

#[test]
fn traversing_anchor_path_is_rejected() {
    let previous = revision(&PREVIOUS_LINES);
    let mut anchor = previous_anchor(&previous);
    anchor.file_path = TRAVERSING_PATH.to_string();
    let transition = transition(Vec::new());
    let error = reconcile_anchor(&AnchorReconciliationRequest {
        anchor: &anchor,
        transition: &transition,
        previous: &previous,
        next: Some(&previous),
    })
    .expect_err("a traversing anchor path must be rejected");
    assert_eq!(rejection(error), ReviewAnchorRejection::FilePathInvalid);
}
