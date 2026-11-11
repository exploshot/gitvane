use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    Listing, ManagementAction, ManagementBody, ManagementModel, ManagementRefusal, ManagementTab,
    mutation_unavailable_reason, remove_worktree_plan,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::{
    BranchCreateRequest, BranchHealthReason, BranchHealthReport, BranchHealthRow,
    BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict, RemoteEntry,
    RepositoryUnavailableReason, StashEntry, SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry,
    SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection, SubmoduleListing, SubmoduleMetadata,
    SubmodulePin, SubmodulePresence, SubtreeEntry, SubtreeListing, Worktree,
    WorktreeUnavailableReason,
};
use workspace_runtime::mutations::MutationOperation;

const REPOSITORY: &str = "/work/repo";
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const EXPECTED_WORKTREES: usize = 3;
const EXPECTED_STASHES: usize = 2;
const EXPECTED_HEALTH_ROWS: usize = 2;
const EXPECTED_REMOVABLE: usize = 1;
const SUBMODULE_PATH: &str = "vendor/lib";
const SUBMODULE_WORKDIR: &str = "/work/repo/vendor/lib";
const SUBTREE_PREFIX: &str = "vendor/tool";
const SUBTREE_REMOTE: &str = "https://example.test/tool.git";
const INSPECTED_ACTIONS: usize = 6;

fn worktree(path: &str, locked: bool, prunable: bool, missing: bool) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: Some("feature".to_owned()),
        head_oid: Some(OID.to_owned()),
        locked,
        lock_reason: None,
        prunable,
        unavailable_reason: missing.then_some(WorktreeUnavailableReason::Missing),
    }
}

fn stash(index: usize) -> StashEntry {
    StashEntry {
        index,
        message: format!("work {index}"),
        oid: OID.to_owned(),
        parent_oid: OID.to_owned(),
        untracked_parent_oid: None,
        branch_name: Some("main".to_owned()),
        created_at: None,
    }
}

fn rows(body: ManagementBody) -> Vec<gitvane_gpui::model::ManagementRow> {
    match body {
        ManagementBody::Rows(rows) => rows,
        other => panic!("expected rows, got {other:?}"),
    }
}

#[test]
fn worktree_rows_offer_removal_except_locked() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Worktrees);
    assert!(matches!(model.body(&[]), ManagementBody::Loading));
    model.set_worktrees(Listing::Listed(vec![
        worktree("/work/a", false, false, false),
        worktree("/work/b", true, false, false),
        worktree("/work/c", false, false, true),
    ]));
    let rows = rows(model.body(&[]));
    assert_eq!(rows.len(), EXPECTED_WORKTREES);
    assert_eq!(rows[0].actions.len(), 1);
    assert!(rows[1].actions.is_empty());
    assert_eq!(rows[2].actions[0].1, copy::WORKTREE_REMOVE_REGISTRATION);
    assert_eq!(
        rows[2].detail,
        format!("feature{}{}", copy::DETAIL_SEPARATOR, copy::WORKTREE_MISSING)
    );
}

#[test]
fn removal_uses_registration_for_unavailable_worktrees() {
    let live = remove_worktree_plan(&worktree("/work/a", false, false, false));
    let prunable = remove_worktree_plan(&worktree("/work/b", false, true, false));
    let vanished = remove_worktree_plan(&worktree("/work/c", false, false, true));
    assert!(matches!(live.operation, MutationOperation::RemoveWorktree { force: 0, .. }));
    assert!(matches!(prunable.operation, MutationOperation::RemoveWorktreeRegistration { .. }));
    assert!(matches!(vanished.operation, MutationOperation::RemoveWorktreeRegistration { .. }));
}

#[test]
fn removal_needs_confirmation() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Worktrees);
    model.set_worktrees(Listing::Listed(vec![worktree("/work/a", false, false, false)]));
    assert!(model.confirmation(&[]).is_none());
    model.request_removal(0);
    assert!(model.confirmation(&[]).is_some());
    model.cancel();
    assert!(model.confirm(&[]).is_none());
    model.request_removal(0);
    assert!(model.confirm(&[]).is_some());
}

