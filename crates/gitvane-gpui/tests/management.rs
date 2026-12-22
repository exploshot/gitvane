use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ContextCommand, HealthTableRow, HistoryPurgeModel, Listing, ManagementAction, ManagementBody,
    ManagementModel, ManagementPlan, ManagementRefusal, ManagementTab, PurgeField, PurgeRefusal,
    PurgeStep, PurgeTarget, SizeAudit, SubtreeMode, SubtreeSubmission, items,
    mutation_unavailable_reason, purge_job_id, remove_worktree_plan, repository_name,
    worktree_entries,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::history_purge::{
    PathMatcher, PruneEmpty, PurgeManifest, PurgeReport, RefScope, SecretPattern,
};
use shared_types::repository_insights::{
    HistorySizeOutcome, HistorySizeReport, HistorySizeUnavailable, LargeHistoryBlob,
};
use shared_types::{
    BranchContentEquivalence, BranchCreateRequest, BranchHealthReason, BranchHealthReport,
    BranchHealthRow, BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict,
    BranchLandedEvidence, RemoteEntry, RepositoryUnavailableReason, StashEntry, SubmoduleCheckout,
    SubmoduleDirty, SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection,
    SubmoduleListing, SubmoduleMetadata, SubmodulePin, SubmodulePresence, SubtreeEntry,
    SubtreeListing, Worktree, WorktreeUnavailableReason,
};
use workspace_runtime::mutations::MutationOperation;

const REPOSITORY: &str = "/work/repo";
const OID: &str = "0123456789abcdef0123456789abcdef01234567";
const EXPECTED_WORKTREES: usize = 5;
const MINIMUM_WORKTREE_POPULATION: usize = 4;
const EXPECTED_STASHES: usize = 2;
const EXPECTED_HEALTH_ROWS: usize = 2;
const EXPECTED_REMOVABLE: usize = 1;
const SUBMODULE_PATH: &str = "vendor/lib";
const SUBMODULE_WORKDIR: &str = "/work/repo/vendor/lib";
const SUBTREE_PREFIX: &str = "vendor/tool";
const SUBTREE_REMOTE: &str = "https://example.test/tool.git";

fn fill(model: &mut ManagementModel, fields: &[&str]) {
    for (index, text) in fields.iter().enumerate() {
        model.focus_field(index);
        assert!(model.edit_focused(|_| Some((*text).to_owned())));
    }
}

fn worktree(path: &str, locked: bool, prunable: bool, missing: bool) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: Some("feature".to_owned()),
        head_oid: Some(OID.to_owned()),
        locked,
        lock_reason: None,
        prunable,
        is_current: false,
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

fn health(body: ManagementBody) -> (gitvane_gpui::model::ManagementRow, Vec<HealthTableRow>) {
    match body {
        ManagementBody::Health { controls, rows } => (controls, rows),
        other => panic!("expected health rows, got {other:?}"),
    }
}

#[test]
fn worktree_entries_refuse_removal_for_current_and_locked_and_offer_unlock_when_vanished() {
    let listed = vec![
        worktree("/work/a", false, false, false),
        worktree("/work/b", true, false, false),
        worktree("/work/c", false, false, true),
        Worktree { is_current: true, ..worktree(REPOSITORY, false, false, false) },
        worktree("/work/e", true, false, true),
    ];
    let leases = Listing::Listed(Vec::new());
    let mut entries = worktree_entries(&listed, Some(&leases), true, &[]);
    entries.sort_by_key(|entry| entry.index);
    assert!(entries.len() >= MINIMUM_WORKTREE_POPULATION);
    assert_eq!(entries.len(), EXPECTED_WORKTREES);
    assert!(!entries[0].registration_only);
    assert_eq!(entries[0].remove_refusal, None);
    assert_eq!(entries[1].remove_refusal, Some(copy::WORKTREE_REMOVE_LOCKED));
    assert!(entries[2].registration_only);
    assert_eq!(entries[2].remove_refusal, None);
    assert!(!entries[2].menu);
    assert_eq!(entries[3].remove_refusal, Some(copy::WORKTREE_REMOVE_CURRENT));
    assert_eq!(entries[4].remove_refusal, Some(copy::WORKTREE_REMOVE_LOCKED));
    assert!(entries[4].menu);
}

