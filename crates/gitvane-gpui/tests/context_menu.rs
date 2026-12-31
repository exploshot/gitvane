use crate::support::branch;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    BranchContext, BranchWorktree, CommandKind, ContextAction, ContextCommand, ContextEffect,
    ContextMenu, ContextTarget, FolderDeletion, Inspection, Listing, OperationRefusal, PrimaryRef,
    RefView, RepositoryData, ReviewLookup, ReviewTarget, TipCommit, effect, items,
};
use gitvane_gpui::organisms::{ContextHandler, ContextHost, context_menu};
use gitvane_gpui::runtime::RepositoryRuntime;
use gpui::prelude::*;
use gpui::{Context, KeyUpEvent, Keystroke, TestAppContext, Window, div, point, px};
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_types::{
    BranchRef, ContextTargetState, RebaseAvailability, RefKind, ResetMode, StashEntry, Worktree,
};
use tokio::runtime::Runtime;
use workspace_runtime::mutations::MutationOperation;

const HEAD_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const FEATURE_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";
const EXPECTED_REMOTE_ITEMS: usize = 24;
const MERGE_PARENTS: usize = 2;
const SINGLE_PARENT: usize = 1;
const NO_PARENTS: usize = 0;

fn remote_branch() -> BranchRef {
    BranchRef {
        name: "origin/main".to_owned(),
        full_name: "refs/remotes/origin/main".to_owned(),
        kind: RefKind::RemoteBranch,
        remote_name: Some("origin".to_owned()),
        target_sha: HEAD_OID.to_owned(),
        is_head: false,
        upstream: None,
        upstream_gone: None,
        ahead: 0,
        behind: 0,
    }
}

fn stash() -> StashEntry {
    StashEntry {
        index: 0,
        message: "work".to_owned(),
        oid: HEAD_OID.to_owned(),
        parent_oid: HEAD_OID.to_owned(),
        untracked_parent_oid: None,
        branch_name: None,
        created_at: None,
    }
}

fn data() -> RepositoryData {
    RepositoryData {
        branches: vec![
            branch("main", true, HEAD_OID),
            branch("feature", false, FEATURE_OID),
            remote_branch(),
        ],
        tags: Listing::Listed(vec!["v1".to_owned()]),
        stashes: vec![stash()],
        ..crate::support::repository_data(Vec::new())
    }
}

fn feature() -> ContextTarget {
    ContextTarget::Branch(
        branch("feature", false, FEATURE_OID),
        BranchContext {
            rebase: Inspection::Ready(RebaseAvailability::Available),
            upstream: Some(remote_branch()),
            ..tipped_context()
        },
    )
}

fn tipped_context() -> BranchContext {
    let context = BranchContext::inspecting(None, RefView::default());
    BranchContext {
        tip: Some(TipCommit {
            parent_labels: vec!["parent-0".to_owned()],
            summary: String::new(),
            body: None,
            inspection: Inspection::Ready(ContextTargetState {
                rewrite_reachable: true,
                interactive_rebase_range: false,
                replay_blocked: false,
                has_parent: true,
                has_older_neighbor: true,
                branch_merged: None,
                branch_merge_target: None,
                branch_checked_out: None,
                on_remote: None,
            }),
        }),
        review: ReviewLookup::Open(Box::new(ReviewTarget {
            connection_id: "connection".to_owned(),
            remote_id: "remote".to_owned(),
            full_path: "owner/repo".to_owned(),
            web_url: None,
            reference_urls: None,
            avatar_origin: AvatarOrigin::Unavailable(AvatarUnavailable::ConnectionUnavailable),
            can_write: None,
            provider_kind: None,
            number: 7,
            title: "Feature".to_owned(),
            state: None,
            summary: None,
            stack_designation: None,
            source: None,
            list: None,
        })),
        ..context
    }
}

