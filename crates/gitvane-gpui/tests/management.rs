use std::path::Path;

use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ConsequenceRead, HealthTableRow, HistoryPurgeModel, Listing, ManagementAction, ManagementBody,
    ManagementModel, ManagementRefusal, ManagementTab, PurgeField, PurgeRefusal, PurgeStep,
    PurgeTarget, SubmodulePage, SubtreeMode, TerminalFolder, mutation_unavailable_reason,
    remove_worktree_plan, repository_name, worktree_entries,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::history_purge::{
    PathMatcher, PruneEmpty, PurgeManifest, PurgeReport, RefScope, SecretPattern,
};
use shared_types::{
    BranchContentEquivalence, BranchHealthReason, BranchHealthReport, BranchHealthRow,
    BranchHygieneEntry, BranchHygieneReport, BranchHygieneVerdict, BranchLandedEvidence,
    RemoteEntry, RepositoryUnavailableReason, StashEntry, SubmoduleCheckout, SubmoduleDirty,
    SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection, SubmoduleListing,
    SubmoduleMetadata, SubmodulePin, SubmodulePresence, SubtreeEntry, SubtreeListing, Worktree,
    WorktreeUnavailableReason,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::transport::TransportOperation;

use crate::support;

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
        branch_name: Some("feature".to_owned()),
        head_oid: Some(OID.to_owned()),
        locked,
        prunable,
        unavailable_reason: missing.then_some(WorktreeUnavailableReason::Missing),
        ..support::bare_worktree(path)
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
    let mut entries = worktree_entries(
        &listed,
        Some(&leases),
        true,
        &[],
        &Default::default(),
        &Default::default(),
    );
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

fn terminal_in(path: &str) -> TerminalFolder {
    TerminalFolder { path: path.into(), programs: vec!["cargo".to_owned()] }
}

#[test]
fn removing_a_worktree_with_an_open_terminal_says_that_the_terminal_closes() {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Worktrees);
    model.set_worktrees(Listing::Listed(vec![worktree("/work/a", false, false, false)]));
    model.set_leases(Listing::Listed(Vec::new()));
    model.request_removal(0);
    assert!(model.consequence_view().lines.is_empty());

    model.set_terminal_folders(vec![terminal_in("/work/a")], Default::default());

    let line = copy::removal_closes_terminal(&["cargo".to_owned()]);
    assert_eq!(model.consequence_view().lines, [line]);
    assert_eq!(model.removal_path(), Some("/work/a".into()));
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
    let check = model.request_drop(1, &stashes).expect("check");
    assert!(model.consequence_view().reserves_space);
    assert!(model.pending_blocked(), "no drop before the preview answers");
    let failed = ConsequenceRead::Failed { checks_remote: false };
    model.set_consequence(&check.subject, check.generation, failed);
    let answered = model.consequence_view();
    assert!(answered.confirmable && answered.reserves_space);
    assert_eq!(answered.lines, [copy::COMMON_WHAT_WOULD_BE_LOST_COULD_NOT.as_str()]);
    assert!(model.confirmation(&stashes).is_some());
    assert!(matches!(
        model.confirm(&stashes).map(|plan| plan.operation),
        Some(MutationOperation::DropStash { .. })
    ));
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
    let check = model.request_branch_removal(0).expect("check");
    model.set_consequence(&check.subject, check.generation, ConsequenceRead::Unchecked);
    let confirmation = model.confirmation(&[]);
    assert_eq!(confirmation.map(|text| text.title), Some(copy::REMOVE_BRANCH_TITLE.as_str()));
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveBranchAndWorktree { .. })
    ));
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
        address_base: None,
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
        update_disabled: false,
    }
}

fn inspector_actions(
    presence: SubmodulePresence,
    checkout: SubmoduleCheckout,
) -> Vec<ManagementAction> {
    let mut model = submodule_model(presence.clone());
    let entry = submodule_entry(presence);
    model.set_inspection(SubmoduleInspection { entry, checkout, update_disabled: false });
    model.submodule_inspector().expect("inspector").actions.iter().map(|action| action.0).collect()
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
fn submodule_removal_needs_confirmation() {
    let mut model = submodule_model(SubmodulePresence::Present);
    assert!(model.confirmation(&[]).is_none());
    model.request_submodule_removal(0);
    assert_eq!(
        model.confirmation(&[]).map(|text| text.title),
        Some(copy::REMOVE_SUBMODULE_TITLE.as_str())
    );
    model.cancel();
    assert!(model.confirm(&[]).is_none());
    model.request_submodule_removal(0);
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveSubmodule { .. })
    ));
}

fn subtree_listing(hint: Option<&str>, complete: bool) -> Listing<SubtreeListing> {
    Listing::Listed(SubtreeListing {
        entries: vec![SubtreeEntry {
            prefix: SUBTREE_PREFIX.to_owned(),
            split_commit: None,
            mainline_commit: None,
            remote_hint: hint.map(str::to_owned),
            last_sync_commit: OID.to_owned(),
        }],
        complete,
        malformed_count: 0,
    })
}