#[test]
fn vanished_locked_worktree_menu_offers_only_unlock() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Worktrees);
    model.set_worktrees(Listing::Listed(vec![
        worktree("/work/c", false, false, true),
        worktree("/work/e", true, false, true),
    ]));
    assert!(model.worktree_target(0).is_none());
    let target = model.worktree_target(1).expect("locked vanished worktree keeps a menu");
    let offered: Vec<_> = items(&target, None).into_iter().map(|item| item.command).collect();
    assert_eq!(offered, vec![ContextCommand::UnlockWorktree]);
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
    model.set_leases(Listing::Listed(Vec::new()));
    assert!(model.confirmation(&[]).is_none());
    model.request_removal(0);
    assert!(model.confirmation(&[]).is_some());
    model.cancel();
    assert!(model.confirm(&[]).is_none());
    model.request_removal(0);
    assert!(model.confirm(&[]).is_some());
}

#[test]
fn stash_actions_dispatch_save_apply_drop() {
    let stashes = vec![stash(0), stash(1)];
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Stashes);
    let listed = rows(model.body(&stashes));
    assert_eq!(listed.len(), EXPECTED_STASHES);
    assert!(matches!(model.body(&[]), ManagementBody::Notice(_)));
    fill(&mut model, &["  note "]);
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
    let (controls, listed) = health(model.body(&[]));
    assert_eq!(controls.label, copy::HEALTH_CONTROLS);
    assert_eq!(listed.len(), EXPECTED_HEALTH_ROWS);
    assert_eq!(listed[0].status, copy::HEALTH_STALE);
    assert!(listed[1].status.contains(copy::HEALTH_PROTECTED));
    for row in &listed {
        assert_eq!(row.age, copy::age_days(40));
        assert_eq!(row.ahead, "1");
        assert_eq!(row.behind, "2");
        assert_eq!(row.debt, copy::UNKNOWN_VALUE);
    }
    assert!(!listed.iter().flat_map(|row| &row.actions).any(|(action, _)| matches!(
        action,
        ManagementAction::RemoveBranch(_) | ManagementAction::ToggleHealthSelection(_)
    )));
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
        verdict: BranchHygieneVerdict::Landed {
            evidence: BranchLandedEvidence {
                equivalence: BranchContentEquivalence::Reachable,
                base_tip_oid: OID.to_owned(),
                matched: Vec::new(),
            },
        },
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
    let (_, listed) = health(model.body(&[]));
    let removable: Vec<_> = listed
        .iter()
        .filter(|row| {
            row.actions
                .iter()
                .any(|(action, _)| matches!(action, ManagementAction::RemoveBranch(_)))
        })
        .collect();
    assert_eq!(listed.len(), EXPECTED_HEALTH_ROWS);
    assert_eq!(removable.len(), EXPECTED_REMOVABLE);
    assert!(
        removable[0]
            .actions
            .iter()
            .any(|(action, _)| matches!(action, ManagementAction::RemoveBranch(0)))
    );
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

fn inspector_actions(
    presence: SubmodulePresence,
    checkout: SubmoduleCheckout,
) -> Vec<ManagementAction> {
    let mut model = submodule_model(presence.clone());
    model.set_inspection(SubmoduleInspection { entry: submodule_entry(presence), checkout });
    model.submodule_inspector().expect("inspector").actions.iter().map(|action| action.0).collect()
}

#[test]
fn submodule_init_is_offered_only_for_uninitialised_checkouts() {
    let has_init = |presence: SubmodulePresence| {
        inspector_actions(presence, SubmoduleCheckout::Missing)
            .contains(&ManagementAction::InitSubmodule(0))
    };
    assert!(has_init(SubmodulePresence::Missing));
    assert!(!has_init(SubmodulePresence::Present));
}

