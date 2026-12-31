use gitvane_core::remote_stacks::RemoteStackReadout;
use gitvane_core::stack_commands::AdoptedRewrite;
use gitvane_core::stack_panel::StackPanelData;
use gitvane_gpui::copy;
use gitvane_gpui::model::{StackAction, StackBody, StackModel, StackPlan, StackSections};
use shared_types::StackBranchSummary;
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackDiscoveryState, StackEdge, StackId, StackListing, StackNode,
    StackNodePreview, StackNodePreviewVerdict, StackOperationKind, StackPreview, StackPreviewEdge,
    StackProvenance,
};
use workspace_runtime::graph_rows::RailLevel;

pub(crate) const TRUNK: &str = "main";

pub(crate) fn node(branch: &str) -> StackNode {
    StackNode {
        branch_name: branch.to_owned(),
        tip_oid: format!("{branch}-oid"),
        provider_binding: None,
    }
}

pub(crate) fn edge(child: &str, parent: &str) -> StackEdge {
    StackEdge {
        child_branch: child.to_owned(),
        parent_branch: parent.to_owned(),
        fork_oid: format!("{child}-fork"),
        primary: true,
    }
}

pub(crate) fn stack(nodes: Vec<StackNode>, edges: Vec<StackEdge>) -> Stack {
    Stack {
        id: StackId::new("stack".to_owned()),
        repository_identity: "repository".to_owned(),
        trunk_branch: TRUNK.to_owned(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes,
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn model(stack: Stack) -> StackModel {
    model_with(stack, Vec::new())
}

fn model_with(stack: Stack, summaries: Vec<StackBranchSummary>) -> StackModel {
    let mut model = StackModel::default();
    model.set_data(
        StackPanelData {
            listing: StackListing {
                stacks: vec![stack.clone()],
                candidates: Vec::new(),
                rejected: Vec::new(),
                discovery_state: StackDiscoveryState::Available,
            },
            operations: Vec::new(),
            recoverable_operations: Vec::new(),
            latest_operation: None,
            selected: Some(stack),
            summaries,
            reconciliations: Vec::new(),
            restore_points: Vec::new(),
            remote: RemoteStackReadout::default(),
        },
        0,
    );
    model
}

fn sections(stack: Stack) -> Box<StackSections> {
    match model(stack).body(0, &[], false, Some(TRUNK)) {
        StackBody::Sections(sections) => sections,
        other => panic!("expected sections, got {other:?}"),
    }
}

#[test]
fn straight_stack_lists_newest_first_down_to_an_unbroken_trunk_line() {
    let nodes = vec![node("feat-a"), node("feat-b"), node("feat-c")];
    let edges = vec![edge("feat-b", "feat-a"), edge("feat-c", "feat-b")];
    let sections = sections(stack(nodes, edges));

    let branches: Vec<&str> = sections.table.iter().map(|row| row.branch.as_str()).collect();
    assert_eq!(branches, ["feat-c", "feat-b", "feat-a"]);
    let numbers: Vec<&str> = sections.table.iter().map(|row| row.number.as_str()).collect();
    assert_eq!(numbers, ["3", "2", "1"]);
    assert!(sections.table.iter().all(|row| row.fold.is_none()), "a straight stack never forks");

    assert_eq!(sections.stacks[0].name, "feat-a", "an unnamed stack is called after its base");
    let trunk = sections.trunk.as_ref().expect("a trunk row");
    assert_eq!(trunk.branch, TRUNK);
    let base_rail = &sections.table.last().expect("the base row").rail;
    assert!(
        base_rail.segments.iter().any(|segment| segment.to == RailLevel::Bottom),
        "row 1 never descends toward the trunk row"
    );
    assert!(!trunk.rail.segments.is_empty(), "the trunk row never receives row 1's line");
}

#[test]
fn a_fork_only_shows_a_fold_arrow_at_the_branch_point() {
    let nodes = vec![node("feat-a"), node("feat-b1"), node("feat-b2")];
    let edges = vec![edge("feat-b1", "feat-a"), edge("feat-b2", "feat-a")];
    let sections = sections(stack(nodes, edges));

    assert_eq!(sections.table.len(), 3);
    let base = sections.table.last().expect("the base row");
    assert_eq!(base.branch, "feat-a");
    assert_eq!(base.number, "1");
    assert!(base.fold.is_some(), "the fork point keeps its fold arrow");
    assert!(
        sections.table[..2].iter().all(|row| row.fold.is_none()),
        "a leaf never shows a fold arrow"
    );
    let leaves: std::collections::BTreeSet<&str> =
        sections.table[..2].iter().map(|row| row.branch.as_str()).collect();
    assert_eq!(leaves, ["feat-b1", "feat-b2"].into_iter().collect());

    let trunk = sections.trunk.as_ref().expect("a trunk row");
    assert!(!trunk.rail.segments.is_empty(), "the trunk row never receives the base row's line");
}

#[test]
fn folding_a_fork_preserves_every_visible_layer_number() {
    let mut model = model(stack(
        vec![node("base"), node("fork"), node("left"), node("right"), node("other")],
        vec![
            edge("fork", "base"),
            edge("left", "fork"),
            edge("right", "fork"),
            edge("other", "base"),
        ],
    ));
    let StackBody::Sections(before) = model.body(0, &[], false, Some(TRUNK)) else {
        panic!("stack sections");
    };
    assert_eq!(before.table.len(), 5);
    model.toggle_lane(1).expect("fold the fork");
    let StackBody::Sections(after) = model.body(0, &[], false, Some(TRUNK)) else {
        panic!("folded sections");
    };
    assert_eq!(after.table.len(), before.table.len() - 2);
    for row in &after.table {
        let original = before
            .table
            .iter()
            .find(|original| original.branch == row.branch)
            .expect("visible layer in full stack");
        assert_eq!(row.number, original.number, "{}", row.branch);
    }
}

#[test]
fn a_restack_preview_counts_only_the_branch_that_stops_as_a_conflict() {
    let mut model = model(stack(
        vec![node("a"), node("b"), node("c")],
        vec![edge("a", TRUNK), edge("b", "a"), edge("c", "b")],
    ));
    model.set_preview(preview(&[
        ("a", StackNodePreviewVerdict::NeedsResolution),
        ("b", StackNodePreviewVerdict::BlockedByUpstreamConflict),
        ("c", StackNodePreviewVerdict::BlockedByUpstreamConflict),
    ]));
    let StackBody::Sections(sections) = model.body(0, &[], false, Some(TRUNK)) else {
        panic!("stack sections");
    };
    let bar = sections.preview_bar.expect("preview bar");
    assert_eq!(bar.result, "1 conflict, 2 branches wait for it");
    let cells: Vec<String> =
        sections.table.into_iter().filter_map(|row| Some(row.preview?.cell)).collect();
    assert_eq!(cells, ["Waits for a", "Waits for a", "Conflict"]);
}

fn preview(verdicts: &[(&str, StackNodePreviewVerdict)]) -> StackPreview {
    let nodes = verdicts
        .iter()
        .map(|(branch, verdict)| StackNodePreview {
            branch_name: (*branch).to_owned(),
            verdict: *verdict,
            merge_base_collapse: None,
            conflicted_paths: Vec::new(),
            more_conflicted_paths: 0,
        })
        .collect();
    let after_edges = verdicts
        .windows(2)
        .map(|pair| StackPreviewEdge {
            child_branch: pair[1].0.to_owned(),
            parent_branch: pair[0].0.to_owned(),
            primary: true,
            child_oid: None,
        })
        .collect();
    StackPreview {
        root_branch: None,
        stack_id: StackId::new("stack".to_owned()),
        operation_kind: StackOperationKind::Restack,
        affected_refs: Vec::new(),
        nodes,
        before_edges: Vec::new(),
        after_edges,
        leaving_branches: Vec::new(),
        signatures: Default::default(),
    }
}

#[test]
fn a_rewritten_tip_is_adopted_only_after_a_confirmation_naming_both_commits() {
    let stack = stack(vec![node("feat-a")], vec![edge("feat-a", TRUNK)]);
    let mut model = model_with(
        stack.clone(),
        vec![StackBranchSummary {
            branch_name: "feat-a".to_owned(),
            parent_branch: TRUNK.to_owned(),
            parent_tip_oid: None,
            tip_oid: Some("amended-oid".to_owned()),
            base_oid: None,
            ahead: 1,
            behind: 0,
            files_changed: 0,
            additions: 0,
            deletions: 0,
            checked_out: false,
            can_adopt_tip: false,
            commits: Vec::new(),
            commits_truncated: false,
            pull_request: None,
            unavailable: None,
        }],
    );
    let StackBody::Sections(sections) = model.body(0, &[], false, Some(TRUNK)) else {
        panic!("stack sections");
    };
    assert!(sections.branches.iter().any(|row| {
        row.actions
            .contains(&(StackAction::AdoptTip(0), copy::STACK_ACTION_ADOPT_REWRITTEN.as_str()))
    }));

    assert!(model.request_adopt_rewritten(None));
    let confirmation = model.confirmation().expect("a confirmation");
    assert_eq!(confirmation.subject, copy::stack_rewritten_line("feat-a", "feat-a-", "amended"));
    let rewrite = AdoptedRewrite {
        branch_name: "feat-a".to_owned(),
        confirmed_tip: Some("amended-oid".to_owned()),
    };
    assert_eq!(model.confirm(), Some(StackPlan::AdoptRewritten(Box::new(stack), vec![rewrite])));
}
