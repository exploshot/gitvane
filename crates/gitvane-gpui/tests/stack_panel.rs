use gitvane_core::stack_panel::StackPanelData;
use std::rc::Rc;

use gitvane_gpui::atoms::BadgeTone;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    STACK_APPLY_ID, STACK_CREATE_ID, STACK_DISCARD_ID, STACK_FORM_SELECTOR, STACK_FORM_SUBMIT_ID,
    STACK_NOTICE_SELECTOR, STACK_PREVIEW_ID, STACK_RENAME_ID, stack_chip_id, stack_preview_id,
    stack_restore_id, stack_row_id,
};
use gitvane_gpui::model::{
    StackAction, StackBody, StackChip, StackField, StackForm, StackModel, StackPlan, StackRefusal,
    StackSections,
};
use gitvane_gpui::organisms::{StackHandler, stack_panel};
use gpui::prelude::*;
use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, px};
use shared_types::{
    PrQueryState, PrReviewDecision, Stack, StackBranchCommit, StackBranchPullRequest,
    StackBranchSummary, StackDiscoveryRejection, StackDiscoveryState, StackEdge, StackId,
    StackListing, StackNode, StackNodeOutcome, StackNodePreview, StackNodePreviewVerdict,
    StackOperation, StackOperationId, StackOperationKind, StackOperationState, StackPause,
    StackPauseReason, StackPreview, StackProvenance, StackReconciliation, StackRestorePoint,
    StackRestorePointBranch, StackRestorePointRefusal, StackRestorePointStatus,
};

mod support;

const HOST_WIDTH_PX: f32 = 900.0;
const STACK_ID: &str = "stack-1";
const OPERATION_ID: &str = "operation-1";
const TRUNK: &str = "main";
const FIRST_BRANCH: &str = "feature-a";
const SECOND_BRANCH: &str = "feature-b";
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const EXPECTED_BRANCH_ROWS: usize = 2;
const EXPECTED_PAUSED_ACTIONS: usize = 3;
const WRITTEN_AT_UNIX_MS: i64 = 1_781_524_800_000;
const WRITTEN_YEAR_MONTH: &str = "/2026";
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
    assert_eq!(
        other.chips,
        vec![StackChip {
            label: copy::STACK_OUTCOME_CONFLICTED.to_owned(),
            tone: BadgeTone::Danger
        }]
    );
    assert_eq!(current.chips[0].label, copy::STACK_OUTCOME_UNKNOWN);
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
    assert_eq!(model.body(), StackBody::Empty);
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

struct Host {
    body: StackBody,
    form: StackForm,
    can_rename: bool,
}

impl Render for Host {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let handler: StackHandler = Rc::new(|_, _| {});
        let inputs =
            self.form.fields().iter().map(|field| div().id(("field", *field as usize))).collect();
        div().w(px(HOST_WIDTH_PX)).child(stack_panel(
            &self.body,
            self.form,
            self.can_rename,
            inputs,
            None,
            &handler,
        ))
    }
}

fn mounted(body: StackBody) -> (TestAppContext, Host) {
    (TestAppContext::single(), Host { body, form: StackForm::Closed, can_rename: false })
}

#[test]
fn empty_state_names_the_missing_stacks_and_lists_no_cards() {
    let mut empty = data(Vec::new());
    empty.listing.stacks.clear();
    empty.selected = None;
    empty.restore_points.clear();
    let mut model = StackModel::default();
    model.set_data(empty);
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, STACK_NOTICE_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, stack_row_id(0)).is_none());
}

#[test]
fn one_stack_is_a_selected_card_in_the_rail() {
    let model = model(Vec::new());
    let sections = sections(&model);
    assert_eq!(sections.stacks.len(), 1);
    let card = &sections.stacks[0];
    assert_eq!(card.name, STACK_NAME);
    assert_eq!(card.trunk, format!("{} {TRUNK}", copy::STACK_TRUNK));
    assert_eq!(card.branches, copy::stack_branch_count(EXPECTED_BRANCH_ROWS));
    assert!(card.selected);
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, stack_row_id(0)).is_some());
    assert!(support::bounds(window, stack_row_id(1)).is_none());
}