#[test]
fn submodule_lifecycle_actions_follow_what_the_engine_accepts() {
    let offered =
        |presence: SubmodulePresence| inspector_actions(presence, SubmoduleCheckout::Missing);
    assert_eq!(
        offered(SubmodulePresence::Missing),
        [ManagementAction::InitSubmodule(0), ManagementAction::RemoveSubmodule(0)]
    );
    assert_eq!(offered(SubmodulePresence::Empty), offered(SubmodulePresence::Missing));
    assert_eq!(
        offered(SubmodulePresence::Present),
        [
            ManagementAction::SyncSubmoduleUrl(0),
            ManagementAction::UpdateSubmodule(0),
            ManagementAction::RemoveSubmodule(0)
        ]
    );
    assert!(offered(SubmodulePresence::NotARepository).is_empty());
}

#[test]
fn submodule_open_is_offered_only_after_an_available_inspection() {
    let mut model = submodule_model(SubmodulePresence::Present);
    assert!(model.submodule_workdir(0).is_none());
    assert!(model.submodule_inspector().is_none());
    model.set_inspection(available_inspection());
    let inspector = model.submodule_inspector().expect("inspector");
    assert!(inspector.actions.iter().any(|action| action.0 == ManagementAction::OpenSubmodule(0)));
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
    let ManagementBody::Incomplete(listed) = subtree_model(Some(SUBTREE_REMOTE), false).body(&[])
    else {
        panic!("an incomplete listing keeps its rows behind the warning");
    };
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].label, SUBTREE_PREFIX);
    assert!(listed[0].detail.contains(copy::SUBTREE_NONE));
    assert!(matches!(listed[0].actions[0].0, ManagementAction::PullSubtree(0)));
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
    fill(&mut model, &[SUBTREE_PREFIX, SUBTREE_REMOTE, "v2"]);
    model.toggle_option();
    assert!(matches!(
        model.subtree_pull_plan(0).map(|plan| plan.operation),
        Ok(MutationOperation::PullSubtree { request })
            if request.remote_url == SUBTREE_REMOTE && request.git_ref == "v2" && request.squash
    ));
    fill(&mut model, &[SUBTREE_PREFIX, SUBTREE_REMOTE, "a b"]);
    assert!(matches!(model.subtree_pull_plan(0), Err(ManagementRefusal::SubtreeSpec)));
}

#[test]
fn subtree_pull_ignores_a_draft_that_names_another_prefix() {
    let mut model = subtree_model(Some(SUBTREE_REMOTE), true);
    model.toggle_option();
    for draft in [["vendor/other", SUBTREE_REMOTE, "v2"], ["", "", ""]] {
        fill(&mut model, &draft);
        assert!(
            matches!(
                model.subtree_pull_plan(0).map(|plan| plan.operation),
                Ok(MutationOperation::PullSubtree { request })
                    if request.remote_url == SUBTREE_REMOTE
                        && request.git_ref == "HEAD"
                        && !request.squash
            ),
            "{draft:?}"
        );
    }
}

#[test]
fn subtree_draft_follows_its_prefix_across_a_reload() {
    let entry = |prefix: &str| SubtreeEntry {
        prefix: prefix.to_owned(),
        split_commit: None,
        mainline_commit: None,
        remote_hint: Some(SUBTREE_REMOTE.to_owned()),
        last_sync_commit: OID.to_owned(),
    };
    let listing = |prefixes: &[&str]| {
        Listing::Listed(SubtreeListing {
            entries: prefixes.iter().map(|prefix| entry(prefix)).collect(),
            complete: true,
            malformed_count: 0,
        })
    };
    let mut model = subtree_model(Some(SUBTREE_REMOTE), true);
    assert!(matches!(model.draft_subtree(SubtreeMode::Pull, 0), Ok(true)));
    model.set_subtrees(listing(&["vendor/other", SUBTREE_PREFIX]));
    assert!(matches!(
        model.submit_subtree(),
        Ok(SubtreeSubmission::Mutate(ManagementPlan {
            operation: MutationOperation::PullSubtree { request },
            ..
        })) if request.prefix == SUBTREE_PREFIX
    ));
    model.set_subtrees(listing(&["vendor/other"]));
    assert!(matches!(model.submit_subtree(), Err(ManagementRefusal::SubtreeIndex)));
}