fn commit(parents: usize) -> ContextTarget {
    ContextTarget::Commit {
        sha: FEATURE_OID.to_owned(),
        parent_labels: (0..parents).map(|index| format!("parent-{index}")).collect(),
        summary: String::new(),
        body: None,
        picks: None,
        remote_branch: Some("refs/remotes/origin/feature".to_owned()),
        has_remote: true,
        primary: Some(PrimaryRef { id: "refs/heads/feature".to_owned(), view: RefView::default() }),
        inspection: Inspection::Ready(ContextTargetState {
            rewrite_reachable: true,
            interactive_rebase_range: false,
            replay_blocked: false,
            has_parent: true,
            has_older_neighbor: true,
            branch_merged: None,
            branch_merge_target: None,
            branch_checked_out: None,
            on_remote: None,
        }),
    }
}

fn enabled(target: &ContextTarget, head: Option<&BranchRef>, command: ContextCommand) -> bool {
    items(target, head)
        .into_iter()
        .find(|item| item.command == command)
        .map(|item| item.enabled)
        .unwrap_or(false)
}

fn plan_operation(effect: ContextEffect) -> MutationOperation {
    match effect {
        ContextEffect::Plan(plan) => {
            assert_eq!(plan.operations.len(), 1);
            plan.operations.into_iter().next().expect("one operation")
        }
        other => panic!("expected a plan, got {other:?}"),
    }
}

#[test]
fn checkout_targets_branch_and_remote_names() {
    let data = data();
    let head = data.head_branch();
    let local = effect(&feature(), ContextCommand::Checkout, head).expect("local checkout");
    assert!(matches!(local, ContextEffect::Switch(target) if target == "feature"));
    let remote = ContextTarget::Remote(remote_branch(), tipped_context());
    assert_eq!(items(&remote, head).len(), EXPECTED_REMOTE_ITEMS);
    let checkout = effect(&remote, ContextCommand::Checkout, head).expect("remote checkout");
    assert!(matches!(checkout, ContextEffect::Switch(target) if target == "origin/main"));
}

#[test]
fn merge_rebase_push_and_pull_route_to_existing_operations() {
    let data = data();
    let head = data.head_branch();
    let merge = effect(&feature(), ContextCommand::Merge, head).expect("merge");
    assert!(matches!(
        plan_operation(merge),
        MutationOperation::StartMerge { revision, .. } if revision == "feature"
    ));
    let rebase = effect(&feature(), ContextCommand::Rebase, head).expect("rebase");
    assert!(matches!(
        rebase,
        ContextEffect::Rebase { upstream, head } if upstream == FEATURE_OID && head == HEAD_OID
    ));
    assert!(matches!(
        effect(&feature(), ContextCommand::Merge, None),
        Err(OperationRefusal::NoCurrentBranch)
    ));
    assert!(matches!(
        effect(&feature(), ContextCommand::Push, head),
        Ok(ContextEffect::Run(CommandKind::Push))
    ));
    assert!(matches!(
        effect(&feature(), ContextCommand::Pull, head),
        Ok(ContextEffect::Run(CommandKind::Pull))
    ));
}

#[test]
fn deleting_a_branch_needs_the_confirmation_modal() {
    let mut menu = ContextMenu::default();
    menu.open(feature());
    assert!(menu.activate(ContextCommand::Delete, None).expect("first").is_none());
    assert!(menu.confirmation().is_some());
    assert!(menu.is_open());
    let confirmed = menu.confirm(None).expect("confirmed").expect("plan");
    assert!(!menu.is_open());
    assert!(matches!(
        plan_operation(confirmed),
        MutationOperation::DeleteBranch { request }
            if request.branch_name == "feature"
                && !request.force
                && request.expected_tip_oid.as_deref() == Some(FEATURE_OID)
    ));
}