#[test]
fn add_worktree_validates_name_and_places_sibling() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Worktrees);
    let repository = Path::new(REPOSITORY);
    assert_eq!(model.add_worktree(repository).err(), Some(ManagementRefusal::EmptyName));
    for invalid in ["a/b", "a\\b", ".hidden"] {
        model.set_draft(invalid.to_owned());
        assert_eq!(model.add_worktree(repository).err(), Some(ManagementRefusal::InvalidName));
    }
    model.set_draft("topic".to_owned());
    let plan = model.add_worktree(repository).ok();
    let Some(plan) = plan else { panic!("valid name refused") };
    match plan.operation {
        MutationOperation::AddWorktree { worktree_path, branch_name, .. } => {
            assert_eq!(worktree_path, "/work/repo-topic");
            assert_eq!(branch_name, "topic");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(model.add_worktree(Path::new("/")).err(), Some(ManagementRefusal::NoParent));
}

#[test]
fn stash_actions_dispatch_save_apply_drop() {
    let stashes = vec![stash(0), stash(1)];
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Stashes);
    let listed = rows(model.body(&stashes));
    assert_eq!(listed.len(), EXPECTED_STASHES);
    assert!(matches!(model.body(&[]), ManagementBody::Notice(_)));
    model.set_draft("  note ".to_owned());
    match model.save_stash().operation {
        MutationOperation::SaveStash { request } => {
            assert_eq!(request.message.as_deref(), Some("note"));
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(
        ManagementModel::apply_stash(&stashes, 1).map(|plan| plan.operation),
        Some(MutationOperation::ApplyStash { .. })
    ));
    assert!(ManagementModel::apply_stash(&stashes, 5).is_none());
    model.request_drop(1);
    assert!(model.confirmation(&stashes).is_some());
    assert!(matches!(
        model.confirm(&stashes).map(|plan| plan.operation),
        Some(MutationOperation::DropStash { .. })
    ));
}

#[test]
fn submodule_rows_expose_inspection() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Submodules);
    assert!(model.submodule_path(0).is_none());
    model.set_submodules(Listing::Listed(SubmoduleListing {
        entries: vec![SubmoduleEntry {
            path: "vendor/lib".to_owned(),
            metadata: SubmoduleMetadata::Undeclared,
            head_pin: SubmodulePin::Pinned { oid: OID.to_owned() },
            index_pin: SubmoduleIndexPin::Absent,
            presence: SubmodulePresence::Missing,
        }],
        truncation: None,
        issues: Vec::new(),
    }));
    let listed = rows(model.body(&[]));
    assert_eq!(listed.len(), 1);
    assert_eq!(model.submodule_path(0).as_deref(), Some("vendor/lib"));
    assert_eq!(listed[0].label, "vendor/lib");
    assert!(matches!(listed[0].actions[0].0, ManagementAction::InspectSubmodule(0)));
    assert!(listed[0].detail.contains(copy::SUBMODULE_MISSING));
}

#[test]
fn branch_health_rows_map_report() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::BranchHealth);
    assert!(matches!(model.body(&[]), ManagementBody::Loading));
    let row = |name: &str, reason, protected| BranchHealthRow {
        branch_name: name.to_owned(),
        tip_oid: None,
        age_days: Some(40),
        ahead: Some(1),
        behind: Some(2),
        stale: true,
        merged: false,
        debt: None,
        reason,
        protected,
    };
    model.set_hygiene(BranchHygieneReport {
        base_ref: "refs/heads/main".to_owned(),
        base_ref_name: "main".to_owned(),
        base_tip_oid: OID.to_owned(),
        entries: Vec::new(),
        health: Some(BranchHealthReport {
            stale_after_days: 30,
            rows: vec![
                row("old", BranchHealthReason::Stale, false),
                row("main", BranchHealthReason::Current, true),
            ],
        }),
    });
    let listed = rows(model.body(&[]));
    assert_eq!(listed.len(), EXPECTED_HEALTH_ROWS);
    assert!(listed[0].detail.contains(copy::HEALTH_STALE));
    assert!(listed[1].detail.contains(copy::HEALTH_PROTECTED));
    assert!(listed.iter().all(|row| row.actions.is_empty()));
}