#[test]
fn add_subtree_needs_a_prefix_and_a_remote_and_takes_an_optional_ref() {
    let mut model = subtree_model(None, true);
    for draft in [["", "", ""], [SUBTREE_PREFIX, "", ""], ["a b", SUBTREE_REMOTE, ""]] {
        fill(&mut model, &draft);
        assert!(matches!(model.add_subtree(), Err(ManagementRefusal::SubtreeSpec)), "{draft:?}");
    }
    fill(&mut model, &[SUBTREE_PREFIX, SUBTREE_REMOTE, ""]);
    assert!(matches!(
        model.add_subtree().map(|plan| plan.operation),
        Ok(MutationOperation::AddSubtree { request })
            if request.prefix == SUBTREE_PREFIX
                && request.remote_url == SUBTREE_REMOTE
                && request.git_ref == "HEAD"
                && !request.squash
    ));
    fill(&mut model, &[SUBTREE_PREFIX, SUBTREE_REMOTE, "main"]);
    model.toggle_option();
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

fn remote_model(fields: &[&str]) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.set_remotes(vec![remote("origin"), remote("upstream")]);
    model.open(ManagementTab::Remotes);
    fill(&mut model, fields);
    model
}

#[test]

fn the_remote_tab_is_listed_with_an_input() {
    let tabs = ManagementTab::ALL;
    assert_eq!(
        tabs,
        [
            ManagementTab::Worktrees,
            ManagementTab::Stashes,
            ManagementTab::Submodules,
            ManagementTab::Subtrees,
            ManagementTab::BranchHealth,
            ManagementTab::Remotes,
            ManagementTab::TeamDocuments,
        ]
    );
    assert!(ManagementTab::Remotes.input().is_some());
    let slugs: std::collections::BTreeSet<&str> = tabs.iter().map(|tab| tab.slug()).collect();
    assert_eq!(slugs.len(), tabs.len());
}

#[test]

fn create_branch_plans_a_branch_at_the_sha_and_refuses_an_empty_name() {
    let mut model = ManagementModel::default();
    model.open_branch_form("abc123".to_owned());
    assert_eq!(model.create_branch("abc123").unwrap_err(), ManagementRefusal::EmptyName);
    fill(&mut model, &["  feature/login  "]);
    let plan = model.create_branch("abc123").expect("plan");
    let MutationOperation::CreateBranch { request } = plan.operation else {
        panic!("expected create branch");
    };
    assert_eq!(
        request,
        BranchCreateRequest {
            branch_name: "feature/login".to_owned(),
            start_point: "abc123".to_owned()
        }
    );
}

#[test]

fn create_branch_starts_at_the_given_start_point() {
    let start_of = |model: &ManagementModel, start: &str| {
        let plan = model.create_branch(start).expect("plan");
        let MutationOperation::CreateBranch { request } = plan.operation else {
            panic!("expected create branch");
        };
        request.start_point
    };
    let mut model = ManagementModel::default();
    model.open_branch_form("abc123".to_owned());
    fill(&mut model, &["topic"]);
    assert_eq!(start_of(&model, "abc123"), "abc123");
    assert_eq!(start_of(&model, "def456"), "def456");
}

#[test]

fn the_branch_form_opens_with_an_empty_name_and_closes() {
    let mut model = ManagementModel::default();
    fill(&mut model, &["stale"]);
    model.open_branch_form("abc123".to_owned());
    assert!(model.branch_form_open());
    assert_eq!(model.drafts()[0], "");
    assert_eq!(model.focused_field(), Some(0));
    model.close_branch_form();
    assert!(!model.branch_form_open());
}

#[test]

fn add_remote_needs_exactly_a_name_and_a_url() {
    for draft in
        [["", ""], ["origin", ""], ["", "https://host/a.git"], ["a b", "https://host/a.git"]]
    {
        assert_eq!(
            remote_model(&draft).add_remote().unwrap_err(),
            ManagementRefusal::RemoteSpec,
            "{draft:?}"
        );
    }
    let plan = remote_model(&["mirror", "https://host/m.git"]).add_remote().expect("plan");
    assert!(matches!(
        plan.operation,
        MutationOperation::AddRemote { name, url }
            if name == "mirror" && url == "https://host/m.git"
    ));
}

#[test]