#[test]
fn a_second_stack_offers_selection_and_the_first_stays_selected() {
    let mut two = data(Vec::new());
    let mut other = stack();
    other.id = StackId::new("stack-2".to_owned());
    other.display_name = None;
    two.listing.stacks.push(other);
    let mut model = StackModel::default();
    model.set_data(two);
    let sections = sections(&model);
    assert_eq!(sections.stacks.len(), 2);
    assert!(sections.stacks[0].selected);
    assert!(!sections.stacks[1].selected);
    assert_eq!(sections.stacks[1].name, copy::STACK_UNNAMED);
    assert_eq!(sections.stacks[1].action, StackAction::Select(1));
    assert_eq!(model.selection_for(1), Ok("stack-2".to_owned()));
}

fn with_pull_request(request: StackBranchPullRequest) -> StackModel {
    let mut with = data(Vec::new());
    with.summaries[0].pull_request = Some(request);
    let mut model = StackModel::default();
    model.set_data(with);
    model
}

#[test]
fn per_branch_pull_request_state_becomes_toned_chips() {
    let model = with_pull_request(StackBranchPullRequest {
        state: PrQueryState::Open,
        ci_status: Some("passing".to_owned()),
        review_decision: Some(PrReviewDecision::ChangesRequested),
        stale: true,
    });
    let sections = sections(&model);
    let chips = &sections.branches[0].chips;
    assert_eq!(
        chips,
        &vec![
            StackChip { label: copy::STACK_OUTCOME_UNKNOWN.to_owned(), tone: BadgeTone::Neutral },
            StackChip { label: copy::STACK_PR_OPEN.to_owned(), tone: BadgeTone::Success },
            StackChip { label: copy::STACK_REVIEW_CHANGES.to_owned(), tone: BadgeTone::Danger },
            StackChip { label: "passing".to_owned(), tone: BadgeTone::Neutral },
            StackChip { label: copy::STACK_PR_STALE.to_owned(), tone: BadgeTone::Warning },
        ]
    );
    assert!(!sections.branches[0].detail.contains(copy::STACK_PR_OPEN));
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    let mut found = 0;
    for position in 0..chips.len() {
        assert!(support::bounds(window, stack_chip_id(0, position)).is_some());
        found += 1;
    }
    assert_eq!(found, chips.len());
    assert!(found >= 2);
    assert!(support::bounds(window, stack_chip_id(0, chips.len())).is_none());
}

fn with_restore_points(points: Vec<StackRestorePoint>) -> StackModel {
    let mut with = data(Vec::new());
    with.restore_points = points;
    let mut model = StackModel::default();
    model.set_data(with);
    model
}

fn restore_point(
    stack_id: Option<&str>,
    branches: &[&str],
    status: StackRestorePointStatus,
) -> StackRestorePoint {
    StackRestorePoint {
        operation_id: StackOperationId::new(OPERATION_ID.to_owned()),
        stack_id: stack_id.map(|id| StackId::new(id.to_owned())),
        branches: branches
            .iter()
            .map(|name| StackRestorePointBranch {
                branch_name: (*name).to_owned(),
                target_oid: OID.to_owned(),
            })
            .collect(),
        written_at_unix_ms: Some(WRITTEN_AT_UNIX_MS),
        status,
    }
}

#[test]
fn a_restore_point_resolves_to_its_stack_name_count_and_time() {
    let model = with_restore_points(vec![restore_point(
        Some(STACK_ID),
        &[FIRST_BRANCH, SECOND_BRANCH],
        StackRestorePointStatus::Restorable,
    )]);
    let sections = sections(&model);
    assert_eq!(sections.restore_points.len(), 1);
    let entry = &sections.restore_points[0];
    assert_eq!(entry.label, copy::stack_restore_label(STACK_NAME));
    assert!(!entry.label.contains(OPERATION_ID));
    assert!(entry.detail.contains(&copy::stack_branch_count(2)));
    assert!(entry.detail.contains(WRITTEN_YEAR_MONTH));
    assert_eq!(entry.actions, vec![(StackAction::Restore(0), copy::STACK_ACTION_RESTORE)]);
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, stack_restore_id(0)).is_some());
}