#[test]
fn vanished_repository_is_a_typed_unavailable_state() {
    let errors = [
        Error::RepositoryNotFound { path: REPOSITORY.into() },
        Error::PreviewSourceUnavailable {
            reason: PreviewSourceUnavailableReason::PermissionDenied,
            path: REPOSITORY.into(),
        },
    ];
    let expected =
        [RepositoryUnavailableReason::Missing, RepositoryUnavailableReason::PermissionDenied];
    assert_eq!(errors.len(), expected.len());
    for (error, reason) in errors.iter().zip(expected) {
        assert_eq!(mutation_unavailable_reason(error), Some(reason));
    }
}

fn hygiene_entry(name: &str, is_head: bool) -> BranchHygieneEntry {
    BranchHygieneEntry {
        branch_name: name.to_owned(),
        tip_oid: Some(OID.to_owned()),
        is_head,
        upstream_ref: None,
        last_activity_unix_seconds: None,
        verdict: BranchHygieneVerdict::Fresh,
        worktree: None,
        worktrees: Vec::new(),
        worktree_path: None,
        worktree_paths: Vec::new(),
        worktree_dirty: None,
        commits_since_fork: None,
    }
}

#[test]
fn branch_removal_is_offered_only_for_removable_branches_and_confirmed() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::BranchHealth);
    let row = |name: &str, protected| BranchHealthRow {
        branch_name: name.to_owned(),
        tip_oid: None,
        age_days: None,
        ahead: None,
        behind: None,
        stale: false,
        merged: false,
        debt: None,
        reason: BranchHealthReason::Current,
        protected,
    };
    model.set_hygiene(BranchHygieneReport {
        base_ref: "refs/heads/main".to_owned(),
        base_ref_name: "main".to_owned(),
        base_tip_oid: OID.to_owned(),
        entries: vec![hygiene_entry("topic", false), hygiene_entry("main", true)],
        health: Some(BranchHealthReport {
            stale_after_days: 30,
            rows: vec![row("topic", false), row("main", true)],
        }),
    });
    let listed = rows(model.body(&[]));
    let removable: Vec<_> = listed.iter().filter(|row| !row.actions.is_empty()).collect();
    assert_eq!(listed.len(), EXPECTED_HEALTH_ROWS);
    assert_eq!(removable.len(), EXPECTED_REMOVABLE);
    assert!(matches!(removable[0].actions[0].0, ManagementAction::RemoveBranch(0)));
    model.request_branch_removal(0);
    let confirmation = model.confirmation(&[]);
    assert_eq!(confirmation.map(|text| text.title), Some(copy::REMOVE_BRANCH_TITLE));
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveBranchAndWorktree { .. })
    ));
}

#[test]
fn confirmation_wording_matches_the_action() {
    let stashes = vec![stash(0)];
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Stashes);
    model.request_drop(0);
    assert_eq!(model.confirmation(&stashes).map(|text| text.confirm), Some(copy::STASH_DROP));
    model.open(ManagementTab::Worktrees);
    model.set_worktrees(Listing::Listed(vec![worktree("/work/a", false, false, false)]));
    model.request_removal(0);
    assert_eq!(model.confirmation(&[]).map(|text| text.title), Some(copy::REMOVE_WORKTREE_TITLE));
}

fn submodule_entry(presence: SubmodulePresence) -> SubmoduleEntry {
    SubmoduleEntry {
        path: SUBMODULE_PATH.to_owned(),
        metadata: SubmoduleMetadata::Undeclared,
        head_pin: SubmodulePin::Pinned { oid: OID.to_owned() },
        index_pin: SubmoduleIndexPin::Absent,
        presence,
    }
}