fn remote_rows_offer_rename_and_confirmed_removal() {
    let model = remote_model(&["fork"]);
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
    assert_eq!(remote_model(&[""]).rename_remote(0).unwrap_err(), ManagementRefusal::RemoteName);
    assert_eq!(remote_model(&["a b"]).rename_remote(0).unwrap_err(), ManagementRefusal::RemoteName);
    let mut removing = remote_model(&[""]);
    removing.request_remote_removal(0);
    assert_eq!(removing.confirmation(&[]).map(|text| text.title), Some(copy::REMOVE_REMOTE_TITLE));
    assert!(matches!(
        removing.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveRemote { name }) if name == "origin"
    ));
}

#[test]

fn closing_the_panel_keeps_the_remotes_for_the_next_open() {
    let mut model = remote_model(&[""]);
    model.close();
    model.open(ManagementTab::Remotes);
    assert_eq!(rows(model.body(&[])).len(), 2);
}

#[test]
fn closing_the_panel_keeps_the_seeded_listings_for_the_next_open() {
    let mut submodules = submodule_model(SubmodulePresence::Missing);
    let mut subtrees = subtree_model(None, true);
    let cases =
        [(&mut submodules, ManagementTab::Submodules), (&mut subtrees, ManagementTab::Subtrees)];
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
        (ManagementTab::Submodules, copy::SUBMODULE_EMPTY),
        (ManagementTab::Subtrees, copy::SUBTREE_EMPTY),
    ];
    for (tab, notice) in cases {
        model.open(tab);
        assert!(matches!(model.body(&[]), ManagementBody::Notice(line) if line == notice));
    }
    assert!(matches!(model.worktree_listing_state(), Some(Listing::Unavailable(_))));
}

const PURGE_REPOSITORY: &str = "/work/secrets-repo";
const PURGE_FINGERPRINT: &str = "plan-1";
const PURGE_BLOB_PATHS: [&str; 3] = [".env", "dump.sql", "big.bin"];

fn purge_model(paths: &str) -> HistoryPurgeModel {
    let mut model = HistoryPurgeModel::default();
    model.open();
    model.set_text(PurgeField::Paths, paths.to_owned());
    model
}

fn purge_report(fingerprint: Option<&str>) -> PurgeReport {
    PurgeReport {
        purge_id: "purge-1".to_owned(),
        plan_fingerprint: fingerprint.map(str::to_owned),
        commits_scanned: 10,
        commits_rewritten: 4,
        commits_dropped: 1,
        blobs_removed: 2,
        removed_path_count: 0,
        removed_paths: Vec::new(),
        blobs_redacted: 0,
        refs_updated: Vec::new(),
        signatures_dropped: 0,
        remotes_containing: Vec::new(),
    }
}

fn purge_blob(path: &str) -> LargeHistoryBlob {
    LargeHistoryBlob {
        path: path.to_owned(),
        oid: "a".repeat(40),
        size_bytes: 1024,
        first_commit: "b".repeat(40),
        last_commit: "c".repeat(40),
        at_head: false,
        retained_at_head: false,
    }
}

fn purge_manifest(id: &str) -> PurgeManifest {
    PurgeManifest {
        purge_id: id.to_owned(),
        refs: Vec::new(),
        request: HistoryPurgeModel::default().request(true),
        timestamp_unix_seconds: 0,
        signed_commit_count: 0,
    }
}

fn previewed(paths: &str) -> HistoryPurgeModel {
    let mut model = purge_model(paths);
    model.start_preview().expect("preview request");
    model.finish_preview(purge_report(Some(PURGE_FINGERPRINT)));
    model
}

