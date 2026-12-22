use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    BranchContext, BranchWorktree, CommandKind, ContextCommand, ContextEffect, ContextMenu,
    ContextTarget, HighlightStep, Inspection, Listing, MenuHighlight, OperationPlan,
    OperationRefusal, PrimaryRef, RefView, RepositoryData, ReviewLookup, ReviewTarget, TipCommit,
    effect, items,
};
use gitvane_gpui::runtime::RepositoryRuntime;
use providers::avatar::{AvatarOrigin, AvatarUnavailable};
use shared_types::{
    BranchRef, ContextTargetState, RebaseAvailability, RefKind, ResetMode, StashEntry,
    SubmoduleListing, SubtreeListing, Worktree,
};
use tokio::runtime::Runtime;
use workspace_runtime::mutations::MutationOperation;

const HEAD_OID: &str = "0123456789abcdef0123456789abcdef01234567";
const FEATURE_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";
const EXPECTED_BRANCH_ITEMS: usize = 30;
const EXPECTED_REMOTE_ITEMS: usize = 22;
const EXPECTED_COMMIT_ITEMS: usize = 21;
const MERGE_PARENTS: usize = 2;
const SINGLE_PARENT: usize = 1;
const NO_PARENTS: usize = 0;

fn branch(name: &str, is_head: bool, oid: &str) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: oid.to_owned(),
        is_head,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}

fn remote_branch() -> BranchRef {
    BranchRef {
        name: "origin/main".to_owned(),
        full_name: "refs/remotes/origin/main".to_owned(),
        kind: RefKind::RemoteBranch,
        remote_name: Some("origin".to_owned()),
        target_sha: HEAD_OID.to_owned(),
        is_head: false,
        upstream: None,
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
        remotes: Vec::new(),
        stashes: vec![stash()],
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: Vec::new(),
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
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
    .with_tip(Some(TipCommit {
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
        }),
    }))
}

