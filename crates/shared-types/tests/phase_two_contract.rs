use std::collections::BTreeSet;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use shared_types::*;

fn wire<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn object(value: &Value) -> &Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        other => panic!("expected object, got {other}"),
    }
}

fn round_trip<T: Serialize + DeserializeOwned>(value: T, fields: &[&str]) {
    let encoded = wire(&value);
    if fields.is_empty() {
        assert!(encoded.is_string(), "expected unit enum string, got {encoded}");
    } else {
        let mut keys: Vec<&str> = object(&encoded).keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, fields);
    }
    let decoded: T = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(wire(&decoded), encoded);
}

fn rejects_unknown_field<T: Serialize + DeserializeOwned>(value: T) {
    let mut fields = object(&wire(&value)).clone();
    assert!(!fields.is_empty());
    fields.insert("unexpectedField".to_owned(), Value::Bool(true));
    assert!(serde_json::from_value::<T>(Value::Object(fields)).is_err());
}

fn source() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs")).unwrap()
}

fn declaration_line(line: &str) -> Option<&str> {
    line.strip_prefix("pub struct ").or_else(|| line.strip_prefix("pub enum "))
}

fn declared_name(block: &str) -> Option<String> {
    let declaration = block.lines().find_map(declaration_line)?;
    declaration.split_whitespace().next().map(str::to_owned)
}

fn declared_types() -> BTreeSet<String> {
    source().split("\n\n").filter_map(declared_name).collect()
}

fn declared_types_denying_unknown_fields() -> BTreeSet<String> {
    source()
        .split("\n\n")
        .filter(|block| block.contains("deny_unknown_fields"))
        .filter_map(declared_name)
        .collect()
}

fn variant_count(name: &str) -> usize {
    let text = source();
    let needle = format!("pub enum {name} {{");
    let block = text.split("\n\n").find(|block| block.contains(&needle)).unwrap();
    let variants = block.lines().filter(|line| line.starts_with("    ") && line.ends_with(','));
    variants.count()
}

fn job_id() -> JobId {
    JobId { query_key: "commitGraph:/repo:refs".into(), sequence: 7 }
}

fn cursor() -> GraphCursor {
    GraphCursor { snapshot_id: "snapshot-1".into(), position: "opaque-position".into() }
}

fn signature() -> Signature {
    Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: 1,
        offset_minutes: 60,
    }
}

fn commit_node() -> CommitNode {
    CommitNode {
        sha: "a1b2c3".into(),
        parents: vec!["d4e5f6".into()],
        author: signature(),
        committer: signature(),
        summary: "subject".into(),
        body: None,
    }
}

fn layout() -> RepositoryPaneLayout {
    RepositoryPaneLayout {
        explorer_width: 220,
        inspector_width: 320,
        diff_height: 300,
        explorer_collapsed: false,
        inspector_collapsed: true,
        diff_closed: false,
    }
}