fn submodule_model(presence: SubmodulePresence) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Submodules);
    model.set_submodules(Listing::Listed(SubmoduleListing {
        entries: vec![submodule_entry(presence)],
        truncation: None,
        issues: Vec::new(),
    }));
    model
}

fn available_inspection() -> SubmoduleInspection {
    SubmoduleInspection {
        entry: submodule_entry(SubmodulePresence::Present),
        checkout: SubmoduleCheckout::Available {
            workdir_path: SUBMODULE_WORKDIR.to_owned(),
            head: SubmoduleHead::Detached { oid: OID.to_owned() },
            dirty: SubmoduleDirty::Clean,
            matches_head_pin: Some(true),
            matches_index_pin: None,
        },
    }
}

#[test]
fn submodule_init_is_offered_only_for_uninitialised_checkouts() {
    let missing = rows(submodule_model(SubmodulePresence::Missing).body(&[]));
    let present = rows(submodule_model(SubmodulePresence::Present).body(&[]));
    assert_eq!(missing.len(), 1);
    assert_eq!(present.len(), 1);
    let has_init = |row: &gitvane_gpui::model::ManagementRow| {
        row.actions.iter().any(|action| matches!(action.0, ManagementAction::InitSubmodule(0)))
    };
    assert!(has_init(&missing[0]));
    assert!(!has_init(&present[0]));
}

#[test]
fn submodule_lifecycle_actions_follow_what_the_engine_accepts() {
    let offered = |presence: SubmodulePresence| -> Vec<ManagementAction> {
        let listed = rows(submodule_model(presence).body(&[]));
        assert_eq!(listed.len(), 1);
        listed[0].actions.iter().map(|action| action.0).collect()
    };
    assert_eq!(
        offered(SubmodulePresence::Missing),
        [
            ManagementAction::InspectSubmodule(0),
            ManagementAction::InitSubmodule(0),
            ManagementAction::RemoveSubmodule(0)
        ]
    );
    assert_eq!(offered(SubmodulePresence::Empty), offered(SubmodulePresence::Missing));
    assert_eq!(
        offered(SubmodulePresence::Present),
        [
            ManagementAction::InspectSubmodule(0),
            ManagementAction::SyncSubmoduleUrl(0),
            ManagementAction::UpdateSubmodule(0),
            ManagementAction::RemoveSubmodule(0)
        ]
    );
    assert_eq!(offered(SubmodulePresence::NotARepository), [ManagementAction::InspectSubmodule(0)]);
}

#[test]
fn submodule_open_is_offered_only_after_an_available_inspection() {
    let mut model = submodule_model(SubmodulePresence::Present);
    let is_open = |row: &gitvane_gpui::model::ManagementRow| {
        row.actions.iter().any(|action| matches!(action.0, ManagementAction::OpenSubmodule(0)))
    };
    assert!(model.submodule_workdir(0).is_none());
    assert!(!is_open(&rows(model.body(&[]))[0]));
    model.set_inspection(available_inspection());
    let listed = rows(model.body(&[]));
    assert_eq!(listed[0].actions.len(), INSPECTED_ACTIONS - 1);
    assert!(is_open(&listed[0]));
    assert_eq!(model.submodule_workdir(0).as_deref(), Some(SUBMODULE_WORKDIR));
}

#[test]
fn submodule_actions_plan_the_matching_mutations() {
    let model = submodule_model(SubmodulePresence::Present);
    let operations: Vec<_> = [
        ManagementAction::InitSubmodule(0),
        ManagementAction::SyncSubmoduleUrl(0),
        ManagementAction::UpdateSubmodule(0),
        ManagementAction::RemoveSubmodule(0),
    ]
    .into_iter()
    .filter_map(|action| model.submodule_plan(action).map(|plan| plan.operation))
    .collect();
    assert_eq!(operations.len(), 4);
    assert!(matches!(operations[0], MutationOperation::InitSubmodule { .. }));
    assert!(matches!(operations[1], MutationOperation::SyncSubmoduleUrl { .. }));
    assert!(matches!(operations[2], MutationOperation::UpdateSubmoduleToRecordedCommit { .. }));
    assert!(matches!(operations[3], MutationOperation::RemoveSubmodule { .. }));
    assert!(model.submodule_plan(ManagementAction::InitSubmodule(7)).is_none());
    assert!(model.submodule_plan(ManagementAction::InspectSubmodule(0)).is_none());
}

