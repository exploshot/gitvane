pub mod common;
mod stack_acceptance_fixtures;
pub mod stack_interop_support;

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};

use common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF};
use git2::WorktreeAddOptions;
use git_engine::{
    apply_restack, confirm_foreign_stack_import, decide_submission_lease, detect_foreign_stack,
    evaluate_join_merge_gate, plan_stack_submission, preview_foreign_stack_import, preview_restack,
    reconcile_stack, validate_stack, PushDecision, StackOperationJournal, StackProviderSyncPlan,
    StackResolutionKey, StackRestackContext, STACK_RESTACK_MAX_REPLAY_COMMITS,
};
use rusqlite::Connection;
use shared_errors::{Error, StackRejection};
use shared_types::{
    ForeignStackTool, ObservedBranchTip, StackNodeOutcome, StackOperation, StackOperationId,
    StackOperationState, StackProviderProjection, StackStepState, StackSubmissionAction,
    StackSubmissionObservedTip, StackSubmissionRemoteTip,
};
use stack_acceptance_fixtures::{
    install_gh_capture, install_gitbutler_capture, install_graphite_capture, GraphFixture, Shape,
    A, B, C, D, NOW_UNIX_MS,
};
use stack_interop_support::{
    assert_files_unchanged, file_states, git_dir, main_tip, ref_snapshot, repo_path, request,
    stack_rejection,
};

const OPERATION_ID: &str = "acceptance-restack";
const REMOTE: &str = "origin";
const TOOL_COUNT: usize = 3;