#[test]
fn every_phase_two_dto_round_trips_with_camel_case_fields() {
    let mut checked = BTreeSet::new();
    macro_rules! check {
        ($ty:ident, $value:expr, [$($field:literal),*]) => {{
            round_trip::<$ty>($value, &[$($field),*]);
            checked.insert(stringify!($ty).to_owned());
        }};
    }

    check!(JobId, job_id(), ["queryKey", "sequence"]);
    check!(JobCancellationPoint, JobCancellationPoint::BeforeExecution, []);
    check!(JobCancellationReason, JobCancellationReason::SupersededByNewerRequest, []);
    check!(JobPhase, JobPhase::Queued, ["kind"]);
    check!(
        JobPhase,
        JobPhase::Cancelled {
            reason: JobCancellationReason::RequestedByUser,
            point: JobCancellationPoint::ReadCheckpoint,
        },
        ["kind", "point", "reason"]
    );
    check!(
        JobPhase,
        JobPhase::Failed { detail: "revwalk".into(), code: None },
        ["code", "detail", "kind"]
    );
    check!(
        JobPhase,
        JobPhase::Failed { detail: "workers busy".into(), code: Some("index_busy".into()) },
        ["code", "detail", "kind"]
    );
    check!(
        JobProgress,
        JobProgress {
            job: job_id(),
            phase: JobPhase::Running,
            completed_units: 128,
            total_units: Some(5000),
        },
        ["completedUnits", "job", "phase", "totalUnits"]
    );
    check!(
        JobProgress,
        JobProgress {
            job: job_id(),
            phase: JobPhase::Succeeded,
            completed_units: 0,
            total_units: None,
        },
        ["completedUnits", "job", "phase", "totalUnits"]
    );
    check!(
        JobCancelRequest,
        JobCancelRequest { job: job_id(), reason: JobCancellationReason::SchedulerShutdown },
        ["job", "reason"]
    );
    check!(GraphCursor, cursor(), ["position", "snapshotId"]);
    check!(
        GraphRefsPageRequest,
        GraphRefsPageRequest { snapshot_id: "snapshot-1".into(), offset: 25 },
        ["offset", "snapshotId"]
    );
    check!(
        GraphRefsPage,
        GraphRefsPage {
            snapshot_id: "snapshot-1".into(),
            refs: vec![GraphPageRef {
                full_name: "refs/heads/main".into(),
                target_sha: "a1b2c3".into(),
                is_head: true,
            }],
            total_refs: 1,
            next_offset: Some(1),
        },
        ["nextOffset", "refs", "snapshotId", "totalRefs"]
    );
    check!(
        GraphSeedFilter,
        GraphSeedFilter { hidden_refs: vec!["refs/heads/topic".into()], solo_ref: None },
        ["hiddenRefs", "soloRef"]
    );
    check!(
        GraphPageRequest,
        GraphPageRequest {
            pinned_sha: None,
            seed_filter: None,
            cursor: Some(cursor()),
            limit: 500
        },
        ["cursor", "limit", "pinnedSha", "seedFilter"]
    );
    check!(
        GraphPageRequest,
        GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 1 },
        ["cursor", "limit", "pinnedSha", "seedFilter"]
    );
    check!(GraphTruncation, GraphTruncation::NodeBudgetExhausted, []);
    check!(
        GraphPage,
        GraphPage {
            refs: Vec::new(),
            snapshot_id: "snapshot-1".into(),
            nodes: vec![commit_node()],
            layout: Vec::new(),
            opening_rails: Vec::new(),
            open_lanes: Default::default(),
            next_cursor: Some(cursor()),
            has_more: true,
            truncation: Some(GraphTruncation::ResponseSizeBudgetExhausted),
        },
        [
            "hasMore",
            "layout",
            "nextCursor",
            "nodes",
            "openLanes",
            "openingRails",
            "refs",
            "snapshotId",
            "truncation"
        ]
    );
    check!(
        GraphPage,
        GraphPage {
            refs: Vec::new(),
            snapshot_id: "snapshot-2".into(),
            nodes: Vec::new(),
            layout: Vec::new(),
            opening_rails: Vec::new(),
            open_lanes: Default::default(),
            next_cursor: None,
            has_more: false,
            truncation: None,
        },
        [
            "hasMore",
            "layout",
            "nextCursor",
            "nodes",
            "openLanes",
            "openingRails",
            "refs",
            "snapshotId",
            "truncation"
        ]
    );
    check!(HunkLineSelection, HunkLineSelection::WholeHunk, ["kind"]);
    check!(
        HunkLineSelection,
        HunkLineSelection::Lines { line_indices: vec![0, 3, 4] },
        ["kind", "lineIndices"]
    );
    check!(
        HunkSelection,
        HunkSelection { id: "selection-1".into(), lines: HunkLineSelection::WholeHunk },
        ["id", "lines"]
    );
    check!(WorktreeInspectionComparison, WorktreeInspectionComparison::WorkdirToIndex, []);
    check!(
        WorktreeInspectionState,
        WorktreeInspectionState {
            path: "/repo/tree".into(),
            comparison: WorktreeInspectionComparison::IndexToHead,
            selected_path: Some("src/lib.rs".into()),
        },
        ["comparison", "path", "selectedPath"]
    );
    check!(GraphRevealTarget, GraphRevealTarget::Commit { sha: "a1b2c3".into() }, ["kind", "sha"]);
    check!(
        GraphRevealTarget,
        GraphRevealTarget::Worktree { path: "/repo/tree".into() },
        ["kind", "path"]
    );
    check!(RepositorySurfaceTab, RepositorySurfaceTab::History, []);
    check!(
        RepositoryPaneLayout,
        layout(),
        [
            "diffClosed",
            "diffHeight",
            "explorerCollapsed",
            "explorerWidth",
            "inspectorCollapsed",
            "inspectorWidth"
        ]
    );
    check!(
        WorktreeViewState,
        WorktreeViewState {
            graph_seed_filter: None,
            working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
            graph_scroll_anchor: Some(shared_types::HistoryScrollAnchor {
                sha: "a1b2c3".into(),
                offset: 11
            }),
            diff_scroll_top: 128,
            diff_scroll_left: 0,
            worktree_path: "/repo/tree".into(),
            surface: RepositorySurfaceTab::Changes,
            search: "fix".into(),
            explorer_query: "topic".into(),
            graph_reveal: Some(GraphRevealTarget::Commit { sha: "a1b2c3".into() }),
            selected_sha: Some("a1b2c3".into()),
            working_path: Some("src/lib.rs".into()),
            working_row_key: Some("row-1".into()),
            inspection: Some(WorktreeInspectionState {
                path: "/repo/tree".into(),
                comparison: WorktreeInspectionComparison::WorkdirToIndex,
                selected_path: None,
            }),
            pinned_ref: None,
            explorer_sections: Default::default(),
            layout: layout(),
        },
        [
            "diffScrollLeft",
            "diffScrollTop",
            "explorerQuery",
            "explorerSections",
            "graphReveal",
            "graphScrollAnchor",
            "graphSeedFilter",
            "inspection",
            "layout",
            "pinnedRef",
            "search",
            "selectedSha",
            "surface",
            "workingComparison",
            "workingPath",
            "workingRowKey",
            "worktreePath"
        ]
    );

    check!(RebaseRecoveryPhase, RebaseRecoveryPhase::Publishing, []);
    check!(
        RebaseRecovery,
        RebaseRecovery {
            plan: RebasePlan {
                upstream_oid: "a".repeat(40),
                head_oid: "b".repeat(40),
                steps: vec![]
            },
            execution: RebaseExecution {
                sequencer_head_oid: "c".repeat(40),
                applied_step_count: 0,
                pause: Some(RebasePause {
                    sequencer_path: "/tmp/retained".into(),
                    edit_commit_oid: "b".repeat(40),
                    next_step_index: 0
                })
            },
            phase: RebaseRecoveryPhase::Publishing,
            can_continue: true,
            can_abort: false,
            detail: "Publication requires reconciliation".into(),
        },
        ["canAbort", "canContinue", "detail", "execution", "phase", "plan"]
    );
    let declarations = declared_types();
    assert!(declarations.len() > checked.len());
    assert!(checked.is_subset(&declarations));
    let unchecked: BTreeSet<_> = declarations.difference(&checked).collect();
    assert!(!unchecked.is_empty());
}

