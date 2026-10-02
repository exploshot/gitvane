use std::collections::BTreeSet;

use git_engine::{
    AnchorReconciliationRequest, AnchorRequest, RevisionText, build_anchor, reconcile_anchor,
};
use shared_errors::{Error, ReviewAnchorRejection};
use shared_types::{
    AnchorConfidence, AnchorOrphanReason, AnchorPathMapping, AnchorResolution, DiffSide,
    HeadTransition, ReviewAnchor,
};
use specta::{DataType, Generics, Type, TypeMap};

const ALPHA_PATH: &str = "src/alpha.rs";
const RENAMED_PATH: &str = "src/renamed.rs";
const TRAVERSING_PATH: &str = "../outside/alpha.rs";
const PREVIOUS_BASE_OID: &str = "1111111111222222222233333333334444444444";
const PREVIOUS_HEAD_OID: &str = "5555555555666666666677777777778888888888";
const NEXT_BASE_OID: &str = "99999999990000000000aaaaaaaaaabbbbbbbbbb";
const NEXT_HEAD_OID: &str = "ccccccccccddddddddddeeeeeeeeeeffffffffff";
const TARGET_LINE: &str = "    let three = 3;";
const ANCHOR_LINE: u32 = 4;
const OID_HEX_LEN: usize = 40;
const CONTEXT_WINDOW: usize = 3;
const MINIMUM_VARIANT_COUNT: usize = 1;
const MINIMUM_FIXTURE_COUNT: usize = 7;
const DELETION_START_INDEX: usize = 2;
const DELETION_END_INDEX: usize = 5;
const INVERTED_LINE_START: u32 = 5;
const INVERTED_LINE_END: u32 = 2;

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

const REWRITTEN_CONTEXT_LINES: [&str; 8] = [
    "fn alpha(scale: u32) -> u32 {",
    "    let first = scale;",
    "    let second = scale + 1;",
    TARGET_LINE,
    "    let fourth = scale + 3;",
    "    let fifth = scale + 4;",
    "    let sixth = scale + 5;",
    "}",
];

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

fn declared_variant_count<T: Type>(label: &str) -> usize {
    let mut type_map = TypeMap::default();
    match <T as Type>::inline(&mut type_map, Generics::Definition) {
        DataType::Enum(declared) => declared.variants().len(),
        other => panic!("{label} must describe itself as an enum: {other:?}"),
    }
}

fn resolution_tag(resolution: &AnchorResolution) -> &'static str {
    match resolution {
        AnchorResolution::Exact { .. } => "Exact",
        AnchorResolution::Relocated { .. } => "Relocated",
        AnchorResolution::Orphaned { .. } => "Orphaned",
    }
}

fn orphan_tag(reason: AnchorOrphanReason) -> &'static str {
    match reason {
        AnchorOrphanReason::FileRemoved => "FileRemoved",
        AnchorOrphanReason::TargetContentChanged => "TargetContentChanged",
        AnchorOrphanReason::AmbiguousMatch => "AmbiguousMatch",
    }
}

fn confidence_tag(confidence: AnchorConfidence) -> &'static str {
    match confidence {
        AnchorConfidence::ContextExact => "ContextExact",
        AnchorConfidence::ContextDrifted => "ContextDrifted",
    }
}

#[test]
fn fixture_oids_are_full_object_identifiers() {
    let oids = [PREVIOUS_BASE_OID, PREVIOUS_HEAD_OID, NEXT_BASE_OID, NEXT_HEAD_OID];
    assert!(oids.len() >= MINIMUM_VARIANT_COUNT, "the fixture must declare object identifiers");
    for oid in oids {
        assert_eq!(oid.len(), OID_HEX_LEN, "fixture oid '{oid}' must be a full object identifier");
    }
}

#[test]
fn anchor_records_its_surrounding_context() {
    let previous = revision(&PREVIOUS_LINES);
    assert_eq!(previous.line_count(), PREVIOUS_LINES.len());
    let anchor = previous_anchor(&previous);
    assert_eq!(anchor.line_start, ANCHOR_LINE);
    assert_eq!(anchor.line_end, ANCHOR_LINE);
    assert_ne!(anchor.context_hash, anchor.target_hash);
}