type MatrixCase = (&'static str, fn());

fn matrix() -> Vec<MatrixCase> {
    vec![
        ("linear_three_previews_all_affected_refs", linear_three_previews_all_affected_refs),
        ("fan_out_previews_both_children", fan_out_previews_both_children),
        ("diamond_join_orders_both_parents", diamond_join_orders_both_parents),
        ("cycle_is_rejected_before_mutation", cycle_is_rejected_before_mutation),
        ("changed_base_marks_affected_layers", changed_base_marks_affected_layers),
        ("conflicting_middle_layer_blocks_descendant", conflicting_middle_layer_blocks_descendant),
        ("squash_merged_bottom_retains_descendants", squash_merged_bottom_retains_descendants),
        ("rebase_merged_bottom_retains_descendants", rebase_merged_bottom_retains_descendants),
        ("doc_revert_keeps_unrelated_layer", doc_revert_keeps_unrelated_layer),
        ("dirty_checked_out_node_refuses_apply", dirty_checked_out_node_refuses_apply),
        ("stale_remote_tip_refuses_lease", stale_remote_tip_refuses_lease),
        (
            "partial_submission_resumes_remaining_layers",
            partial_submission_resumes_remaining_layers,
        ),
        ("crash_mid_apply_keeps_recovery_refs", crash_mid_apply_keeps_recovery_refs),
        ("join_gate_closes_until_secondary_is_merged", join_gate_closes_until_secondary_is_merged),
        (
            "gh_stack_capture_imports_without_foreign_writes",
            gh_stack_capture_imports_without_foreign_writes,
        ),
        (
            "graphite_capture_imports_without_foreign_writes",
            graphite_capture_imports_without_foreign_writes,
        ),
        (
            "gitbutler_capture_imports_without_foreign_writes",
            gitbutler_capture_imports_without_foreign_writes,
        ),
        ("unknown_import_versions_refuse_all_tools", unknown_import_versions_refuse_all_tools),
        ("busy_foreign_tools_refuse_all_imports", busy_foreign_tools_refuse_all_imports),
    ]
}

#[test]
fn acceptance_matrix_is_populated_unique_and_covers_every_import_tool() {
    let cases = matrix();
    assert!(!cases.is_empty(), "the matrix must fail if registration is empty");
    let names: BTreeSet<&str> = cases.iter().map(|(name, _)| *name).collect();
    assert_eq!(names.len(), cases.len());
    for tool in [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler]
    {
        let label = match tool {
            ForeignStackTool::GhStack => "gh_stack",
            ForeignStackTool::Graphite => "graphite",
            ForeignStackTool::GitButler => "gitbutler",
        };
        assert!(names.iter().any(|name| name.starts_with(label)), "{label}");
    }
    assert!(cases.len() > TOOL_COUNT);
}

fn preview(fixture: &GraphFixture) -> shared_types::StackPreview {
    preview_restack(fixture.path(), &fixture.validated(), STACK_RESTACK_MAX_REPLAY_COMMITS).unwrap()
}

fn assert_affected_refs_unchanged(fixture: &GraphFixture, expected: usize) {
    let refs = ref_snapshot(fixture.repo());
    let preview = preview(fixture);
    assert_eq!(preview.affected_refs.len(), expected);
    assert_eq!(ref_snapshot(fixture.repo()), refs);
}

#[test]
fn linear_three_previews_all_affected_refs() {
    let fixture = GraphFixture::new("accept-linear", Shape::Linear);
    let validated = fixture.validated();
    let ordered: Vec<&str> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect();
    assert_eq!(ordered, [A, B, C]);
    fixture.advance_trunk();
    assert_affected_refs_unchanged(&fixture, ordered.len());
}

#[test]
fn fan_out_previews_both_children() {
    let fixture = GraphFixture::new("accept-fan", Shape::FanOut);
    let validated = fixture.validated();
    let order: Vec<&str> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect();
    assert_eq!(order.len(), fixture.stack.nodes.len());
    assert_eq!(order[0], A);
    assert!(order[1..].contains(&B));
    assert!(order[1..].contains(&C));
    fixture.advance_trunk();
    assert_affected_refs_unchanged(&fixture, order.len());
}

#[test]
fn diamond_join_orders_both_parents() {
    let fixture = GraphFixture::new("accept-diamond", Shape::Diamond);
    let validated = fixture.validated();
    let order: Vec<&str> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect();
    assert_eq!(order.len(), fixture.stack.nodes.len());
    assert_eq!(order[0], A);
    assert_eq!(order[order.len() - 1], D);
    assert!(order[1..order.len() - 1].contains(&B));
    assert!(order[1..order.len() - 1].contains(&C));
    assert_eq!(fixture.stack.edges.iter().filter(|edge| edge.child_branch == D).count(), 2);
}

#[test]
fn cycle_is_rejected_before_mutation() {
    let mut fixture = GraphFixture::new("accept-cycle", Shape::Linear);
    let refs = ref_snapshot(fixture.repo());
    fixture.stack.edges.iter_mut().find(|edge| edge.child_branch == A).unwrap().parent_branch =
        C.to_string();
    let repository =
        git_engine::StackRepository::open(fixture.path(), git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let error = validate_stack(&fixture.stack, &repository).unwrap_err();
    assert!(matches!(stack_rejection(error), StackRejection::CycleDetected { .. }));
    assert_eq!(ref_snapshot(fixture.repo()), refs);
}

#[test]
fn changed_base_marks_affected_layers() {
    let fixture = GraphFixture::new("accept-base", Shape::Linear);
    let validated = fixture.validated();
    let advanced = fixture.advance_trunk();
    let mut observed: Vec<ObservedBranchTip> = fixture
        .stack
        .nodes
        .iter()
        .map(|node| ObservedBranchTip {
            branch_name: node.branch_name.clone(),
            current_tip_oid: node.tip_oid.clone(),
        })
        .collect();
    observed.push(ObservedBranchTip {
        branch_name: MAIN_BRANCH.to_string(),
        current_tip_oid: advanced.to_string(),
    });
    let repository =
        git_engine::StackRepository::open(fixture.path(), git_engine::STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let outcomes = reconcile_stack(&validated, &observed, &repository).unwrap();
    assert_eq!(outcomes.len(), fixture.stack.nodes.len());
    assert!(matches!(outcomes[0].outcome, StackNodeOutcome::ParentMoved { .. }));
    assert_affected_refs_unchanged(&fixture, validated.ordered_nodes().len());
}

#[test]
fn conflicting_middle_layer_blocks_descendant() {
    let fixture = GraphFixture::new("accept-middle-conflict", Shape::Linear);
    let main = main_tip(fixture.repo());
    let trunk = stack_acceptance_fixtures::commit_file(
        fixture.repo(),
        main,
        "stack-b.txt",
        "trunk version",
        "trunk edits middle layer",
    );
    fixture.repo().reference(MAIN_REF, trunk, true, "middle conflict acceptance").unwrap();
    let refs = ref_snapshot(fixture.repo());
    let preview = preview(&fixture);
    assert_eq!(preview.nodes.len(), fixture.stack.nodes.len());
    let middle = preview.nodes.iter().find(|node| node.branch_name == B).unwrap();
    assert_eq!(middle.verdict, shared_types::StackNodePreviewVerdict::NeedsResolution);
    let descendant = preview.nodes.iter().find(|node| node.branch_name == C).unwrap();
    assert_eq!(
        descendant.verdict,
        shared_types::StackNodePreviewVerdict::BlockedByUpstreamConflict
    );
    assert_eq!(ref_snapshot(fixture.repo()), refs);
}

#[test]
fn squash_merged_bottom_retains_descendants() {
    let fixture = GraphFixture::new("accept-squash", Shape::Linear);
    let original = fixture.tip(C);
    let a = fixture.tip(A);
    let main = main_tip(fixture.repo());
    let squash = stack_acceptance_fixtures::commit_tree(fixture.repo(), main, a, "squash stack/a");
    fixture.repo().reference(MAIN_REF, squash, true, "squash acceptance").unwrap();
    let detector = git_engine::StackMergeDetector::open(
        fixture.path(),
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )
    .unwrap();
    let result = detector
        .detect(
            &a.to_string(),
            &main.to_string(),
            &squash.to_string(),
            shared_types::StackMergeProviderHint::Squash,
        )
        .unwrap();
    assert!(matches!(
        result,
        shared_types::StackMergeDetection::Merged {
            merge_kind: shared_types::StackMergeKind::Squash,
            ..
        }
    ));
    assert_eq!(fixture.tip(C), original);
}

#[test]
fn rebase_merged_bottom_retains_descendants() {
    let fixture = GraphFixture::new("accept-rebase", Shape::Linear);
    let original = fixture.tip(C);
    let a = fixture.tip(A);
    let main = main_tip(fixture.repo());
    let trunk = stack_interop_support::commit_on(fixture.repo(), &[main], "trunk-unrelated");
    let first = stack_interop_support::commit_on(fixture.repo(), &[trunk], A);
    let rewritten = stack_interop_support::commit_on(fixture.repo(), &[first], "stack/a-followup");
    fixture.repo().reference(MAIN_REF, rewritten, true, "rebase acceptance").unwrap();
    let detector = git_engine::StackMergeDetector::open(
        fixture.path(),
        git_engine::STACK_MERGE_DETECTION_MAX_COMMITS,
    )
    .unwrap();
    let result = detector
        .detect(
            &a.to_string(),
            &main.to_string(),
            &rewritten.to_string(),
            shared_types::StackMergeProviderHint::Rebase,
        )
        .unwrap();
    assert!(matches!(
        result,
        shared_types::StackMergeDetection::Merged {
            merge_kind: shared_types::StackMergeKind::Rebase,
            ..
        }
    ));
    assert_eq!(fixture.tip(C), original);
}

#[test]
fn doc_revert_keeps_unrelated_layer() {
    let fixture = GraphFixture::new("accept-doc-revert", Shape::Linear);
    let original = fixture.tip(C);
    let main = main_tip(fixture.repo());
    let docs = stack_interop_support::commit_on(fixture.repo(), &[main], "docs-edit");
    let revert = stack_acceptance_fixtures::commit_tree(fixture.repo(), docs, main, "docs-revert");
    let original_tree = fixture.repo().find_commit(main).unwrap().tree_id();
    assert_ne!(fixture.repo().find_commit(docs).unwrap().tree_id(), original_tree);
    assert_eq!(fixture.repo().find_commit(revert).unwrap().tree_id(), original_tree);
    fixture.repo().reference(MAIN_REF, revert, true, "doc revert acceptance").unwrap();
    let refs = ref_snapshot(fixture.repo());
    let preview = preview(&fixture);
    assert_eq!(preview.nodes.len(), fixture.stack.nodes.len());
    assert_eq!(fixture.tip(C), original);
    assert_eq!(ref_snapshot(fixture.repo()), refs);
}

fn context<'a>(fixture: &'a GraphFixture) -> StackRestackContext<'a> {
    StackRestackContext {
        repo_path: fixture.path(),
        worktree_root: fixture.git.root(),
        now_unix_ms: NOW_UNIX_MS,
        synthetic_anchor_max_commits: STACK_RESTACK_MAX_REPLAY_COMMITS,
    }
}

#[derive(Default)]
struct MatrixJournal {
    operation: Option<StackOperation>,
    crash_on_completion: bool,
}

impl StackOperationJournal for MatrixJournal {
    fn commit_dropped_entities(&mut self, _: &shared_types::StackOperationId) -> Result<(), Error> {
        Ok(())
    }

    fn record_dropped_entities(
        &mut self,
        _: &shared_types::StackId,
        _: &shared_types::StackOperationId,
        _: i64,
        _: &[git_engine::RestackDroppedEntity],
    ) -> Result<(), Error> {
        Ok(())
    }

    fn delete_dropped_entities(
        &mut self,
        _: &shared_types::StackOperationId,
        _: Option<&str>,
    ) -> Result<(), Error> {
        Ok(())
    }

    fn load_resolution(&self, _: &StackResolutionKey) -> Result<Option<String>, Error> {
        Ok(None)
    }

    fn record_resolution(&mut self, _: &StackResolutionKey, _: String) -> Result<(), Error> {
        Ok(())
    }

    fn begin(&mut self, operation: &StackOperation) -> Result<(), Error> {
        self.operation = Some(operation.clone());
        Ok(())
    }

    fn append_steps(
        &mut self,
        _: &StackOperationId,
        steps: &[shared_types::StackOperationStep],
        _: i64,
    ) -> Result<(), Error> {
        self.operation.as_mut().unwrap().steps.extend_from_slice(steps);
        Ok(())
    }

    fn set_step_state(
        &mut self,
        _: &StackOperationId,
        ordinal: u32,
        state: StackStepState,
        _: i64,
    ) -> Result<(), Error> {
        self.operation.as_mut().unwrap().steps[ordinal as usize].state = state;
        Ok(())
    }

    fn transition(
        &mut self,
        _: &StackOperationId,
        state: &StackOperationState,
        _: i64,
    ) -> Result<(), Error> {
        if *state == StackOperationState::Completed && self.crash_on_completion {
            self.crash_on_completion = false;
            panic!("simulated completion crash");
        }
        self.operation.as_mut().unwrap().state = state.clone();
        Ok(())
    }
}

#[test]
fn dirty_checked_out_node_refuses_apply() {
    let fixture = GraphFixture::new("accept-dirty", Shape::Linear);
    let validated = fixture.validated();
    fixture.advance_trunk();
    let preview = preview(&fixture);
    let worktree_path = fixture.git.root().join("dirty-linked");
    let branch = fixture.repo().find_branch(A, git2::BranchType::Local).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    fixture.repo().worktree("dirty-linked", &worktree_path, Some(&options)).unwrap();
    std::fs::write(worktree_path.join("untracked.txt"), b"dirty").unwrap();
    let refs = ref_snapshot(fixture.repo());
    let error = apply_restack(
        context(&fixture),
        &StackOperationId::new(OPERATION_ID.to_string()),
        &validated,
        &preview,
        &(),
        &mut MatrixJournal::default(),
    )
    .unwrap_err();
    assert!(matches!(stack_rejection(error), StackRejection::CheckedOutBranchDirty { .. }));
    assert_eq!(ref_snapshot(fixture.repo()), refs);
}

fn submission(
    fixture: &GraphFixture,
    remote_tips: Vec<StackSubmissionObservedTip>,
) -> shared_types::StackSubmissionPreview {
    let validated = fixture.validated();
    let projection = StackProviderProjection {
        stack_id: fixture.stack.id.clone(),
        native_chains: Vec::new(),
        base_chains: Vec::new(),
        change_request_bases: Vec::new(),
        unprojected_edges: Vec::new(),
        rejected_overrides: Vec::new(),
    };
    let sync = StackProviderSyncPlan {
        steps: Vec::new(),
        native_fallbacks: Vec::new(),
        rejections: Vec::new(),
    };
    plan_stack_submission(&validated, &projection, &sync, REMOTE, &remote_tips).unwrap()
}

fn absent_tips(fixture: &GraphFixture) -> Vec<StackSubmissionObservedTip> {
    fixture
        .stack
        .nodes
        .iter()
        .map(|node| StackSubmissionObservedTip {
            branch_name: node.branch_name.clone(),
            tip: StackSubmissionRemoteTip::Absent,
        })
        .collect()
}

#[test]
fn stale_remote_tip_refuses_lease() {
    let fixture = GraphFixture::new("accept-stale-remote", Shape::Linear);
    let preview = submission(&fixture, absent_tips(&fixture));
    assert_eq!(preview.planned_actions.len(), fixture.stack.nodes.len());
    let local = fixture.tip(B);
    let changed = fixture.tip(A);
    assert_eq!(decide_submission_lease(local, None, Some(changed)), PushDecision::LeaseMismatch);
}

#[test]
fn partial_submission_resumes_remaining_layers() {
    let fixture = GraphFixture::new("accept-partial", Shape::Linear);
    let initial = submission(&fixture, absent_tips(&fixture));
    assert_eq!(initial.planned_actions.len(), fixture.stack.nodes.len());
    let mut observed = absent_tips(&fixture);
    observed.iter_mut().find(|entry| entry.branch_name == A).unwrap().tip =
        StackSubmissionRemoteTip::AtOid { oid: fixture.tip(A).to_string() };
    let resumed = submission(&fixture, observed);
    assert_eq!(resumed.planned_actions.len(), initial.planned_actions.len() - 1);
    assert!(!resumed.planned_actions.is_empty());
    assert!(resumed.planned_actions.iter().all(|action| {
        matches!(action, StackSubmissionAction::LeasePush { layer, .. } if layer.branch_name != A)
    }));
}

#[test]
fn crash_mid_apply_keeps_recovery_refs() {
    let fixture = GraphFixture::new("accept-crash", Shape::Linear);
    let validated = fixture.validated();
    fixture.advance_trunk();
    let preview = preview(&fixture);
    let mut journal = MatrixJournal { crash_on_completion: true, ..MatrixJournal::default() };
    let crash = catch_unwind(AssertUnwindSafe(|| {
        apply_restack(
            context(&fixture),
            &StackOperationId::new(OPERATION_ID.to_string()),
            &validated,
            &preview,
            &(),
            &mut journal,
        )
    }));
    assert!(crash.is_err());
    assert_eq!(journal.operation.as_ref().unwrap().state, StackOperationState::Running);
    let restore_refs: Vec<_> = fixture
        .repo()
        .references()
        .unwrap()
        .map(|reference| reference.unwrap())
        .map(|reference| reference.name().unwrap().to_string())
        .filter(|name| name.starts_with("refs/ngg/stack-restore/"))
        .collect();
    assert!(!restore_refs.is_empty());
}

#[test]
fn join_gate_closes_until_secondary_is_merged() {
    let fixture = GraphFixture::new("accept-join-gate", Shape::Diamond);
    let validated = fixture.validated();
    let error = evaluate_join_merge_gate(fixture.path(), &validated, D).unwrap_err();
    assert!(matches!(stack_rejection(error), StackRejection::JoinMergeGateClosed { .. }));
    let main = main_tip(fixture.repo());
    let merged = stack_acceptance_fixtures::merge_commit(fixture.repo(), main, fixture.tip(C));
    fixture.repo().reference(MAIN_REF, merged, true, "open join gate").unwrap();
    evaluate_join_merge_gate(fixture.path(), &validated, D).unwrap();
}

fn captured(tool: ForeignStackTool) -> BareRemoteFixture {
    let fixture = BareRemoteFixture::new(match tool {
        ForeignStackTool::GhStack => "accept-gh-import",
        ForeignStackTool::Graphite => "accept-graphite-import",
        ForeignStackTool::GitButler => "accept-butler-import",
    });
    match tool {
        ForeignStackTool::GhStack => {
            install_gh_capture(&fixture);
        }
        ForeignStackTool::Graphite => {
            install_graphite_capture(&fixture);
        }
        ForeignStackTool::GitButler => {
            install_gitbutler_capture(&fixture);
        }
    }
    fixture
}

fn assert_capture_import(tool: ForeignStackTool) {
    let fixture = captured(tool);
    let metadata = match tool {
        ForeignStackTool::GhStack => vec![git_dir(&fixture).join("gh-stack")],
        ForeignStackTool::Graphite => vec![
            git_dir(&fixture).join(".graphite_metadata.db"),
            git_dir(&fixture).join(".graphite_repo_config"),
            git_dir(&fixture).join(".graphite_pr_info"),
        ],
        ForeignStackTool::GitButler => {
            vec![git_dir(&fixture).join("gitbutler/but.sqlite"), git_dir(&fixture).join("config")]
        }
    };
    let files = file_states(&metadata);
    let refs = ref_snapshot(&fixture.local);
    assert!(!refs.is_empty());
    assert!(detect_foreign_stack(repo_path(&fixture), tool).unwrap().is_some());
    let import = request(&fixture, tool);
    let preview = preview_foreign_stack_import(&import, &[], NOW_UNIX_MS).unwrap();
    assert!(!preview.stacks.is_empty());
    let plan = confirm_foreign_stack_import(&import, &[], &preview, &[], NOW_UNIX_MS + 1).unwrap();
    assert_eq!(plan.imported_stacks.len(), preview.stacks.len());
    assert_eq!(plan.record.snapshot, preview.snapshot);
    assert_files_unchanged(&files);
    assert_eq!(ref_snapshot(&fixture.local), refs);
}

#[test]
fn gh_stack_capture_imports_without_foreign_writes() {
    assert_capture_import(ForeignStackTool::GhStack);
}

#[test]
fn graphite_capture_imports_without_foreign_writes() {
    assert_capture_import(ForeignStackTool::Graphite);
}

#[test]
fn gitbutler_capture_imports_without_foreign_writes() {
    assert_capture_import(ForeignStackTool::GitButler);
}

#[test]
fn unknown_import_versions_refuse_all_tools() {
    let tools =
        [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler];
    assert_eq!(tools.len(), TOOL_COUNT);
    for tool in tools {
        let fixture = captured(tool);
        match tool {
            ForeignStackTool::GhStack => {
                let path = git_dir(&fixture).join("gh-stack");
                let mut document: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                document["schemaVersion"] = serde_json::json!(99);
                std::fs::write(path, serde_json::to_vec(&document).unwrap()).unwrap();
            }
            ForeignStackTool::Graphite => {
                let connection =
                    Connection::open(git_dir(&fixture).join(".graphite_metadata.db")).unwrap();
                connection
                    .execute("INSERT INTO kysely_migration VALUES ('future', 'future')", [])
                    .unwrap();
                connection.close().unwrap();
            }
            ForeignStackTool::GitButler => {
                let connection =
                    Connection::open(git_dir(&fixture).join("gitbutler/but.sqlite")).unwrap();
                connection.pragma_update(None, "user_version", 99).unwrap();
                connection.close().unwrap();
            }
        }
        let error = detect_foreign_stack(repo_path(&fixture), tool).unwrap_err();
        assert!(matches!(stack_rejection(error), StackRejection::ForeignSchemaUnsupported { .. }));
    }
}

#[test]
fn busy_foreign_tools_refuse_all_imports() {
    let tools =
        [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler];
    assert_eq!(tools.len(), TOOL_COUNT);
    for tool in tools {
        let fixture = captured(tool);
        let busy_path = match tool {
            ForeignStackTool::GhStack => git_dir(&fixture).join("gh-stack-rebase-state"),
            ForeignStackTool::Graphite => git_dir(&fixture).join(".graphite_metadata.db-journal"),
            ForeignStackTool::GitButler => git_dir(&fixture).join("gitbutler/but.sqlite-wal"),
        };
        std::fs::write(busy_path, b"busy").unwrap();
        let error = detect_foreign_stack(repo_path(&fixture), tool).unwrap_err();
        assert!(matches!(stack_rejection(error), StackRejection::ForeignToolBusy { .. }));
    }
}