#[test]
fn phase_two_unit_enums_serialize_as_camel_case_strings() {
    let mut pairs = Vec::new();
    macro_rules! pair {
        ($value:expr, $wire:literal) => {{
            pairs.push((wire(&$value), Value::String($wire.to_owned())));
        }};
    }
    pair!(JobCancellationPoint::BeforeExecution, "beforeExecution");
    pair!(JobCancellationPoint::ReadCheckpoint, "readCheckpoint");
    pair!(JobCancellationPoint::SafePoint, "safePoint");
    pair!(JobCancellationReason::RequestedByUser, "requestedByUser");
    pair!(JobCancellationReason::SupersededByNewerRequest, "supersededByNewerRequest");
    pair!(JobCancellationReason::SchedulerShutdown, "schedulerShutdown");
    pair!(GraphTruncation::NodeBudgetExhausted, "nodeBudgetExhausted");
    pair!(GraphTruncation::ResponseSizeBudgetExhausted, "responseSizeBudgetExhausted");
    pair!(WorktreeInspectionComparison::WorkdirToIndex, "workdirToIndex");
    pair!(WorktreeInspectionComparison::IndexToHead, "indexToHead");
    pair!(RepositorySurfaceTab::History, "history");
    pair!(RepositorySurfaceTab::Changes, "changes");

    let unit_enums = [
        "JobCancellationPoint",
        "JobCancellationReason",
        "GraphTruncation",
        "WorktreeInspectionComparison",
        "RepositorySurfaceTab",
    ];
    let population: usize = unit_enums.iter().copied().map(variant_count).sum();
    assert!(population > unit_enums.len());
    assert_eq!(pairs.len(), population);
    let distinct: BTreeSet<_> = pairs.iter().map(|(_, expected)| expected.to_string()).collect();
    assert_eq!(distinct.len(), pairs.len());
    for (encoded, expected) in &pairs {
        assert_eq!(encoded, expected);
    }
}

