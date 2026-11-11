use gitvane_core::stack_panel::StackPanelData;
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    StackAction, StackBody, StackField, StackModel, StackPlan, StackRefusal, StackSections,
};
use shared_types::{
    Stack, StackBranchCommit, StackBranchSummary, StackDiscoveryRejection, StackDiscoveryState,
    StackEdge, StackId, StackListing, StackNode, StackNodeOutcome, StackNodePreview,
    StackNodePreviewVerdict, StackOperation, StackOperationId, StackOperationKind,
    StackOperationState, StackPause, StackPauseReason, StackPreview, StackProvenance,
    StackReconciliation, StackRestorePoint, StackRestorePointStatus,
};

const STACK_ID: &str = "stack-1";
const OPERATION_ID: &str = "operation-1";
const TRUNK: &str = "main";
const FIRST_BRANCH: &str = "feature-a";
const SECOND_BRANCH: &str = "feature-b";
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const EXPECTED_BRANCH_ROWS: usize = 2;
const EXPECTED_PAUSED_ACTIONS: usize = 3;
const STACK_NAME: &str = "payments";

fn node(branch: &str) -> StackNode {
    StackNode { branch_name: branch.to_owned(), tip_oid: OID.to_owned(), provider_binding: None }
}

fn stack() -> Stack {
    Stack {
        id: StackId::new(STACK_ID.to_owned()),
        repository_identity: "/work/repo".to_owned(),
        trunk_branch: TRUNK.to_owned(),
        display_name: Some(STACK_NAME.to_owned()),
        schema_version: shared_types::STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![node(FIRST_BRANCH), node(SECOND_BRANCH)],
        edges: Vec::new(),
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn summary(branch: &str, checked_out: bool) -> StackBranchSummary {
    StackBranchSummary {
        branch_name: branch.to_owned(),
        parent_branch: TRUNK.to_owned(),
        parent_tip_oid: None,
        base_oid: None,
        tip_oid: Some(OID.to_owned()),
        ahead: 2,
        behind: 0,
        files_changed: 3,
        additions: 10,
        deletions: 4,
        commits: Vec::new(),
        commits_truncated: false,
        checked_out,
        can_adopt_tip: false,
        pull_request: None,
        unavailable: None,
    }
}

fn paused_operation() -> StackOperation {
    StackOperation {
        id: StackOperationId::new(OPERATION_ID.to_owned()),
        stack_id: StackId::new(STACK_ID.to_owned()),
        kind: StackOperationKind::Restack,
        state: StackOperationState::Paused {
            pauses: vec![StackPause {
                branch_name: SECOND_BRANCH.to_owned(),
                worktree_path: "/work/repo".to_owned(),
                conflicted_paths: vec!["a.rs".to_owned()],
                diverged_paths: Vec::new(),
                blocked_descendants: Vec::new(),
                reason: StackPauseReason::Conflict,
            }],
        },
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: 0,
        updated_at_unix_ms: 0,
    }
}

fn data(operations: Vec<StackOperation>) -> StackPanelData {
    let stack = stack();
    StackPanelData {
        listing: StackListing {
            stacks: vec![stack.clone()],
            candidates: Vec::new(),
            rejected: Vec::new(),
            discovery_state: StackDiscoveryState::Available,
        },
        operations,
        selected: Some(stack),
        summaries: vec![summary(FIRST_BRANCH, true), summary(SECOND_BRANCH, false)],
        reconciliations: vec![StackReconciliation {
            branch_name: SECOND_BRANCH.to_owned(),
            outcome: StackNodeOutcome::Conflicted,
        }],
        restore_points: vec![StackRestorePoint {
            operation_id: StackOperationId::new(OPERATION_ID.to_owned()),
            stack_id: Some(StackId::new(STACK_ID.to_owned())),
            branches: Vec::new(),
            written_at_unix_ms: None,
            status: StackRestorePointStatus::Restorable,
        }],
    }
}

fn model(operations: Vec<StackOperation>) -> StackModel {
    let mut model = StackModel::default();
    model.open();
    model.set_data(data(operations));
    model
}

fn sections(model: &StackModel) -> StackSections {
    match model.body() {
        StackBody::Sections(sections) => *sections,
        other => panic!("expected sections, got {other:?}"),
    }
}

fn preview() -> StackPreview {
    StackPreview {
        root_branch: None,
        stack_id: StackId::new(STACK_ID.to_owned()),
        operation_kind: StackOperationKind::Restack,
        affected_refs: Vec::new(),
        nodes: vec![StackNodePreview {
            branch_name: FIRST_BRANCH.to_owned(),
            verdict: StackNodePreviewVerdict::Clean,
            merge_base_collapse: None,
        }],
        before_edges: Vec::new(),
        after_edges: Vec::new(),
    }
}

#[test]
fn branch_rows_show_outcome_and_offer_checkout_only_elsewhere() {
    let sections = sections(&model(Vec::new()));
    assert_eq!(sections.branches.len(), EXPECTED_BRANCH_ROWS);
    let [current, other] = sections.branches.as_slice() else {
        panic!("two branch rows expected");
    };
    assert_eq!(current.actions, vec![(StackAction::History(0), copy::STACK_ACTION_HISTORY)]);
    assert!(current.detail.contains(copy::STACK_CHECKED_OUT));
    assert_eq!(
        other.actions,
        vec![
            (StackAction::Checkout(1), copy::STACK_ACTION_CHECKOUT),
            (StackAction::History(1), copy::STACK_ACTION_HISTORY),
        ]
    );
    assert!(other.detail.contains(copy::STACK_OUTCOME_CONFLICTED));
}

#[test]
fn checkout_plan_names_the_stack_branch() {
    let model = model(Vec::new());
    assert_eq!(model.checkout_plan(1), Ok(StackPlan::Checkout(SECOND_BRANCH.to_owned())));
    assert_eq!(model.checkout_plan(EXPECTED_BRANCH_ROWS), Err(StackRefusal::UnknownRow));
}

#[test]
fn apply_needs_a_preview_and_a_confirmation() {
    let mut model = model(Vec::new());
    assert_eq!(model.request_apply(), Err(StackRefusal::NoPreview));
    model.set_preview(preview());
    let sections = sections(&model);
    assert_eq!(sections.preview.len(), 1);
    assert!(sections.can_apply);
    assert_eq!(model.request_apply(), Ok(()));
    assert_eq!(model.confirmation().map(|text| text.title), Some(copy::STACK_CONFIRM_APPLY_TITLE));
    assert!(matches!(model.confirm(), Some(StackPlan::Apply(..))));
    model.clear_preview();
    assert_eq!(model.request_apply(), Err(StackRefusal::NoPreview));
}

#[test]
fn reload_keeps_a_preview_only_while_its_stack_is_selected() {
    let mut model = model(Vec::new());
    model.set_preview(preview());
    model.set_data(data(Vec::new()));
    assert_eq!(sections(&model).preview.len(), 1);
    let mut reloaded = data(Vec::new());
    reloaded.selected = None;
    model.set_data(reloaded);
    let sections = sections(&model);
    assert_eq!(sections.stacks.len(), 1);
    assert!(sections.preview.is_empty());
    assert_eq!(model.request_apply(), Err(StackRefusal::NoPreview));
}

#[test]
fn paused_operation_offers_continue_skip_and_abort_on_the_paused_branch() {
    let model = model(vec![paused_operation()]);
    let sections = sections(&model);
    assert_eq!(sections.operations.len(), 1);
    assert_eq!(sections.operations[0].actions.len(), EXPECTED_PAUSED_ACTIONS);
    assert_eq!(
        model.continue_plan(0),
        Ok(StackPlan::Continue {
            operation_id: OPERATION_ID.to_owned(),
            branch_name: SECOND_BRANCH.to_owned(),
        })
    );
    assert_eq!(
        model.skip_plan(0),
        Ok(StackPlan::Skip {
            operation_id: OPERATION_ID.to_owned(),
            branch_name: SECOND_BRANCH.to_owned(),
        })
    );
}

#[test]
fn abort_and_restore_wait_for_confirmation() {
    let mut model = model(vec![paused_operation()]);
    assert!(model.confirmation().is_none());
    assert_eq!(model.request_abort(0), Ok(()));
    assert_eq!(model.confirmation().map(|text| text.title), Some(copy::STACK_CONFIRM_ABORT_TITLE));
    assert_eq!(model.confirm(), Some(StackPlan::Abort(OPERATION_ID.to_owned())));
    assert!(model.confirmation().is_none());
    assert_eq!(model.request_restore(0), Ok(()));
    model.cancel();
    assert_eq!(model.confirm(), None);
    assert_eq!(model.request_restore(1), Err(StackRefusal::UnknownRow));
}

#[test]
fn rename_and_create_take_free_text_fields() {
    let mut model = model(Vec::new());
    assert_eq!(model.rename_plan(), Err(StackRefusal::Rename));
    assert_eq!(model.create_plan(), Err(StackRefusal::Create));
    model.set_draft(StackField::Name, " Payments refactor ".to_owned());
    assert!(
        matches!(model.rename_plan(), Ok(StackPlan::Rename(_, name)) if name == "Payments refactor")
    );
    assert_eq!(model.create_plan(), Err(StackRefusal::Create));
    model.set_draft(StackField::Trunk, TRUNK.to_owned());
    model.set_draft(StackField::Initial, FIRST_BRANCH.to_owned());
    assert_eq!(
        model.create_plan(),
        Ok(StackPlan::Create {
            name: "Payments refactor".to_owned(),
            trunk_branch: TRUNK.to_owned(),
            initial_branch: FIRST_BRANCH.to_owned(),
        })
    );
}

#[test]
fn restore_points_show_without_saved_stacks() {
    let mut model = StackModel::default();
    let mut orphaned = data(Vec::new());
    orphaned.listing.stacks.clear();
    orphaned.selected = None;
    let expected = orphaned.restore_points.len();
    model.set_data(orphaned);
    let sections = sections(&model);
    assert!(sections.stacks.is_empty());
    assert_eq!(sections.restore_points.len(), expected);
    assert_eq!(expected, 1);
}

#[test]
fn unread_and_empty_listings_show_notices() {
    let mut model = StackModel::default();
    assert_eq!(model.body(), StackBody::Notice(copy::STACK_UNAVAILABLE));
    model.begin_load();
    assert_eq!(model.body(), StackBody::Loading);
    let mut empty = data(Vec::new());
    empty.listing.stacks.clear();
    empty.selected = None;
    empty.restore_points.clear();
    model.set_data(empty);
    assert_eq!(model.body(), StackBody::Notice(copy::STACK_NONE));
    assert_eq!(model.preview_plan(), Err(StackRefusal::NoSelection));
}

const THIRD_BRANCH: &str = "feature-c";
const COMMIT_COUNT: usize = 2;
const BRANCH_LANE: usize = 1;

fn edge(child: &str, parent: &str) -> StackEdge {
    StackEdge {
        child_branch: child.to_owned(),
        parent_branch: parent.to_owned(),
        fork_oid: OID.to_owned(),
        primary: true,
    }
}

fn commit(subject: &str) -> StackBranchCommit {
    StackBranchCommit { oid: OID.to_owned(), subject: subject.to_owned() }
}

fn listed_model(truncated: bool) -> StackModel {
    let mut panel = data(Vec::new());
    panel.summaries[1].commits = vec![commit("first"), commit("second")];
    panel.summaries[1].commits_truncated = truncated;
    let mut model = StackModel::default();
    model.open();
    model.set_data(panel);
    model
}

#[test]
fn commit_list_expands_per_branch_and_locates_commits() {
    let mut model = listed_model(true);
    let collapsed = sections(&model);
    assert!(!collapsed.branches.is_empty());
    assert!(collapsed.branches.iter().all(|row| row.commits.is_empty()));
    assert!(
        collapsed.branches[1]
            .actions
            .contains(&(StackAction::ToggleCommits(1), copy::STACK_ACTION_SHOW_COMMITS))
    );
    assert_eq!(model.toggle_commits(1), Ok(()));
    let expanded = sections(&model);
    assert_eq!(expanded.branches[1].commits.len(), COMMIT_COUNT);
    assert!(expanded.branches[1].more_commits);
    assert!(expanded.branches[0].commits.is_empty());
    assert_eq!(expanded.branches[1].commits[1].action, StackAction::HistoryCommit(1, 1));
    assert_eq!(model.history_oid(1, Some(1)), Ok(OID.to_owned()));
    assert_eq!(model.history_oid(1, Some(COMMIT_COUNT)), Err(StackRefusal::UnknownRow));
    assert_eq!(model.history_oid(0, None), Ok(OID.to_owned()));
    assert_eq!(model.toggle_commits(1), Ok(()));
    assert!(sections(&model).branches[1].commits.is_empty());
    assert_eq!(model.toggle_commits(EXPECTED_BRANCH_ROWS), Err(StackRefusal::UnknownRow));
}

#[test]
fn rejected_candidates_are_listed_with_their_reason() {
    let mut panel = data(Vec::new());
    panel.listing.rejected = vec![StackDiscoveryRejection {
        branch_names: vec![FIRST_BRANCH.to_owned(), SECOND_BRANCH.to_owned()],
        reason: "ambiguous parent".to_owned(),
    }];
    let mut model = StackModel::default();
    model.open();
    model.set_data(panel);
    let sections = sections(&model);
    assert_eq!(sections.rejected.len(), 1);
    assert!(sections.rejected[0].label.contains(SECOND_BRANCH));
    assert_eq!(sections.rejected[0].detail, "ambiguous parent");
}

#[test]
fn lane_rails_fork_a_second_lane_for_sibling_branches() {
    let mut panel = data(Vec::new());
    let mut forked = stack();
    forked.nodes.push(node(THIRD_BRANCH));
    forked.edges = vec![edge(SECOND_BRANCH, FIRST_BRANCH), edge(THIRD_BRANCH, FIRST_BRANCH)];
    panel.selected = Some(forked);
    panel.summaries.push(summary(THIRD_BRANCH, false));
    let mut model = StackModel::default();
    model.open();
    model.set_data(panel);
    let rows = sections(&model).branches;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].label, FIRST_BRANCH);
    assert_eq!(rows[0].rail.node_lane, 0);
    assert!(rows.iter().all(|row| !row.rail.segments.is_empty()));
    assert!(rows.iter().any(|row| row.rail.node_lane == BRANCH_LANE));
    assert!(rows[0].rail.segments.iter().any(|segment| segment.from_lane != segment.to_lane));
}

#[test]
fn stack_rails_name_their_own_display_row_for_both_ends() {
    let mut panel = data(Vec::new());
    let mut forked = stack();
    forked.nodes.push(node(THIRD_BRANCH));
    forked.edges = vec![edge(SECOND_BRANCH, FIRST_BRANCH), edge(THIRD_BRANCH, FIRST_BRANCH)];
    panel.selected = Some(forked);
    panel.summaries.push(summary(THIRD_BRANCH, false));
    let mut model = StackModel::default();
    model.open();
    model.set_data(panel);
    let rows = sections(&model).branches;
    let segments: Vec<(usize, &workspace_runtime::graph_rows::RailSegment)> = rows
        .iter()
        .enumerate()
        .flat_map(|(row, entry)| entry.rail.segments.iter().map(move |segment| (row, segment)))
        .collect();
    assert!(segments.len() >= rows.len());
    assert!(segments.iter().all(|(row, segment)| {
        segment.child_row == *row
            && segment.parent_row == *row
            && segment.parent_lane == segment.to_lane
    }));
}