fn commit(parents: usize) -> ContextTarget {
    ContextTarget::Commit {
        sha: FEATURE_OID.to_owned(),
        parent_labels: (0..parents).map(|index| format!("parent-{index}")).collect(),
        summary: String::new(),
        body: None,
        remote_branch: Some("refs/remotes/origin/feature".to_owned()),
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

fn submitted(menu: &mut ContextMenu) -> OperationPlan {
    match menu.submit_prompt().expect("effect").expect("some") {
        ContextEffect::Plan(plan) => plan,
        other => panic!("expected a plan, got {other:?}"),
    }
}

#[test]
fn ref_targets_resolve_from_sidebar_ids() {
    let data = data();
    let resolved: Vec<Option<ContextTarget>> = [
        "branch:refs/heads/feature",
        "remote:refs/remotes/origin/main",
        "tag:v1",
        "stash:0",
        "branch:refs/heads/missing",
        "stash:7",
    ]
    .iter()
    .map(|id| data.context_target(id, |_| RefView::default()))
    .collect();
    assert_eq!(resolved.len(), 6);
    assert!(
        matches!(&resolved[0], Some(ContextTarget::Branch(found, _)) if found.name == "feature")
    );
    assert!(
        matches!(&resolved[1], Some(ContextTarget::Remote(found, _)) if found.name == "origin/main")
    );
    assert!(matches!(&resolved[2], Some(ContextTarget::Tag(name)) if name == "v1"));
    assert!(matches!(&resolved[3], Some(ContextTarget::Stash(found)) if found.index == 0));
    assert!(resolved[4].is_none());
    assert!(resolved[5].is_none());
}

#[test]
fn branch_menu_offers_checkout_integration_and_housekeeping() {
    let data = data();
    let head = data.head_branch();
    let rows = items(&feature(), head);
    assert_eq!(rows.len(), EXPECTED_BRANCH_ITEMS);
    let disabled: Vec<ContextCommand> =
        rows.iter().filter(|item| !item.enabled).map(|item| item.command).collect();
    assert_eq!(disabled, vec![ContextCommand::Push, ContextCommand::Pull]);
    let current = ContextTarget::Branch(
        branch("main", true, HEAD_OID),
        BranchContext::inspecting(None, RefView::default()),
    );
    assert!(!enabled(&current, head, ContextCommand::Checkout));
    assert!(!enabled(&current, head, ContextCommand::Delete));
    assert!(enabled(&current, head, ContextCommand::Push));
}

#[test]
fn checkout_targets_branch_and_remote_names() {
    let data = data();
    let head = data.head_branch();
    let local = effect(&feature(), ContextCommand::Checkout, head).expect("local checkout");
    assert!(matches!(
        plan_operation(local),
        MutationOperation::Checkout { request } if request.target == "feature"
    ));
    let remote = ContextTarget::Remote(remote_branch(), tipped_context());
    assert_eq!(items(&remote, head).len(), EXPECTED_REMOTE_ITEMS);
    let checkout = effect(&remote, ContextCommand::Checkout, head).expect("remote checkout");
    assert!(matches!(
        plan_operation(checkout),
        MutationOperation::Checkout { request } if request.target == "origin/main"
    ));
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
fn rename_and_upstream_collect_a_name_before_planning() {
    let mut menu = ContextMenu::default();
    menu.open(feature());
    assert!(menu.activate(ContextCommand::Rename, None).expect("prompt").is_none());
    assert_eq!(menu.prompt(), Some((ContextCommand::Rename, Some("feature"))));
    menu.set_prompt_text("   ".to_owned());
    assert!(matches!(menu.submit_prompt(), Err(OperationRefusal::EmptyName)));
    menu.set_prompt_text("renamed".to_owned());
    let plan = submitted(&mut menu);
    assert!(!menu.is_open());
    assert!(matches!(
        &plan.operations[..],
        [MutationOperation::RenameBranch { request }]
            if request.current_name == "feature" && request.new_name == "renamed"
    ));
    menu.open(feature());
    menu.activate(ContextCommand::SetUpstream, None).expect("prompt");
    menu.set_prompt_text("origin/feature".to_owned());
    let plan = submitted(&mut menu);
    assert!(matches!(
        &plan.operations[..],
        [MutationOperation::SetBranchUpstream { request }]
            if request.branch_name == "feature" && request.upstream_ref == "origin/feature"
    ));
}

#[test]
fn set_upstream_without_an_upstream_prompts_empty_and_refuses_submit() {
    let mut menu = ContextMenu::default();
    menu.open(feature());
    assert!(menu.activate(ContextCommand::SetUpstream, None).expect("prompt").is_none());
    assert_eq!(menu.prompt(), Some((ContextCommand::SetUpstream, None)));
    assert!(matches!(menu.submit_prompt(), Err(OperationRefusal::EmptyName)));
    assert!(menu.is_open());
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
fn tags_are_created_from_refs_and_commits_and_deleted_by_name() {
    let mut menu = ContextMenu::default();
    menu.open(feature());
    menu.activate(ContextCommand::CreateTag, None).expect("prompt");
    menu.set_prompt_text("v2".to_owned());
    let from_branch = submitted(&mut menu);
    assert!(matches!(
        &from_branch.operations[..],
        [MutationOperation::CreateTag { request }]
            if request.tag_name == "v2" && request.target_oid == FEATURE_OID
    ));
    let tag = ContextTarget::Tag("v1".to_owned());
    let deleted = effect(&tag, ContextCommand::DeleteTag, None).expect("delete tag");
    assert!(matches!(
        plan_operation(deleted),
        MutationOperation::DeleteTag { name } if name == "v1"
    ));
    assert!(matches!(
        effect(&tag, ContextCommand::CopyName, None),
        Ok(ContextEffect::Copy(name)) if name == "v1"
    ));
    assert!(matches!(
        effect(&feature(), ContextCommand::CopyName, None),
        Ok(ContextEffect::Copy(name)) if name == "feature"
    ));
}

#[test]
fn commit_menu_checks_out_branches_tags_and_copies_the_sha() {
    let data = data();
    let head = data.head_branch();
    assert_eq!(items(&commit(SINGLE_PARENT), head).len(), EXPECTED_COMMIT_ITEMS);
    let detached = effect(&commit(SINGLE_PARENT), ContextCommand::CheckoutCommit, head)
        .expect("checkout commit");
    assert!(matches!(
        plan_operation(detached),
        MutationOperation::CheckoutCommit { commit_oid } if commit_oid == FEATURE_OID
    ));
    assert!(matches!(
        effect(&commit(SINGLE_PARENT), ContextCommand::CopySha, head),
        Ok(ContextEffect::Copy(sha)) if sha == FEATURE_OID
    ));
    let mut menu = ContextMenu::default();
    menu.open(commit(SINGLE_PARENT));
    assert!(matches!(
        menu.activate(ContextCommand::CreateBranch, head),
        Ok(Some(ContextEffect::CreateBranchAt(sha))) if sha == FEATURE_OID
    ));
    menu.open(commit(SINGLE_PARENT));
    menu.activate(ContextCommand::CreateTag, head).expect("prompt");
    menu.set_prompt_text("release".to_owned());
    let tagged = submitted(&mut menu);
    assert!(matches!(
        &tagged.operations[..],
        [MutationOperation::CreateTag { request }]
            if request.tag_name == "release" && request.target_oid == FEATURE_OID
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
        MutationOperation::RevertCommit { request } if request.mainline_parent_index.is_none()
    ));
    let merge = effect(&commit(MERGE_PARENTS), ContextCommand::Revert, head).expect("revert");
    assert!(matches!(
        plan_operation(merge),
        MutationOperation::RevertCommit { request } if request.mainline_parent_index == Some(1)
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
fn highlight_skips_disabled_rows_and_wraps() {
    let enabled = [false, true, false, true];
    let mut highlight = MenuHighlight::default();
    highlight.seed(&enabled);
    assert_eq!(highlight.index(), Some(1));
    highlight.step(HighlightStep::Next, &enabled);
    assert_eq!(highlight.index(), Some(3));
    highlight.step(HighlightStep::Next, &enabled);
    assert_eq!(highlight.index(), Some(1));
    highlight.step(HighlightStep::Previous, &enabled);
    assert_eq!(highlight.index(), Some(3));
    highlight.step(HighlightStep::First, &enabled);
    assert_eq!(highlight.index(), Some(1));
    highlight.step(HighlightStep::Last, &enabled);
    assert_eq!(highlight.index(), Some(3));
}

#[test]
fn highlight_stays_unset_when_nothing_is_enabled() {
    let enabled = [false, false];
    let mut highlight = MenuHighlight::default();
    highlight.seed(&enabled);
    highlight.step(HighlightStep::Next, &enabled);
    assert_eq!(highlight.index(), None);
}

fn commit_with(state: impl FnOnce(&mut ContextTargetState)) -> ContextTarget {
    let mut target = commit(SINGLE_PARENT);
    if let ContextTarget::Commit { inspection: Inspection::Ready(ready), .. } = &mut target {
        state(ready);
    }
    target
}

#[test]
fn rebase_from_here_follows_the_engine_replay_verdict() {
    let main = branch("main", true, HEAD_OID);
    let blocked = commit_with(|state| {
        state.rewrite_reachable = false;
        state.replay_blocked = true;
    });
    let outside = commit_with(|state| state.rewrite_reachable = false);
    assert!(!enabled(&blocked, Some(&main), ContextCommand::RebaseFromHere));
    assert!(enabled(&outside, Some(&main), ContextCommand::RebaseFromHere));
    assert!(enabled(&commit(SINGLE_PARENT), Some(&main), ContextCommand::RebaseFromHere));
}

#[test]
fn reword_is_disabled_on_a_root_commit() {
    let main = branch("main", true, HEAD_OID);
    let root = commit_with(|state| state.has_parent = false);
    assert!(!enabled(&root, Some(&main), ContextCommand::EditMessage));
    assert!(enabled(&commit(SINGLE_PARENT), Some(&main), ContextCommand::EditMessage));
}

#[test]
fn closing_the_menu_supersedes_a_pending_inspection() {
    let mut menu = ContextMenu::default();
    menu.open(commit(SINGLE_PARENT));
    let pending = menu.generation();
    menu.close();
    assert_ne!(pending, menu.generation());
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

#[test]
fn branch_rebase_follows_the_engine_availability() {
    let data = data();
    let head = data.head_branch();
    let with = |rebase| {
        ContextTarget::Branch(
            branch("feature", false, FEATURE_OID),
            BranchContext { rebase, ..BranchContext::inspecting(None, RefView::default()) },
        )
    };
    let reason = |target: &ContextTarget| {
        items(target, head)
            .into_iter()
            .find(|item| item.command == ContextCommand::Rebase)
            .map(|item| (item.enabled, item.reason))
    };
    let blocked = with(Inspection::Ready(RebaseAvailability::BlockedByMergeCommit {
        merge_oid: HEAD_OID.to_owned(),
    }));
    assert_eq!(reason(&feature()), Some((true, None)));
    assert_eq!(reason(&blocked), Some((false, Some(copy::MENU_REASON_MERGE_IN_RANGE))));
    assert_eq!(
        reason(&with(Inspection::Inspecting)),
        Some((false, Some(copy::MENU_REASON_INSPECTING)))
    );
    assert_eq!(
        reason(&with(Inspection::Failed)),
        Some((false, Some(copy::MENU_REASON_INSPECT_FAILED)))
    );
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

#[test]
fn deletable_branches_are_empty_when_only_head_and_worktree_branches_remain() {
    let mut data = data();
    data.branches.retain(|found| found.is_head || matches!(found.kind, RefKind::RemoteBranch));
    data.branches.push(branch("busy", false, FEATURE_OID));
    data.worktrees = Listing::Listed(vec![checked_out_in_worktree("busy")]);
    assert!(data.deletable_branches().is_empty());
}