#[test]
fn purge_request_classifies_paths_secrets_refs_and_flags() {
    let mut model = purge_model(".env\n  secrets/  \n**/*.pem\n\n");
    model.set_text(PurgeField::Secrets, "hunter2\n".to_owned());
    let request = model.request(true);
    assert_eq!(request.paths.len(), 3);
    assert_eq!(request.paths[0], PathMatcher::Exact { path: b".env".to_vec() });
    assert_eq!(request.paths[1], PathMatcher::Directory { path: b"secrets".to_vec() });
    assert_eq!(request.paths[2], PathMatcher::Glob { pattern: b"**/*.pem".to_vec() });
    assert_eq!(request.replace_text, vec![SecretPattern::Literal { bytes: b"hunter2".to_vec() }]);
    assert_eq!(request.refs, RefScope::All);
    assert_eq!(request.prune_empty, PruneEmpty::Drop);
    assert!(request.dry_run);
    assert!(request.expected_plan_fingerprint.is_none());
    model.toggle_all_refs();
    model.set_text(PurgeField::Refs, "refs/heads/main\nrefs/tags/v1\n".to_owned());
    model.toggle_keep_empty();
    model.toggle_gitignore();
    let request = model.request(false);
    assert_eq!(
        request.refs,
        RefScope::Explicit { refs: vec!["refs/heads/main".to_owned(), "refs/tags/v1".to_owned()] }
    );
    assert_eq!(request.prune_empty, PruneEmpty::Keep);
    assert!(request.add_to_gitignore);
    assert!(!request.dry_run);
}

#[test]
fn purge_preview_refuses_missing_input_refs_and_a_second_run() {
    let mut empty = HistoryPurgeModel::default();
    assert_eq!(empty.start_preview().unwrap_err(), PurgeRefusal::NoInput);
    let mut no_refs = purge_model(".env");
    no_refs.toggle_all_refs();
    assert_eq!(no_refs.start_preview().unwrap_err(), PurgeRefusal::NoRefs);
    assert_eq!(no_refs.start_size_audit().unwrap_err(), PurgeRefusal::NoRefs);
    let mut busy = purge_model(".env");
    assert!(busy.start_preview().is_ok());
    assert!(busy.busy());
    assert_eq!(busy.start_preview().unwrap_err(), PurgeRefusal::Busy);
    busy.fail();
    assert!(!busy.busy());
    let refusals = [
        PurgeRefusal::NoName,
        PurgeRefusal::NoInput,
        PurgeRefusal::NoRefs,
        PurgeRefusal::Busy,
        PurgeRefusal::NotPreviewed,
        PurgeRefusal::NameMismatch,
        PurgeRefusal::NotConfirmed,
        PurgeRefusal::NoPurge,
    ];
    let lines: std::collections::BTreeSet<&str> =
        refusals.iter().map(|refusal| refusal.line()).collect();
    assert_eq!(lines.len(), refusals.len());
}

#[test]
fn purge_run_needs_a_preview_and_the_typed_repository_name() {
    let repository = Path::new(PURGE_REPOSITORY);
    assert_eq!(repository_name(repository), Some("secrets-repo"));
    let mut unpreviewed = purge_model(".env");
    assert_eq!(unpreviewed.start_run(repository).unwrap_err(), PurgeRefusal::NotPreviewed);
    let mut model = previewed(".env");
    assert_eq!(model.step(), PurgeStep::Preview);
    assert!(!model.can_run(repository));
    assert_eq!(model.start_run(repository).unwrap_err(), PurgeRefusal::NameMismatch);
    model.set_text(PurgeField::Confirm, "other".to_owned());
    assert!(!model.can_run(repository));
    model.set_text(PurgeField::Confirm, " secrets-repo ".to_owned());
    assert!(model.can_run(repository));
    let request = model.start_run(repository).expect("confirmed run");
    assert!(!request.dry_run);
    assert_eq!(request.expected_plan_fingerprint.as_deref(), Some(PURGE_FINGERPRINT));
    assert_eq!(model.start_run(repository).unwrap_err(), PurgeRefusal::Busy);
    model.finish_run(purge_report(None));
    assert_eq!(model.step(), PurgeStep::Result);
    assert_eq!(model.result().map(|report| report.purge_id.as_str()), Some("purge-1"));
    assert!(model.preview().is_none());
}

#[test]
fn purge_preview_without_a_fingerprint_cannot_run() {
    let repository = Path::new(PURGE_REPOSITORY);
    let mut model = purge_model(".env");
    model.start_preview().expect("preview request");
    model.finish_preview(purge_report(None));
    model.set_text(PurgeField::Confirm, "secrets-repo".to_owned());
    assert!(!model.can_run(repository));
    assert_eq!(model.start_run(repository).unwrap_err(), PurgeRefusal::NotPreviewed);
}