#[test]
fn submodule_removal_needs_confirmation() {
    let mut model = submodule_model(SubmodulePresence::Present);
    assert!(model.confirmation(&[]).is_none());
    model.request_submodule_removal(0);
    assert_eq!(model.confirmation(&[]).map(|text| text.title), Some(copy::REMOVE_SUBMODULE_TITLE));
    model.cancel();
    assert!(model.confirm(&[]).is_none());
    model.request_submodule_removal(0);
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveSubmodule { .. })
    ));
}

fn subtree_model(hint: Option<&str>, complete: bool) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Subtrees);
    model.set_subtrees(Listing::Listed(SubtreeListing {
        entries: vec![SubtreeEntry {
            prefix: SUBTREE_PREFIX.to_owned(),
            split_commit: None,
            mainline_commit: None,
            remote_hint: hint.map(str::to_owned),
            last_sync_commit: OID.to_owned(),
        }],
        complete,
        malformed_count: 0,
    }));
    model
}

#[test]
fn subtree_rows_list_prefixes_and_offer_pull() {
    assert!(ManagementTab::ALL.contains(&ManagementTab::Subtrees));
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Subtrees);
    assert!(matches!(model.body(&[]), ManagementBody::Loading));
    model.set_subtrees(Listing::Listed(SubtreeListing {
        entries: Vec::new(),
        complete: true,
        malformed_count: 0,
    }));
    assert!(matches!(model.body(&[]), ManagementBody::Notice(copy::SUBTREE_EMPTY)));
    let listed = rows(subtree_model(Some(SUBTREE_REMOTE), false).body(&[]));
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].label, SUBTREE_PREFIX);
    assert!(listed[0].detail.contains(copy::SUBTREE_NONE));
    assert!(matches!(listed[0].actions[0].0, ManagementAction::PullSubtree(0)));
    assert_eq!(listed[1].label, copy::SUBTREE_INCOMPLETE);
    assert!(listed[1].actions.is_empty());
}

#[test]
fn subtree_pull_plans_the_recorded_remote_and_refuses_without_one() {
    let plan = subtree_model(Some(SUBTREE_REMOTE), true).subtree_pull_plan(0);
    assert!(matches!(
        plan.map(|plan| plan.operation),
        Ok(MutationOperation::PullSubtree { request })
            if request.prefix == SUBTREE_PREFIX
                && request.remote_url == SUBTREE_REMOTE
                && !request.squash
    ));
    assert!(matches!(
        subtree_model(None, true).subtree_pull_plan(0),
        Err(ManagementRefusal::NoSubtreeRemote)
    ));
    assert!(matches!(
        subtree_model(Some(SUBTREE_REMOTE), true).subtree_pull_plan(3),
        Err(ManagementRefusal::SubtreeIndex)
    ));
    assert_ne!(ManagementRefusal::SubtreeIndex.line(), ManagementRefusal::NoSubtreeRemote.line());
}

#[test]
fn subtree_pull_draft_overrides_the_remote_ref_and_squash() {
    let mut model = subtree_model(None, true);
    model.set_draft(format!("{SUBTREE_REMOTE} v2 --squash"));
    assert!(matches!(
        model.subtree_pull_plan(0).map(|plan| plan.operation),
        Ok(MutationOperation::PullSubtree { request })
            if request.remote_url == SUBTREE_REMOTE && request.git_ref == "v2" && request.squash
    ));
    model.set_draft("a b c".to_owned());
    assert!(matches!(model.subtree_pull_plan(0), Err(ManagementRefusal::SubtreeSpec)));
}