#[test]
fn a_refused_restore_point_names_its_reason_and_offers_no_undo() {
    let model = with_restore_points(vec![
        restore_point(
            None,
            &[FIRST_BRANCH],
            StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::TipDiverged },
        ),
        restore_point(
            None,
            &[],
            StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged },
        ),
    ]);
    let sections = sections(&model);
    assert_eq!(sections.restore_points.len(), 2);
    let [diverged, changed] = sections.restore_points.as_slice() else {
        panic!("two restore points expected");
    };
    assert_eq!(
        diverged.label,
        copy::stack_restore_label(&copy::stack_restore_missing_stack(FIRST_BRANCH))
    );
    assert!(diverged.detail.contains(copy::STACK_REFUSED_TIP_DIVERGED));
    assert!(diverged.actions.is_empty());
    assert_eq!(changed.label, copy::stack_restore_label(copy::STACK_RESTORE_UNKNOWN_STACK));
    assert!(changed.detail.contains(copy::STACK_REFUSED_STACK_CHANGED));
}

#[test]
fn restore_confirmation_names_the_stack_not_the_raw_id() {
    let mut model = with_restore_points(vec![restore_point(
        Some(STACK_ID),
        &[FIRST_BRANCH],
        StackRestorePointStatus::Restorable,
    )]);
    assert_eq!(model.request_restore(0), Ok(()));
    let text = model.confirmation();
    assert_eq!(text.map(|text| text.subject), Some(copy::stack_restore_label(STACK_NAME)));
    assert_eq!(model.confirm(), Some(StackPlan::Restore(OPERATION_ID.to_owned())));
}

#[test]
fn the_form_is_closed_until_opened_and_prefills_the_name_on_rename() {
    let mut model = model(Vec::new());
    assert_eq!(model.form(), StackForm::Closed);
    assert!(model.can_rename());
    assert_eq!(model.open_rename(), Ok(()));
    assert_eq!(model.form(), StackForm::Rename);
    assert_eq!(model.draft(StackField::Name), STACK_NAME);
    assert_eq!(StackForm::Rename.fields(), &[StackField::Name]);
    assert_eq!(
        model
            .rename_plan()
            .map(|plan| matches!(plan, StackPlan::Rename(_, ref name) if name == STACK_NAME)),
        Ok(true)
    );
    model.close_form();
    assert_eq!(model.form(), StackForm::Closed);
    assert_eq!(model.draft(StackField::Name), "");
    model.open_create();
    assert_eq!(model.form().fields().len(), 3);
    assert_eq!(model.form().submit(), Some(StackAction::Create));
    assert_eq!(StackForm::Closed.submit(), None);
    assert!(StackForm::Closed.fields().is_empty());
}

#[test]
fn rename_is_refused_without_a_selected_stack() {
    let mut model = StackModel::default();
    assert!(!model.can_rename());
    assert!(model.open_rename().is_err());
    assert_eq!(model.form(), StackForm::Closed);
}

#[test]
fn the_form_mounts_only_when_open_and_the_header_offers_create_and_rename() {
    let model = model(Vec::new());
    for (form, expected_fields) in
        [(StackForm::Closed, 0), (StackForm::Create, 3), (StackForm::Rename, 1)]
    {
        let (mut cx, mut host) = mounted(model.body());
        host.form = form;
        host.can_rename = true;
        let (_, window) = cx.add_window_view(move |_, _| host);
        support::redraw(window);
        assert_eq!(
            support::bounds(window, STACK_FORM_SELECTOR.to_owned()).is_some(),
            expected_fields > 0
        );
        assert_eq!(
            support::bounds(window, STACK_FORM_SUBMIT_ID.to_owned()).is_some(),
            expected_fields > 0
        );
        assert!(support::bounds(window, STACK_CREATE_ID.to_owned()).is_some());
        assert!(support::bounds(window, STACK_RENAME_ID.to_owned()).is_some());
    }
}

#[test]
fn apply_and_discard_mount_only_once_a_restack_preview_exists() {
    let mut model = model(Vec::new());
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, STACK_PREVIEW_ID.to_owned()).is_some());
    assert!(support::bounds(window, STACK_APPLY_ID.to_owned()).is_none());
    assert!(support::bounds(window, STACK_DISCARD_ID.to_owned()).is_none());
    assert!(support::bounds(window, stack_preview_id(0)).is_none());

    model.set_preview(preview());
    let expected = sections(&model).preview.len();
    assert!(expected >= 1);
    let (mut cx, host) = mounted(model.body());
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    assert!(support::bounds(window, STACK_APPLY_ID.to_owned()).is_some());
    assert!(support::bounds(window, STACK_DISCARD_ID.to_owned()).is_some());
    for index in 0..expected {
        assert!(support::bounds(window, stack_preview_id(index)).is_some());
    }
}