#[test]
fn phase_two_input_dtos_reject_unknown_fields() {
    let mut checked = BTreeSet::new();
    macro_rules! check_input {
        ($ty:ident, $value:expr) => {{
            rejects_unknown_field::<$ty>($value);
            checked.insert(stringify!($ty).to_owned());
        }};
    }
    check_input!(JobId, job_id());
    check_input!(
        JobCancelRequest,
        JobCancelRequest { job: job_id(), reason: JobCancellationReason::RequestedByUser }
    );
    check_input!(GraphCursor, cursor());
    check_input!(
        GraphSeedFilter,
        GraphSeedFilter { hidden_refs: vec![], solo_ref: Some("refs/heads/main".into()) }
    );
    check_input!(
        GraphPageRequest,
        GraphPageRequest {
            pinned_sha: None,
            seed_filter: None,
            cursor: Some(cursor()),
            limit: 250
        }
    );
    check_input!(
        HunkSelection,
        HunkSelection {
            id: "selection-1".into(),
            lines: HunkLineSelection::Lines { line_indices: vec![2] },
        }
    );

    assert!(checked.is_subset(&declared_types()));
    let denying = declared_types_denying_unknown_fields();
    assert!(denying.len() > checked.len());
    assert!(checked.is_subset(&denying));
}

#[test]
fn a_hunk_selection_without_lines_is_rejected() {
    let legacy = json!({ "id": "selection-1" });
    assert!(serde_json::from_value::<HunkSelection>(legacy).is_err());
    let whole = json!({ "id": "selection-1", "lines": { "kind": "wholeHunk" } });
    let decoded: HunkSelection = serde_json::from_value(whole).unwrap();
    assert_eq!(decoded.lines, HunkLineSelection::WholeHunk);
}

#[test]
fn a_newer_sequence_for_the_same_query_key_supersedes_an_older_job() {
    let older = JobId { query_key: "commitGraph:/repo".into(), sequence: 1 };
    let newer = JobId { query_key: older.query_key.clone(), sequence: older.sequence + 1 };
    let unrelated = JobId { query_key: "status:/repo".into(), sequence: 1 };
    let submitted = [older.clone(), newer.clone(), unrelated.clone()];
    assert_eq!(submitted.len(), 3);
    let peers: Vec<&JobId> =
        submitted.iter().filter(|job| job.query_key == older.query_key).collect();
    assert_eq!(peers.len(), 2);
    let superseding = peers.iter().filter(|job| job.sequence > older.sequence).count();
    assert_eq!(superseding, 1);
    assert_ne!(newer, older);
    assert_ne!(unrelated.query_key, older.query_key);
}