#[test]
fn add_subtree_needs_a_prefix_and_a_remote_and_takes_an_optional_ref() {
    let mut model = subtree_model(None, true);
    for draft in ["", SUBTREE_PREFIX, "a b c d", "--squash a"] {
        model.set_draft(draft.to_owned());
        assert!(matches!(model.add_subtree(), Err(ManagementRefusal::SubtreeSpec)), "{draft}");
    }
    model.set_draft(format!("{SUBTREE_PREFIX} {SUBTREE_REMOTE}"));
    assert!(matches!(
        model.add_subtree().map(|plan| plan.operation),
        Ok(MutationOperation::AddSubtree { request })
            if request.prefix == SUBTREE_PREFIX
                && request.remote_url == SUBTREE_REMOTE
                && request.git_ref == "HEAD"
                && !request.squash
    ));
    model.set_draft(format!("--squash {SUBTREE_PREFIX} {SUBTREE_REMOTE} main"));
    assert!(matches!(
        model.add_subtree().map(|plan| plan.operation),
        Ok(MutationOperation::AddSubtree { request })
            if request.git_ref == "main" && request.squash
    ));
}

#[test]
fn the_subtrees_tab_has_its_own_label_slug_and_add_input() {
    let tab = ManagementTab::Subtrees;
    assert_eq!(tab.label(), copy::MANAGE_SUBTREES);
    let slugs: Vec<&str> = ManagementTab::ALL.iter().map(|other| other.slug()).collect();
    assert_eq!(slugs.iter().filter(|slug| **slug == tab.slug()).count(), 1);
    assert_eq!(tab.slug(), gitvane_gpui::element_ids::SLUG_SUBTREES);
    assert!(matches!(tab.input().map(|spec| spec.submit), Some(ManagementAction::AddSubtree)));
}

fn remote(name: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_owned(), sanitized_url: format!("https://host/{name}.git") }
}

fn remote_model(draft: &str) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.set_remotes(vec![remote("origin"), remote("upstream")]);
    model.open(ManagementTab::Remotes);
    model.set_draft(draft.to_owned());
    model
}

#[test]

fn branch_and_remote_tabs_are_listed_with_an_input() {
    let tabs = ManagementTab::ALL;
    assert_eq!(
        tabs,
        [
            ManagementTab::Worktrees,
            ManagementTab::Stashes,
            ManagementTab::Submodules,
            ManagementTab::Subtrees,
            ManagementTab::BranchHealth,
            ManagementTab::Branches,
            ManagementTab::Remotes,
        ]
    );
    for tab in [ManagementTab::Branches, ManagementTab::Remotes] {
        assert!(tabs.contains(&tab));
        assert!(tab.input().is_some());
    }
    let slugs: std::collections::BTreeSet<&str> = tabs.iter().map(|tab| tab.slug()).collect();
    assert_eq!(slugs.len(), tabs.len());
}

#[test]

fn create_branch_plans_a_branch_at_head_and_refuses_an_empty_name() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Branches);
    assert_eq!(model.create_branch().unwrap_err(), ManagementRefusal::EmptyName);
    model.set_draft("  feature/login  ".to_owned());
    let plan = model.create_branch().expect("plan");
    let MutationOperation::CreateBranch { request } = plan.operation else {
        panic!("expected create branch");
    };
    assert_eq!(
        request,
        BranchCreateRequest {
            branch_name: "feature/login".to_owned(),
            start_point: "HEAD".to_owned()
        }
    );
}

#[test]

fn create_branch_starts_at_an_explicit_point_else_the_selected_commit_else_head() {
    let start_of = |model: &ManagementModel| {
        let plan = model.create_branch().expect("plan");
        let MutationOperation::CreateBranch { request } = plan.operation else {
            panic!("expected create branch");
        };
        request.start_point
    };
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Branches);
    model.set_draft("topic".to_owned());
    assert_eq!(start_of(&model), "HEAD");
    model.set_default_start(Some("abc123".to_owned()));
    assert_eq!(start_of(&model), "abc123");
    model.set_draft("topic v1.0".to_owned());
    assert_eq!(start_of(&model), "v1.0");
    model.set_draft("topic v1.0 extra".to_owned());
    assert_eq!(model.create_branch().unwrap_err(), ManagementRefusal::InvalidName);
}