#[test]
fn deleting_a_remote_branch_is_gated_and_confirmed() {
    let remote = |name: &str, remote_name: Option<&str>, oid: &str| {
        ContextTarget::Remote(
            BranchRef {
                name: name.to_owned(),
                remote_name: remote_name.map(str::to_owned),
                target_sha: oid.to_owned(),
                ..remote_branch()
            },
            BranchContext::inspecting(None, RefView::default()),
        )
    };
    let cases = [
        (remote("origin/feature", Some("origin"), FEATURE_OID), true),
        (remote("origin/feature", None, FEATURE_OID), false),
        (remote("origin/HEAD", Some("origin"), FEATURE_OID), false),
        (remote("origin/", Some("origin"), FEATURE_OID), false),
        (remote("origin/feature", Some("origin"), ""), false),
    ];
    for (target, expected) in &cases {
        let listed = items(target, None)
            .into_iter()
            .find(|item| item.command == ContextCommand::DeleteRemote)
            .expect("delete remote is listed on every remote row");
        assert_eq!(listed.enabled, *expected);
        assert_eq!(listed.reason.is_some(), !*expected);
    }
    let mut menu = ContextMenu::default();
    menu.open(cases[0].0.clone());
    assert!(menu.activate(ContextCommand::DeleteRemote, None).expect("first").is_none());
    assert!(menu.confirmation().is_some());
    let confirmed = menu.confirm(None).expect("confirmed").expect("effect");
    assert!(matches!(
        confirmed,
        ContextEffect::DeleteRemoteBranches(requests)
            if requests.len() == 1
                && requests[0].remote_name == "origin"
                && requests[0].branch_name == "feature"
                && requests[0].expected_remote_oid.as_deref() == Some(FEATURE_OID)
    ));
}

#[test]
fn linked_worktree_actions_follow_the_branch_worktree() {
    let linked = |worktree| {
        ContextTarget::Branch(
            branch("feature", false, FEATURE_OID),
            BranchContext::inspecting(None, RefView::default()).with_worktree(worktree),
        )
    };
    let listed = |target: &ContextTarget, command| {
        items(target, None).into_iter().any(|item| item.command == command)
    };
    let free = linked(None);
    assert!(!listed(&free, ContextCommand::OpenWorktreeTab));
    assert!(listed(&free, ContextCommand::Delete));
    let busy = linked(Some(BranchWorktree { index: 2, removable: false }));
    assert!(listed(&busy, ContextCommand::OpenWorktreeTab));
    assert!(!listed(&busy, ContextCommand::Delete));
    assert!(!enabled(&busy, None, ContextCommand::RemoveWorktreeWithBranch));
    let removable = linked(Some(BranchWorktree { index: 2, removable: true }));
    assert!(enabled(&removable, None, ContextCommand::RemoveWorktreeWithBranch));
    assert!(matches!(
        effect(&removable, ContextCommand::OpenWorktreeTab, None),
        Ok(ContextEffect::OpenWorktreeTab(2))
    ));
    assert!(matches!(
        effect(&removable, ContextCommand::RemoveWorktreeWithBranch, None),
        Ok(ContextEffect::RemoveWorktree { index: 2, with_branch: true })
    ));
}

#[test]
fn revert_uses_the_first_parent_for_merges_and_refuses_roots() {
    let data = data();
    let head = data.head_branch();
    assert!(!enabled(&commit(NO_PARENTS), head, ContextCommand::Revert));
    assert!(matches!(
        effect(&commit(NO_PARENTS), ContextCommand::Revert, head),
        Err(OperationRefusal::RootCommit)
    ));
    let plain = effect(&commit(SINGLE_PARENT), ContextCommand::Revert, head).expect("revert");
    assert!(matches!(
        plan_operation(plain),
        MutationOperation::RevertCommit { request, .. } if request.mainline_parent_index.is_none()
    ));
    let merge = effect(&commit(MERGE_PARENTS), ContextCommand::Revert, head).expect("revert");
    assert!(matches!(
        plan_operation(merge),
        MutationOperation::RevertCommit { request, .. } if request.mainline_parent_index == Some(1)
    ));
}