#[test]
fn purge_going_back_discards_the_preview_and_unlocks_editing() {
    let mut model = previewed(".env");
    model.set_text(PurgeField::Paths, "changed".to_owned());
    assert_eq!(model.text(PurgeField::Paths), ".env");
    model.back();
    assert_eq!(model.step(), PurgeStep::Select);
    assert!(model.preview().is_none());
    model.set_text(PurgeField::Paths, "changed".to_owned());
    assert_eq!(model.text(PurgeField::Paths), "changed");
    model.set_text(PurgeField::Confirm, "ignored".to_owned());
    assert!(model.text(PurgeField::Confirm).is_empty());
}

#[test]
fn purge_size_audit_selection_appends_unique_paths_only() {
    let mut model = purge_model(".env\n");
    assert_eq!(model.start_size_audit().expect("audit scope"), RefScope::All);
    assert_eq!(model.start_size_audit().unwrap_err(), PurgeRefusal::Busy);
    assert_eq!(model.size(), &SizeAudit::Loading);
    let blobs: Vec<LargeHistoryBlob> =
        PURGE_BLOB_PATHS.iter().map(|path| purge_blob(path)).collect();
    assert_eq!(blobs.len(), PURGE_BLOB_PATHS.len());
    model.set_size(HistorySizeOutcome::Ready(HistorySizeReport {
        schema_version: 2,
        snapshot: "snap".to_owned(),
        blobs,
        estimated_reclaimable_bytes: 3072,
    }));
    model.toggle_blob(0);
    model.toggle_blob(1);
    model.toggle_blob(PURGE_BLOB_PATHS.len());
    assert_eq!(model.selected_blob_count(), 2);
    model.toggle_blob(0);
    model.toggle_blob(0);
    assert!(model.blob_selected(0));
    model.apply_blobs();
    assert_eq!(model.text(PurgeField::Paths), ".env\ndump.sql\n");
    assert_eq!(model.selected_blob_count(), 0);
}

#[test]
fn purge_unavailable_size_audit_is_a_typed_state() {
    let mut model = purge_model(".env");
    model.start_size_audit().expect("audit scope");
    model.set_size(HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::ScanLimit });
    assert_eq!(model.size(), &SizeAudit::Unavailable);
    model.toggle_blob(0);
    assert_eq!(model.selected_blob_count(), 0);
    model.start_size_audit().expect("audit again");
    model.fail_size_audit();
    assert_eq!(model.size(), &SizeAudit::Idle);
}

#[test]
fn purge_finalize_needs_confirmation_and_a_known_purge() {
    let mut model = purge_model(".env");
    assert_eq!(model.start_undo(PurgeTarget::Previous(0)).unwrap_err(), PurgeRefusal::NoPurge);
    assert_eq!(model.start_finalize(PurgeTarget::Result).unwrap_err(), PurgeRefusal::NotConfirmed);
    model.set_previous(vec![purge_manifest("older"), purge_manifest("oldest")]);
    assert_eq!(model.previous().map(<[PurgeManifest]>::len), Some(2));
    model.toggle_finalize_confirmed();
    assert_eq!(model.start_finalize(PurgeTarget::Result).unwrap_err(), PurgeRefusal::NoPurge);
    assert_eq!(model.start_finalize(PurgeTarget::Previous(2)).unwrap_err(), PurgeRefusal::NoPurge);
    assert_eq!(model.start_finalize(PurgeTarget::Previous(1)).expect("finalize"), "oldest");
    assert_eq!(model.start_undo(PurgeTarget::Previous(0)).unwrap_err(), PurgeRefusal::Busy);
    model.finish_housekeeping();
    assert!(!model.busy());
    assert!(!model.finalize_confirmed());
    assert!(model.previous().is_none());
}

#[test]
fn purge_undo_targets_the_result_or_a_listed_purge() {
    let mut model = previewed(".env");
    model.set_text(PurgeField::Confirm, "secrets-repo".to_owned());
    model.start_run(Path::new(PURGE_REPOSITORY)).expect("run");
    model.finish_run(purge_report(None));
    assert_eq!(model.start_undo(PurgeTarget::Result).expect("undo result"), "purge-1");
    model.fail();
    model.set_previous(vec![purge_manifest("listed")]);
    assert_eq!(model.start_undo(PurgeTarget::Previous(0)).expect("undo listed"), "listed");
}