fn subtree_model(hint: Option<&str>, complete: bool) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.open(ManagementTab::Subtrees);
    model.set_subtrees(subtree_listing(hint, complete));
    model
}

#[test]
fn subtree_pull_plans_the_recorded_remote_and_refuses_without_one() {
    let plan = subtree_model(Some(SUBTREE_REMOTE), true).subtree_pull_plan(0);
    assert!(matches!(
        plan.map(|plan| plan.request),
        Ok(TransportOperation::PullSubtree { request })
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
fn subtree_pull_ignores_a_draft_that_names_another_prefix() {
    let mut model = subtree_model(Some(SUBTREE_REMOTE), true);
    model.toggle_option();
    for draft in [["vendor/other", SUBTREE_REMOTE, "v2"], ["", "", ""]] {
        fill(&mut model, &draft);
        assert!(
            matches!(
                model.subtree_pull_plan(0).map(|plan| plan.request),
                Ok(TransportOperation::PullSubtree { request })
                    if request.remote_url == SUBTREE_REMOTE
                        && request.git_ref == "HEAD"
                        && !request.squash
            ),
            "{draft:?}"
        );
    }
}

fn remote(name: &str) -> RemoteEntry {
    RemoteEntry {
        name: name.to_owned(),
        sanitized_url: format!("https://host/{name}.git"),
        for_pull_request: false,
    }
}

fn remote_model(fields: &[&str]) -> ManagementModel {
    let mut model = ManagementModel::default();
    model.set_remotes(vec![remote("origin"), remote("upstream")]);
    model.open(ManagementTab::Remotes);
    fill(&mut model, fields);
    model
}

#[test]
fn an_edited_remote_changes_its_address_before_its_name() {
    let mut model = remote_model(&[]);
    model.set_remotes(vec![remote("origin")]);
    model.edit_remote(0).expect("form");
    assert!(model.submit_remote().expect("unchanged").operations.is_empty());
    fill(&mut model, &["upstream", "https://host/moved.git"]);
    let operations = model.submit_remote().expect("changed").operations;
    assert!(matches!(
        operations.as_slice(),
        [
            MutationOperation::SetRemoteUrl { name, url },
            MutationOperation::RenameRemote { old_name, new_name },
        ] if name == "origin"
            && url == "https://host/moved.git"
            && old_name == "origin"
            && new_name == "upstream"
    ));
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
        (ManagementTab::Submodules, copy::SUBMODULE_EMPTY.as_str()),
        (ManagementTab::Subtrees, copy::SUBTREE_EMPTY.as_str()),
    ];
    for (tab, notice) in cases {
        model.open(tab);
        assert!(matches!(model.body(&[]), ManagementBody::Notice(line) if line == notice));
    }
    assert!(matches!(model.worktree_listing_state(), Some(Listing::Unavailable(_))));
}

const PURGE_REPOSITORY: &str = "/work/secrets-repo";
const PURGE_FINGERPRINT: &str = "plan-1";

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

fn purge_manifest(id: &str) -> PurgeManifest {
    PurgeManifest {
        purge_id: id.to_owned(),
        refs: Vec::new(),
        request: HistoryPurgeModel::default().request(true),
        timestamp_unix_seconds: 0,
        signed_commit_count: 0,
        replaces_text: Some(false),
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
    model.history.set(SubmodulePage {
        nodes: vec![history_node(OID), history_node(OTHER_OID)],
        more: false,
        refs: Listing::Listed(Vec::new()),
    });
    assert!(!model.can_checkout(0));
    model.request_submodule_checkout(0);
    assert!(model.confirmation(&[]).is_none());
    assert!(model.history.select(0));
    assert!(!model.can_checkout(0));
    assert!(model.history.select(1));
    assert!(model.can_checkout(0));
    model.request_submodule_checkout(0);
    assert_eq!(
        model.confirmation(&[]).map(|text| text.title),
        Some(copy::CHECKOUT_SUBMODULE_TITLE.as_str())
    );
    let listing = |entry: SubmoduleEntry| {
        let other = SubmoduleEntry { path: "newer".to_owned(), ..entry.clone() };
        Listing::Listed(SubmoduleListing {
            entries: vec![other, entry],
            truncation: None,
            issues: Vec::new(),
            address_base: None,
        })
    };
    model.set_submodules(listing(submodule_entry(SubmodulePresence::Present)));
    match model.confirm(&[]).map(|plan| plan.operation) {
        Some(MutationOperation::CheckoutSubmoduleCommit { submodule_path, commit_oid }) => {
            assert_eq!(submodule_path, SUBMODULE_PATH);
            assert_eq!(commit_oid, OTHER_OID)
        }
        other => panic!("unexpected plan {other:?}"),
    }

    model.request_submodule_checkout(1);
    assert!(model.has_pending());
    model.set_submodules(listing(submodule_entry(SubmodulePresence::Missing)));
    assert!(!model.has_pending(), "a changed entry drops its pending checkout");
}

#[test]
fn purge_report_paths_escape_controls_and_bidi_and_count_unlisted_paths() {
    let mut report = purge_report(None);
    report.removed_paths = vec!["secret\n\t\r\u{1b}\u{202e}.env".to_owned()];
    report.removed_path_count = 3;
    let (heading, paths) = copy::history_purge_paths(&report).expect("matched paths");
    assert_eq!(heading, copy::COMMON_MATCHED_PATHS.as_str());
    assert_eq!(paths, ["secret\\n\\t\\r\\u{1b}\\u{202e}.env", "and 2 more"]);
    report.removed_paths.clear();
    report.removed_path_count = 0;
    assert!(copy::history_purge_paths(&report).is_none());
}

const PURGE_SIZE_SAMPLE_BYTES: u64 = 41_943_040;

#[test]
fn history_purge_size_text_excludes_head_and_uses_a_scaled_unit() {
    let estimate = copy::history_purge_size_estimate(PURGE_SIZE_SAMPLE_BYTES);
    assert!(!estimate.contains("41943040 bytes"), "{estimate}");
    assert!(estimate.contains("40.0 MiB"), "{estimate}");
    assert!(estimate.to_lowercase().contains("head"), "{estimate}");

    let row = copy::history_purge_size_row(
        PURGE_SIZE_SAMPLE_BYTES,
        copy::HISTORY_PURGE_HISTORY_ONLY.as_str(),
        "a5c4f6c",
        "0a05298",
    );
    assert!(!row.contains("41943040 bytes"), "{row}");
    assert!(row.contains("40.0 MiB"), "{row}");
}

#[test]
fn a_pending_removal_keeps_its_subject_when_the_list_is_reloaded() {
    let named = |index: usize, oid: &str| StashEntry { oid: oid.to_owned(), ..stash(index) };
    let mut model = remote_model(&[]);
    let check = model.request_drop(1, &[named(0, "first"), named(1, "second")]).expect("check");
    model.set_consequence(&check.subject, check.generation, ConsequenceRead::Unchecked);
    let shifted = [named(0, "newer"), named(1, "first"), named(2, "second")];
    model.retire_pending(&shifted);
    assert!(matches!(
        model.confirm(&shifted).map(|plan| plan.operation),
        Some(MutationOperation::DropStash { request })
            if request.index == 2 && request.oid == "second"
    ));

    model.request_remote_removal(0);
    model.set_remotes(vec![remote("fork"), remote("origin")]);
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveRemote { name }) if name == "origin"
    ));

    model.request_remote_removal(0);
    model.set_remotes(vec![remote("origin")]);
    model.retire_pending(&[]);
    assert!(!model.has_pending());
}