#[test]
fn reset_modes_target_the_checked_out_branch_and_hard_needs_confirmation() {
    let data = data();
    let head = data.head_branch();
    let modes = [
        (ContextCommand::ResetSoft, ResetMode::Soft),
        (ContextCommand::ResetMixed, ResetMode::Mixed),
        (ContextCommand::ResetHard, ResetMode::Hard),
    ];
    assert_eq!(modes.len(), 3);
    for (command, mode) in modes {
        let planned = effect(&commit(SINGLE_PARENT), command, head).expect("reset");
        assert!(matches!(
            plan_operation(planned),
            MutationOperation::ResetBranch { request }
                if request.branch_name == "main"
                    && request.target_oid == FEATURE_OID
                    && request.mode == mode
        ));
    }
    assert!(!enabled(&commit(SINGLE_PARENT), None, ContextCommand::ResetSoft));
    assert!(matches!(
        effect(&commit(SINGLE_PARENT), ContextCommand::ResetSoft, None),
        Err(OperationRefusal::NoCurrentBranch)
    ));
    let mut menu = ContextMenu::default();
    menu.open(commit(SINGLE_PARENT));
    assert!(menu.activate(ContextCommand::ResetHard, head).expect("first").is_none());
    assert!(menu.confirmation().is_some());
    assert!(menu.confirm(head).expect("confirmed").is_some());
}

#[test]
fn a_previewed_hard_reset_refuses_once_the_head_has_moved() {
    let data = data();
    let head = data.head_branch();
    let moved = branch("main", true, FEATURE_OID);
    let mut menu = ContextMenu::default();
    menu.open(commit(SINGLE_PARENT));
    assert!(menu.activate(ContextCommand::ResetHard, head).expect("first").is_none());
    assert!(menu.preview_request(head).is_some());
    assert!(matches!(menu.confirm(Some(&moved)), Err(OperationRefusal::TargetChanged)));
    assert!(!menu.is_open());
}

#[test]
fn stash_menu_pops_the_selected_entry() {
    let data = data();
    let target = data.context_target("stash:0", |_| RefView::default()).expect("stash target");
    let rows = items(&target, data.head_branch());
    assert_eq!(rows.len(), 3);
    let applied = effect(&target, ContextCommand::ApplyStash, data.head_branch()).expect("apply");
    assert!(matches!(
        plan_operation(applied),
        MutationOperation::ApplyStash { request }
            if request.index == 0 && request.oid == HEAD_OID && !request.reinstate_index
    ));
    let dropped = effect(&target, ContextCommand::DropStash, data.head_branch()).expect("drop");
    assert!(matches!(
        plan_operation(dropped),
        MutationOperation::DropStash { request } if request.index == 0 && request.oid == HEAD_OID
    ));
    let popped = effect(&target, ContextCommand::PopStash, data.head_branch()).expect("pop");
    assert!(matches!(
        plan_operation(popped),
        MutationOperation::PopStash { request }
            if request.index == 0 && request.oid == HEAD_OID && !request.reinstate_index
    ));
}

#[test]
fn an_oversized_patch_file_is_refused_before_it_is_read() {
    let tokio = Runtime::new().expect("tokio runtime");
    let data = tempfile::tempdir().expect("data");
    let database = Arc::new(store::open_app_sql_store(data.path()).expect("app store"));
    let session = crate::support::open_session(&tokio, database);
    let runtime = RepositoryRuntime::new(tokio.handle().clone(), session);
    let files = tempfile::tempdir().expect("files");
    let oversized = files.path().join("oversized.patch");
    std::fs::File::create(&oversized)
        .and_then(|file| file.set_len(git_engine::MAX_PATCH_BYTES as u64 + 1))
        .expect("sparse patch file");
    let refused = tokio.block_on(runtime.read_patch_file(oversized)).expect_err("refused");
    assert!(refused.to_string().contains("size limit"), "{refused}");
    let directory = tokio.block_on(runtime.read_patch_file(files.path().to_owned()));
    assert!(directory.expect_err("refused").to_string().contains("not a regular file"));
    let accepted = files.path().join("small.patch");
    std::fs::write(&accepted, "diff").expect("small patch");
    assert_eq!(tokio.block_on(runtime.read_patch_file(accepted)).expect("read"), "diff");
}

fn checked_out_in_worktree(branch_name: &str) -> Worktree {
    Worktree {
        path: format!("/work/{branch_name}"),
        branch_name: Some(branch_name.to_owned()),
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: None,
    }
}