#[test]
fn purge_closing_resets_unless_a_purge_is_running() {
    let mut idle = previewed(".env");
    idle.close();
    assert!(!idle.is_open());
    assert!(idle.text(PurgeField::Paths).is_empty());
    assert_eq!(idle.step(), PurgeStep::Select);
    let mut running = purge_model(".env");
    running.start_preview().expect("preview request");
    running.close();
    assert!(!running.is_open());
    assert!(running.busy());
    assert_eq!(running.text(PurgeField::Paths), ".env");
}

#[test]
fn purge_job_ids_differ_per_background_job() {
    let first = purge_job_id(1);
    let second = purge_job_id(2);
    assert_ne!(first, second);
    assert_eq!(first.sequence, second.sequence);
    assert!(first.query_key.ends_with('1'));
}

#[test]
fn purge_multiline_fields_are_everything_but_the_confirmation() {
    let fields = [PurgeField::Paths, PurgeField::Refs, PurgeField::Secrets, PurgeField::Confirm];
    let multiline: Vec<bool> = fields.iter().map(|field| field.multiline()).collect();
    assert_eq!(multiline, vec![true, true, true, false]);
}

const OTHER_OID: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn history_node(sha: &str) -> shared_types::CommitNode {
    let author = shared_types::Signature {
        name: "Ada".to_owned(),
        email: "ada@example.test".to_owned(),
        timestamp: 0,
        offset_minutes: 0,
    };
    shared_types::CommitNode {
        sha: sha.to_owned(),
        parents: Vec::new(),
        committer: author.clone(),
        author,
        summary: "subject".to_owned(),
        body: None,
    }
}

#[test]
fn submodule_checkout_targets_the_selected_commit_after_confirmation() {
    let mut model = submodule_model(SubmodulePresence::Present);
    model.set_inspection(available_inspection());
    model.history_mut().set(vec![history_node(OID), history_node(OTHER_OID)], false);
    assert!(!model.can_checkout(0));
    model.request_submodule_checkout(0);
    assert!(model.confirmation(&[]).is_none());
    assert!(model.history_mut().select(0));
    assert!(!model.can_checkout(0));
    assert!(model.history_mut().select(1));
    assert!(model.can_checkout(0));
    model.request_submodule_checkout(0);
    assert_eq!(
        model.confirmation(&[]).map(|text| text.title),
        Some(copy::CHECKOUT_SUBMODULE_TITLE)
    );
    match model.confirm(&[]).map(|plan| plan.operation) {
        Some(MutationOperation::CheckoutSubmoduleCommit { commit_oid, .. }) => {
            assert_eq!(commit_oid, OTHER_OID)
        }
        other => panic!("unexpected plan {other:?}"),
    }
}

#[test]
fn refused_submodule_inspection_shows_the_reason_text() {
    let mut model = submodule_model(SubmodulePresence::Present);
    model.set_inspection(SubmoduleInspection {
        entry: submodule_entry(SubmodulePresence::Present),
        checkout: SubmoduleCheckout::Refused {
            reason: shared_types::SubmoduleRefusal::PathIsSymlink,
        },
    });
    let reason = model.submodule_inspector().expect("inspector").unavailable.expect("reason");
    assert!(reason.contains(git_engine::submodule_refusal_text(
        shared_types::SubmoduleRefusal::PathIsSymlink
    )));
}

#[test]
fn purge_report_paths_escape_controls_and_bidi_and_count_unlisted_paths() {
    let mut report = purge_report(None);
    report.removed_paths = vec!["secret\n\t\r\u{1b}\u{202e}.env".to_owned()];
    report.removed_path_count = 3;
    let (heading, paths) = copy::history_purge_paths(&report).expect("matched paths");
    assert_eq!(heading, copy::HISTORY_PURGE_MATCHED_PATHS);
    assert_eq!(paths, ["secret\\n\\t\\r\\u{1b}\\u{202e}.env", "and 2 more"]);
    report.removed_paths.clear();
    report.removed_path_count = 0;
    assert!(copy::history_purge_paths(&report).is_none());
}