#[test]

fn add_remote_needs_exactly_a_name_and_a_url() {
    for draft in ["", "origin", "origin https://host/a.git extra"] {
        assert_eq!(
            remote_model(draft).add_remote().unwrap_err(),
            ManagementRefusal::RemoteSpec,
            "{draft}"
        );
    }
    let plan = remote_model("mirror https://host/m.git").add_remote().expect("plan");
    assert!(matches!(
        plan.operation,
        MutationOperation::AddRemote { name, url }
            if name == "mirror" && url == "https://host/m.git"
    ));
}

#[test]

fn remote_rows_offer_rename_and_confirmed_removal() {
    let model = remote_model("fork");
    let listed = rows(model.body(&[]));
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].label, "origin");
    assert_eq!(listed[0].detail, "https://host/origin.git");
    assert_eq!(listed[0].actions.len(), 2);
    let plan = model.rename_remote(1).expect("plan");
    assert!(matches!(
        plan.operation,
        MutationOperation::RenameRemote { old_name, new_name }
            if old_name == "upstream" && new_name == "fork"
    ));
    assert_eq!(remote_model("").rename_remote(0).unwrap_err(), ManagementRefusal::RemoteName);
    assert_eq!(remote_model("a b").rename_remote(0).unwrap_err(), ManagementRefusal::RemoteName);
    let mut removing = remote_model("");
    removing.request_remote_removal(0);
    assert_eq!(removing.confirmation(&[]).map(|text| text.title), Some(copy::REMOVE_REMOTE_TITLE));
    assert!(matches!(
        removing.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveRemote { name }) if name == "origin"
    ));
}

#[test]

fn closing_the_panel_keeps_the_remotes_for_the_next_open() {
    let mut model = remote_model("");
    model.close();
    model.open(ManagementTab::Remotes);
    assert_eq!(rows(model.body(&[])).len(), 2);
}

#[test]
fn closing_the_panel_keeps_the_seeded_listings_for_the_next_open() {
    let mut worktrees = ManagementModel::default();
    worktrees.set_worktrees(Listing::Listed(vec![worktree("/work/a", false, false, false)]));
    let mut submodules = submodule_model(SubmodulePresence::Missing);
    let mut subtrees = subtree_model(None, true);
    let cases = [
        (&mut worktrees, ManagementTab::Worktrees),
        (&mut submodules, ManagementTab::Submodules),
        (&mut subtrees, ManagementTab::Subtrees),
    ];
    let populated = cases.len();
    let mut kept = 0;
    for (model, tab) in cases {
        model.close();
        model.open(tab);
        if !rows(model.body(&[])).is_empty() {
            kept += 1;
        }
    }
    assert_eq!(kept, populated);
}

#[test]
fn a_failed_listing_read_shows_its_tab_unavailable_without_blocking_the_others() {
    let failure = || Error::Git { operation: "list", detail: "listing read failed".to_owned() };
    let mut model = ManagementModel::default();
    model.set_worktrees(Listing::from_read(Err(failure())));
    model.set_submodules(Listing::from_read(Err(failure())));
    model.set_subtrees(Listing::from_read(Ok(SubtreeListing {
        entries: Vec::new(),
        complete: true,
        malformed_count: 0,
    })));
    let cases = [
        (ManagementTab::Worktrees, copy::WORKTREES_UNAVAILABLE),
        (ManagementTab::Submodules, copy::SUBMODULES_UNAVAILABLE),
        (ManagementTab::Subtrees, copy::SUBTREE_EMPTY),
    ];
    for (tab, notice) in cases {
        model.open(tab);
        assert!(matches!(model.body(&[]), ManagementBody::Notice(line) if line == notice));
    }
}