#[test]
fn a_folder_delete_waits_for_the_merge_check_and_leaves_unmerged_branches_out() {
    let mut menu = ContextMenu::default();
    menu.open(ContextTarget::Folder {
        prefix: "topic/".to_owned(),
        folders: Vec::new(),
        deletion: Some(FolderDeletion {
            remote: None,
            branches: vec![
                branch("topic/merged", false, HEAD_OID),
                branch("topic/open", false, FEATURE_OID),
            ],
            skipped: 0,
            unmerged: Inspection::Inspecting,
        }),
    });
    let delete_enabled = |menu: &ContextMenu| {
        items(menu.target().expect("folder"), None)
            .into_iter()
            .find(|item| item.command == ContextCommand::DeleteFolderBranches)
            .map(|item| item.enabled)
    };
    assert_eq!(delete_enabled(&menu), Some(false));

    menu.resolve_unmerged(menu.generation(), Inspection::Ready(vec!["topic/open".to_owned()]));

    assert_eq!(delete_enabled(&menu), Some(true));
    match effect(menu.target().expect("folder"), ContextCommand::DeleteFolderBranches, None) {
        Ok(ContextEffect::DeleteLocalBranches(requests)) => {
            let names: Vec<&str> =
                requests.iter().map(|request| request.branch_name.as_str()).collect();
            assert_eq!(names, vec!["topic/merged"]);
        }
        other => panic!("unexpected effect {other:?}"),
    }
}

#[test]
fn deletable_branches_exclude_head_and_worktree_checkouts_and_are_never_empty_here() {
    let mut data = data();
    data.branches.push(branch("topic", false, FEATURE_OID));
    data.branches.push(branch("busy", false, FEATURE_OID));
    data.worktrees = Listing::Listed(vec![checked_out_in_worktree("busy")]);
    let names: Vec<&str> =
        data.deletable_branches().into_iter().map(|found| found.name.as_str()).collect();
    assert!(!names.is_empty());
    assert_eq!(names, vec!["feature", "topic"]);
}

struct MenuHarness {
    host: ContextHost,
    chosen: Rc<RefCell<Vec<ContextAction>>>,
}

impl Render for MenuHarness {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let chosen = Rc::clone(&self.chosen);
        let on_action: ContextHandler = Rc::new(move |action, _| chosen.borrow_mut().push(action));
        let entries: Vec<_> =
            items(&feature(), None).into_iter().map(|item| (item, None)).collect();
        div().size_full().child(context_menu(&self.host, &entries, window, None, &on_action))
    }
}

#[gpui::test]
fn enter_runs_the_highlighted_row_after_tab(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (harness, window) = cx.add_window_view(|_, cx| {
        let mut host = ContextHost::new(cx.focus_handle());
        host.show(feature(), point(px(0.), px(0.)));
        let enabled: Vec<bool> = items(&feature(), None).iter().map(|item| item.enabled).collect();
        host.seed_highlight(&enabled);
        MenuHarness { host, chosen: Rc::default() }
    });
    crate::support::redraw(window);
    let menu = harness.read_with(window, |harness, _| harness.host.focus.clone());
    window.update(|window, cx| window.focus(&menu, cx));
    crate::support::redraw(window);
    for _ in 0..2 {
        window.update(|window, cx| window.focus_next(cx));
        crate::support::redraw(window);
    }
    assert!(window.update(|window, _| menu.is_focused(window)), "a row is not a Tab stop");
    window.simulate_keystrokes("enter");
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("enter").expect("enter") });
    let first = items(&feature(), None).into_iter().find(|item| item.enabled).expect("enabled row");
    assert_eq!(
        harness.read_with(window, |harness, _| harness.chosen.borrow().clone()),
        [ContextAction::Activate(first.command)]
    );
}

#[test]
fn a_pull_request_in_a_repository_without_remotes_asks_for_a_remote_first() {
    let target = ContextTarget::Branch(
        branch("feature", false, FEATURE_OID),
        tipped_context().with_remote(false),
    );
    let reason = items(&target, None)
        .into_iter()
        .find(|item| item.command == ContextCommand::StartPullRequest)
        .and_then(|item| item.reason);
    assert_eq!(reason, Some(copy::MENU_REASON_NO_REMOTE.as_str()));
}