#[test]
fn a_pending_submodule_removal_keeps_its_path_when_the_list_is_reloaded() {
    let listing = |paths: &[&str]| {
        Listing::Listed(SubmoduleListing {
            entries: paths
                .iter()
                .map(|path| SubmoduleEntry {
                    path: (*path).to_owned(),
                    ..submodule_entry(SubmodulePresence::Present)
                })
                .collect(),
            truncation: None,
            issues: Vec::new(),
            address_base: None,
        })
    };
    let mut model = submodule_model(SubmodulePresence::Present);
    model.set_submodules(listing(&["first", "second"]));
    model.request_submodule_removal(1);
    model.set_submodules(listing(&["newer", "first", "second"]));
    assert!(matches!(
        model.confirm(&[]).map(|plan| plan.operation),
        Some(MutationOperation::RemoveSubmodule { submodule_path }) if submodule_path == "second"
    ));

    model.request_submodule_removal(0);
    model.set_submodules(listing(&["first"]));
    assert!(!model.has_pending());
}

#[test]
fn an_untouched_trailer_address_is_signed_in_to_only_after_the_question_is_answered() {
    let trailer = "github.com@other.example:team/lib";
    let mut model = subtree_model(Some(trailer), true);
    assert_eq!(model.draft_subtree(SubtreeMode::Pull, 0), Ok(true));
    model.set_subtrees(subtree_listing(Some(SUBTREE_REMOTE), true));
    assert_eq!(model.draft_subtree(SubtreeMode::Pull, 0), Ok(false));
    let Ok(plan) = model.subtree_pull_plan(0) else { panic!("no plan") };
    let TransportOperation::PullSubtree { request } = &plan.request else { panic!("no pull") };
    assert_eq!(request.remote_url, trailer);
    assert!(!request.address_confirmed);
    assert!(matches!(model.request_subtree_address(plan), Ok(None)));
    let subject = model.confirmation(&[]).map(|text| text.subject).unwrap_or_default();
    assert!(subject.contains("Host: other.example"), "{subject}");
    assert!(subject.contains("User: github.com"), "{subject}");
    let answered = model.take_subtree_address().map(|plan| plan.request);
    assert!(matches!(
        answered,
        Some(TransportOperation::PullSubtree { request }) if request.address_confirmed
    ));
    fill(&mut model, &[SUBTREE_PREFIX, SUBTREE_REMOTE, "HEAD"]);
    assert!(matches!(
        model.subtree_pull_plan(0).map(|plan| plan.request),
        Ok(TransportOperation::PullSubtree { request }) if request.address_confirmed
    ));
}