#[test]
fn unchanged_file_keeps_the_anchor_exact() {
    let next = revision(&PREVIOUS_LINES);
    match reconcile_against(Some(&next)) {
        AnchorResolution::Exact { anchor } => {
            assert_eq!(anchor.file_path, ALPHA_PATH);
            assert_eq!(anchor.line_start, ANCHOR_LINE);
            assert_eq!(anchor.head_oid, NEXT_HEAD_OID);
            assert_eq!(anchor.base_oid, NEXT_BASE_OID);
        }
        other => panic!("an unchanged file must keep the anchor exact: {other:?}"),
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
fn vanished_context_relocates_with_reduced_confidence() {
    let next = revision(&REWRITTEN_CONTEXT_LINES);
    match reconcile_against(Some(&next)) {
        AnchorResolution::Relocated { anchor, confidence, line_shift } => {
            assert_eq!(confidence, AnchorConfidence::ContextDrifted);
            assert_eq!(line_shift, 0);
            assert_eq!(anchor.line_start, ANCHOR_LINE);
        }
        other => panic!("a vanished context must relocate with reduced confidence: {other:?}"),
    }
}

#[test]
fn removed_file_orphans_the_anchor() {
    match reconcile_against(None) {
        AnchorResolution::Orphaned { reason, snippet, .. } => {
            assert_eq!(reason, AnchorOrphanReason::FileRemoved);
            assert_eq!(snippet.target, vec![TARGET_LINE.to_string()]);
        }
        other => panic!("a removed file must orphan the anchor: {other:?}"),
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

#[test]
fn inverted_anchor_range_is_rejected() {
    let previous = revision(&PREVIOUS_LINES);
    let mut anchor = previous_anchor(&previous);
    anchor.line_start = INVERTED_LINE_START;
    anchor.line_end = INVERTED_LINE_END;
    let transition = transition(Vec::new());
    let error = reconcile_anchor(&AnchorReconciliationRequest {
        anchor: &anchor,
        transition: &transition,
        previous: &previous,
        next: Some(&previous),
    })
    .expect_err("an inverted anchor range must be rejected");
    assert_eq!(rejection(error), ReviewAnchorRejection::LineRangeInverted);
}

#[test]
fn transition_from_another_commit_is_rejected() {
    let previous = revision(&PREVIOUS_LINES);
    let anchor = previous_anchor(&previous);
    let mut transition = transition(Vec::new());
    transition.previous_head_oid = NEXT_HEAD_OID.to_string();
    let error = reconcile_anchor(&AnchorReconciliationRequest {
        anchor: &anchor,
        transition: &transition,
        previous: &previous,
        next: Some(&previous),
    })
    .expect_err("a transition from another commit must be rejected");
    assert_eq!(rejection(error), ReviewAnchorRejection::TransitionOriginMismatch);
}

#[test]
fn previous_revision_that_contradicts_the_anchor_is_rejected() {
    let previous = revision(&PREVIOUS_LINES);
    let anchor = previous_anchor(&previous);
    let contradicting = revision(&REWRITTEN_CONTEXT_LINES);
    let transition = transition(Vec::new());
    let error = reconcile_anchor(&AnchorReconciliationRequest {
        anchor: &anchor,
        transition: &transition,
        previous: &contradicting,
        next: Some(&previous),
    })
    .expect_err("a contradicting previous revision must be rejected");
    assert_eq!(rejection(error), ReviewAnchorRejection::PreviousRevisionMismatch);
}

#[test]
fn every_resolution_and_orphan_reason_is_reached_by_a_fixture() {
    let unchanged = revision(&PREVIOUS_LINES);
    let inserted = revision(&inserted_above_lines());
    let deleted = revision(&deleted_span_lines());
    let rewritten = revision(&REWRITTEN_CONTEXT_LINES);
    let duplicated = revision(&DUPLICATED_TARGET_LINES);
    let renames = vec![AnchorPathMapping {
        previous_path: ALPHA_PATH.to_string(),
        next_path: RENAMED_PATH.to_string(),
    }];
    let renamed = reconcile_result(Some(&unchanged), renames)
        .expect("the rename fixture must classify the anchor");
    let resolutions = vec![
        reconcile_against(Some(&unchanged)),
        reconcile_against(Some(&inserted)),
        reconcile_against(Some(&deleted)),
        reconcile_against(Some(&rewritten)),
        reconcile_against(Some(&duplicated)),
        reconcile_against(None),
        renamed,
    ];
    assert!(
        resolutions.len() >= MINIMUM_FIXTURE_COUNT,
        "the drift fixtures must cover every reconciliation outcome"
    );

    let declared_resolutions = declared_variant_count::<AnchorResolution>("AnchorResolution");
    let declared_reasons = declared_variant_count::<AnchorOrphanReason>("AnchorOrphanReason");
    let declared_confidences = declared_variant_count::<AnchorConfidence>("AnchorConfidence");
    assert!(
        declared_resolutions >= MINIMUM_VARIANT_COUNT,
        "AnchorResolution must declare variants"
    );
    assert!(declared_reasons >= MINIMUM_VARIANT_COUNT, "AnchorOrphanReason must declare variants");
    assert!(
        declared_confidences >= MINIMUM_VARIANT_COUNT,
        "AnchorConfidence must declare variants"
    );

    let mut reached_resolutions = BTreeSet::new();
    let mut reached_reasons = BTreeSet::new();
    let mut reached_confidences = BTreeSet::new();
    for resolution in &resolutions {
        reached_resolutions.insert(resolution_tag(resolution));
        match resolution {
            AnchorResolution::Orphaned { reason, .. } => {
                reached_reasons.insert(orphan_tag(*reason));
            }
            AnchorResolution::Relocated { confidence, .. } => {
                reached_confidences.insert(confidence_tag(*confidence));
            }
            AnchorResolution::Exact { .. } => {}
        }
    }

    assert_eq!(
        reached_resolutions.len(),
        declared_resolutions,
        "reached resolutions: {reached_resolutions:?}"
    );
    assert_eq!(reached_reasons.len(), declared_reasons, "reached reasons: {reached_reasons:?}");
    assert_eq!(
        reached_confidences.len(),
        declared_confidences,
        "reached confidences: {reached_confidences:?}"
    );
}
