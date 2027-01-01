use crate::guarded_mutation_execution::execute_mutation;
use crate::guarded_mutation_execution::granted_fixture as fixture;
use shared_errors::{Error, MultiplanRejection};
use shared_types::{
    BranchCreateRequest, BranchDeleteRequest, BranchRenameRequest, CheckoutRequest, CommitRequest,
    DiffTarget, JobId, JobPhase, LocalCheckVerdict, LocalCommitOid, LocalMergeStrategy,
    LocalPullRequestId, MergeLocalPullRequestRequest, Signature, SubtreeAddRequest,
    SubtreePullRequest,
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use workspace_runtime::jobs::{GitOperationKind, GitScheduler};
use workspace_runtime::mutations::{MutationAdmission, MutationOperation, MutationResult};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{
    TransportAuthority, TransportOperation, execute_admitted_guarded_transport,
};

const DEADLINE: Duration = Duration::from_secs(5);
const SUBTREE_REVOKE_CHECKPOINT: usize = 6;
const SUBTREE_PREFIX: &str = "vendor/source";
const SUBTREE_FILE: &str = "source.txt";
const SUBTREE_AUTHOR: &str = "Runtime Test";
const SUBTREE_EMAIL: &str = "runtime@example.test";

#[tokio::test]
async fn generic_mutation_cannot_merge_a_local_pull_request() {
    let (_root, path, scope, scheduler) = fixture();
    let request = MergeLocalPullRequestRequest {
        repository_path: path.to_str().expect("repository path").to_owned(),
        id: LocalPullRequestId::new("local-pr"),
        strategy: LocalMergeStrategy::Merge,
        expected_head_oid: LocalCommitOid::new("head"),
        expected_base_oid: LocalCommitOid::new("base"),
        target_branch: "refs/heads/main".to_owned(),
        squash_message: None,
    };
    let result = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::MergeLocalPullRequest { request, checks: LocalCheckVerdict::Green },
        None,
    )
    .await;
    assert!(matches!(
        result,
        Err(Error::Multiplan { reason: MultiplanRejection::ApprovalRequired })
    ));
}

#[tokio::test]
async fn undoing_a_hard_reset_names_the_discarded_changes_to_bring_back() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree = base.tree().unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&base]).unwrap();
    std::fs::write(path.join("file.txt"), "not committed\n").unwrap();
    let request = shared_types::ResetRequest {
        branch_name: "main".to_owned(),
        target_oid: base.id().to_string(),
        target_expression: None,
        mode: shared_types::ResetMode::Hard,
        expected_oid: None,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
    };
    let reset = MutationOperation::ResetBranch { request };
    let reset =
        execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), reset, None).await.unwrap();
    let MutationResult::ResetBranch(reset) = reset else { panic!("{reset:?}") };
    let request = shared_types::UndoRequest {
        entry_id: None,
        expected_entry_oid: None,
        confirm_published: false,
    };
    let undo = MutationOperation::Undo { request };

    let undone = execute_mutation(scope, &scheduler, path, undo, None).await.unwrap();

    let MutationResult::Undo(outcome) = undone else { panic!("{undone:?}") };
    assert!(outcome.discard_id.is_some());
    assert_eq!(outcome.discard_id, reset.discard.discard_id);
}

#[tokio::test]
async fn bisect_step_refuses_a_worktree_path_outside_the_repository() {
    let (_root, path, scope, scheduler) = fixture();
    let outside = tempfile::tempdir().unwrap();
    let result = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::StepBisect {
            worktree_path: outside.path().to_str().unwrap().to_owned(),
            expected_commit_oid: "0".repeat(40),
            verdict: shared_types::bisect::BisectVerdict::Good,
        },
        None,
    )
    .await;
    assert!(result.is_err());
}

fn subtree_commit(repo: &git2::Repository, file: &str, body: &str) {
    let signature = git_fixtures::signature(SUBTREE_AUTHOR, SUBTREE_EMAIL);
    git_fixtures::commit_path(repo, file, body, file, &signature);
}

#[tokio::test]
async fn source_grant_revocation_during_subtree_fetch_stops_add_and_pull() {
    use agents::{LeaseService, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let (source_dir, source) = git_fixtures::repository();
    subtree_commit(&source, SUBTREE_FILE, "first\n");
    let source_path = source_dir.path().canonicalize().unwrap();
    let source_url = source_path.to_str().unwrap().to_owned();
    let scheduler = GitScheduler::new(Default::default()).unwrap();

    for pull in [false, true] {
        let (destination_dir, destination) = git_fixtures::repository();
        let mut config = destination.config().unwrap();
        config.set_str("user.name", SUBTREE_AUTHOR).unwrap();
        config.set_str("user.email", SUBTREE_EMAIL).unwrap();
        drop(config);
        subtree_commit(&destination, "root.txt", "root\n");
        let destination_path = destination_dir.path().canonicalize().unwrap();
        let destination_url = destination_path.to_str().unwrap();
        if pull {
            git_engine::add_subtree_with_remote(
                destination_url,
                &shared_types::SubtreeAddRequest {
                    prefix: SUBTREE_PREFIX.to_owned(),
                    remote_url: source_url.to_owned(),
                    git_ref: "HEAD".to_owned(),
                    squash: true,
                    address_confirmed: false,
                    configured_remote: None,
                },
                &git_engine::MissingCredentialSource,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| Ok(()),
            )
            .unwrap();
            subtree_commit(&source, SUBTREE_FILE, "second\n");
        }
        let original_head = destination.head().unwrap().target();
        let original_file = if pull {
            Some(std::fs::read(destination_path.join(SUBTREE_PREFIX).join(SUBTREE_FILE)).unwrap())
        } else {
            None
        };
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&destination_path).unwrap(),
                &destination_path,
                GrantSource::UserDialog,
            )
            .unwrap();
        let admission = Arc::new(scope.admit(&destination_path).unwrap());
        let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
        let gate: Arc<dyn MutationAdmission> =
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
        let operation = if pull {
            TransportOperation::PullSubtree {
                request: SubtreePullRequest {
                    prefix: SUBTREE_PREFIX.to_owned(),
                    remote_url: source_url.clone(),
                    git_ref: "HEAD".to_owned(),
                    squash: true,
                    address_confirmed: false,
                    configured_remote: None,
                },
            }
        } else {
            TransportOperation::AddSubtree {
                request: SubtreeAddRequest {
                    prefix: SUBTREE_PREFIX.to_owned(),
                    remote_url: source_url.clone(),
                    git_ref: "HEAD".to_owned(),
                    squash: true,
                    address_confirmed: false,
                    configured_remote: None,
                },
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let checkpoint_calls = Arc::clone(&calls);
        let rejected_source = source_path.clone();
        let authority = TransportAuthority::new(
            scope,
            admission,
            Arc::new(git_engine::MissingCredentialSource),
            crate::memory_key_vault::memory_vault(),
            workspace_runtime::app_data::app_data_dir().unwrap(),
        );
        let result = execute_admitted_guarded_transport(
            authority,
            &scheduler,
            operation,
            None,
            gate,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            move |_| {
                let call = checkpoint_calls.fetch_add(1, Ordering::SeqCst) + 1;
                if call >= SUBTREE_REVOKE_CHECKPOINT {
                    Err(Error::RepositoryNotInSession { path: Some(rejected_source.clone()) })
                } else {
                    Ok(())
                }
            },
        )
        .await;
        assert!(
            matches!(&result, Err(Error::RepositoryNotInSession { path: Some(path) }) if path == &source_path),
            "{result:?}"
        );
        assert!(calls.load(Ordering::SeqCst) >= SUBTREE_REVOKE_CHECKPOINT);
        assert_eq!(destination.head().unwrap().target(), original_head);
        match original_file {
            Some(bytes) => assert_eq!(
                std::fs::read(destination_path.join(SUBTREE_PREFIX).join(SUBTREE_FILE)).unwrap(),
                bytes
            ),
            None => assert!(!destination_path.join(SUBTREE_PREFIX).exists()),
        }
    }
}

fn branch_with_new_commit(repo: &git2::Repository, branch_name: &str) {
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(branch_name, &base, false).unwrap();
    let signature = git_fixtures::signature("Fixture", "fixture@example.test");
    git_fixtures::commit_child_tree(
        repo,
        Some(&format!("refs/heads/{branch_name}")),
        base.id(),
        &[("finished.txt", "finished\n")],
        "finished",
        &signature,
    );
}

#[tokio::test]
async fn merge_cleanup_mutation_deletes_only_the_merged_local_ref() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let refs_before: std::collections::BTreeSet<_> = repo
        .branches(Some(git2::BranchType::Local))
        .unwrap()
        .map(|branch| branch.unwrap().0.get().name().unwrap().to_owned())
        .collect();
    assert!(refs_before.len() >= 2);
    let result = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::StartMerge {
            revision: "finished".into(),
            no_ff: false,
            ff_only: false,
            message: None,
            cleanup: true,
        },
        None,
    )
    .await
    .unwrap();
    match result {
        MutationResult::StartMerge(outcome) if outcome.cleanup.branch_deleted => {}
        other => panic!("unexpected merge cleanup result: {other:?}"),
    }
    let refs_after: std::collections::BTreeSet<_> = repo
        .branches(Some(git2::BranchType::Local))
        .unwrap()
        .map(|branch| branch.unwrap().0.get().name().unwrap().to_owned())
        .collect();
    let cleaned_refs: Vec<_> = refs_before.difference(&refs_after).collect();
    assert!(!cleaned_refs.is_empty());
    assert_eq!(cleaned_refs, vec![&"refs/heads/finished".to_owned()]);
    let offenders: Vec<_> =
        cleaned_refs.iter().filter(|name| repo.find_reference(name).is_ok()).collect();
    assert!(offenders.is_empty());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_hook_rejection_preserves_branch_and_linked_worktree() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let linked = git_engine::add_worktree(
        path.to_str().unwrap(),
        "finished-worktree",
        "finished-worktree",
        "finished",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let path_text = path.to_str().unwrap();
    let candidate = git_engine::validate_merge_cleanup_branch(path_text, "finished").unwrap();
    git_engine::start_merge(
        path_text,
        "refs/heads/finished",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nif [ \"$1\" = prepared ]; then exit 1; fi\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert!(std::path::Path::new(&linked.worktree.path).is_dir());
    let linked_repo = git2::Repository::open(&linked.worktree.path).unwrap();
    assert_eq!(linked_repo.head().unwrap().name().unwrap(), "refs/heads/finished");
}

#[test]
fn hygiene_cleanup_removes_ignored_paths_while_general_cleanup_preserves_them() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let linked = git_engine::add_worktree(
        path.to_str().unwrap(),
        "finished-worktree",
        "finished-worktree",
        "finished",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let ignored = std::path::Path::new(&linked.worktree.path).join("private.env");
    let second_ignored = std::path::Path::new(&linked.worktree.path).join("backup.env");
    std::fs::write(repo.path().join("info/exclude"), "*.env\n").unwrap();
    std::fs::write(&ignored, "keep this secret\n").unwrap();
    std::fs::write(&second_ignored, "keep this too\n").unwrap();
    let path_text = path.to_str().unwrap();
    let candidate = git_engine::validate_merge_cleanup_branch(path_text, "finished").unwrap();
    git_engine::start_merge(
        path_text,
        "refs/heads/finished",
        true,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();

    let report = workspace_runtime::branch_hygiene::classify(path_text, "main").unwrap();
    assert!(!report.entries.is_empty());
    let finished = report.entries.iter().find(|entry| entry.branch_name == "finished").unwrap();
    assert!(matches!(finished.verdict, shared_types::BranchHygieneVerdict::Landed { .. }));
    let hygiene_condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(finished.verdict.clone()),
        include_ignored: true,
    };
    let error = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::WorktreeRemoveIgnored { count: 2, .. }));
    assert!(ignored.is_file());
    assert!(second_ignored.is_file());
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert!(git2::Repository::open(&linked.worktree.path).is_ok());

    let hygiene_result = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &hygiene_condition,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(hygiene_result.branch_deleted);
    assert_eq!(hygiene_result.worktree_removed, Some(linked.worktree.path.clone()));
    assert!(!ignored.exists());
    assert!(!second_ignored.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_preserves_untracked_file_created_by_reference_hook() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let linked = git_engine::add_worktree(
        path.to_str().unwrap(),
        "finished-worktree",
        "finished-worktree",
        "finished",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let path_text = path.to_str().unwrap();
    let candidate = git_engine::validate_merge_cleanup_branch(path_text, "finished").unwrap();
    git_engine::start_merge(
        path_text,
        "refs/heads/finished",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    repo.config().unwrap().set_str("status.showUntrackedFiles", "no").unwrap();
    let hook = repo.path().join("hooks/reference-transaction");
    let created = std::path::Path::new(&linked.worktree.path).join("created-by-hook");
    std::fs::write(
        &hook,
        format!("#!/bin/sh\nif [ \"$1\" = committed ]; then touch '{}'; fi\n", created.display()),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(!created.exists());
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert!(git2::Repository::open(&linked.worktree.path).is_ok());
}

#[test]
fn merge_cleanup_refuses_locked_registration_before_removing_checkout() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let path_text = path.to_str().unwrap();
    let linked = git_engine::add_worktree(
        path_text,
        "finished-worktree",
        "finished-worktree",
        "finished",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    let candidate = git_engine::validate_merge_cleanup_branch(path_text, "finished").unwrap();
    git_engine::start_merge(
        path_text,
        "refs/heads/finished",
        false,
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let registration = repo.find_worktree("finished-worktree").unwrap();
    registration.lock(Some("in use")).unwrap();

    let error = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::WorktreeRemoveLocked { .. }));
    assert_eq!(
        repo.find_reference("refs/heads/finished").unwrap().target().unwrap().to_string(),
        candidate.tip_oid
    );
    assert_eq!(
        git2::Repository::open(&linked.worktree.path).unwrap().head().unwrap().name().unwrap(),
        "refs/heads/finished"
    );
    assert!(std::path::Path::new(&linked.worktree.path).join("finished.txt").is_file());
}

#[tokio::test]
async fn merge_cleanup_merges_the_validated_branch_when_tag_has_same_name() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    branch_with_new_commit(&repo, "finished");
    let tip = repo.find_reference("refs/heads/finished").unwrap().target().unwrap();
    repo.tag_lightweight("finished", base.as_object(), false).unwrap();

    let result = execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::StartMerge {
            revision: "finished".into(),
            no_ff: false,
            ff_only: false,
            message: None,
            cleanup: true,
        },
        None,
    )
    .await
    .unwrap();
    let MutationResult::StartMerge(outcome) = result else {
        panic!("unexpected merge result");
    };
    assert!(outcome.cleanup.branch_deleted);
    assert_eq!(repo.head().unwrap().target(), Some(tip));
    assert!(repo.find_reference("refs/tags/finished").is_ok());
}

#[test]
fn merge_cleanup_refuses_a_branch_not_merged_into_head() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "unmerged");
    let path_text = path.to_str().unwrap();
    let candidate = git_engine::validate_merge_cleanup_branch(path_text, "unmerged").unwrap();
    let error = git_engine::cleanup_branch(
        path_text,
        &candidate,
        &git_engine::BranchCleanupCondition::Head,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(repo.find_reference("refs/heads/unmerged").is_ok());
}

fn commit(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.into(),
        author: Signature {
            name: "Fixture".into(),
            email: "fixture@example.test".into(),
            timestamp: 100,
            offset_minutes: 0,
        },
        author_date: None,
        committer_date: None,
        no_verify: false,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn active_run_lease_allows_other_worktree_creation_stage_and_commit() {
    use agents::{LeaseService, RepositoryLeasePermit, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let (root, path, scope, scheduler) = fixture();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
    let run_id = shared_types::agent_runtime::AgentRunId::generate().unwrap();
    let run_path = git_engine::agent_worktree_path(path.to_str().unwrap(), run_id).unwrap();
    let mut run =
        gate.acquire_run_lease(admission, "agent-run", "fixture-task", &run_path).unwrap();
    run.release_checkout_coordination().unwrap();

    let created = execute_mutation(
        Arc::clone(&scope),
        &scheduler,
        path,
        MutationOperation::AddWorktree {
            name: "parallel".into(),
            worktree_path: "parallel".into(),
            branch_name: "parallel".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await
    .unwrap()
    .into_add_worktree()
    .unwrap();
    let other = root.path().join("parallel");
    assert_eq!(created.worktree.path, other.to_str().unwrap());
    std::fs::write(other.join("file.txt"), "parallel change\n").unwrap();
    let staged = execute_mutation(
        Arc::clone(&scope),
        &scheduler,
        other.clone(),
        MutationOperation::StageFile { path: "file.txt".into() },
        None,
    )
    .await
    .unwrap();
    assert!(matches!(staged, MutationResult::StageFile(())));
    let committed = execute_mutation(
        scope,
        &scheduler,
        other.clone(),
        MutationOperation::CreateCommit { request: commit("parallel commit") },
        None,
    )
    .await
    .unwrap()
    .into_create_commit()
    .unwrap();
    let repository = git2::Repository::open(&other).unwrap();
    assert_eq!(repository.head().unwrap().target().unwrap().to_string(), committed.commit_oid);
    run.release().unwrap();
}

#[tokio::test]
async fn a_commit_runs_when_the_undo_journal_cannot_be_written() {
    let (_root, path, scope, scheduler) = fixture();
    let ledger = path.join(".git/gitvane");
    std::fs::create_dir_all(&ledger).unwrap();
    std::fs::write(ledger.join("undo"), "not a directory").unwrap();
    std::fs::write(path.join("file.txt"), "changed\n").unwrap();
    for operation in [
        MutationOperation::StageFile { path: "file.txt".into() },
        MutationOperation::CreateCommit { request: commit("unrecorded") },
    ] {
        execute_mutation(scope.clone(), &scheduler, path.clone(), operation, None).await.unwrap();
    }
    let head =
        git2::Repository::open(&path).unwrap().head().unwrap().peel_to_commit().unwrap().id();
    let repository = git2::Repository::open(&path).unwrap();
    assert_eq!(repository.find_commit(head).unwrap().summary(), Ok(Some("unrecorded")));
}

#[tokio::test]
async fn a_branch_deletion_is_refused_when_the_undo_journal_cannot_be_written() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("unrecorded", &head, false).unwrap();
    let ledger = path.join(".git/gitvane");
    std::fs::create_dir_all(&ledger).unwrap();
    std::fs::write(ledger.join("undo"), "not a directory").unwrap();
    let request = shared_types::BranchDeleteRequest {
        branch_name: "unrecorded".into(),
        force: true,
        expected_tip_oid: None,
    };
    let error = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::DeleteBranch { request },
        None,
    )
    .await
    .map(|_| ())
    .unwrap_err();
    assert!(
        matches!(
            &error,
            shared_errors::Error::Undo {
                reason: shared_errors::UndoRejection::DeletionNotRecordable { .. }
            }
        ),
        "{error:?}"
    );
    let kept = repository.find_branch("unrecorded", git2::BranchType::Local).unwrap();
    assert_eq!(kept.get().target(), Some(head.id()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_deletion_whose_undo_step_stays_incomplete_names_the_last_commit() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("unfinished", &head, false).unwrap();
    let hook = path.join(".git/hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let journal = path.join(".git/gitvane/undo");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = committed ] || exit 0\ngrep -q refs/heads/unfinished || exit 0\nrm -rf '{0}' && : > '{0}'\n",
        journal.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = shared_types::BranchDeleteRequest {
        branch_name: "unfinished".into(),
        force: true,
        expected_tip_oid: None,
    };
    let error = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::DeleteBranch { request },
        None,
    )
    .await
    .map(|_| ())
    .unwrap_err();
    let shared_errors::Error::Undo {
        reason: shared_errors::UndoRejection::DeletedWithoutUndo { branch, tip },
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!((branch.as_str(), tip), ("unfinished", head.id().to_string()));
    assert!(repository.find_branch("unfinished", git2::BranchType::Local).is_err());

    std::fs::remove_file(&journal).unwrap();
    repository.branch("unfinished-worktree", &head, false).unwrap();
    let base_ref = repository.head().unwrap().shorthand().unwrap().to_owned();
    let observed_verdict = git_engine::classify_local_branch(
        path.to_str().unwrap(),
        &base_ref,
        "unfinished-worktree",
        git_engine::BranchHygieneLimits::standard(),
    )
    .unwrap();
    let removal = MutationOperation::RemoveBranchAndWorktree {
        base_ref,
        request: shared_types::BranchRemovalRequest {
            branch_name: "unfinished-worktree".into(),
            observed_tip_oid: head.id().to_string(),
            observed_verdict,
        },
    };
    let repository_path = path.canonicalize().unwrap();
    let removed = execute_mutation(scope, &scheduler, path, removal, None)
        .await
        .unwrap()
        .into_remove_branch_and_worktree()
        .unwrap();
    let [recovery] = removed.cleanup_recovery.as_slice() else {
        panic!("{removed:?}");
    };
    assert_eq!(
        recovery.recovery_command,
        [
            "gv",
            "--repo",
            repository_path.to_str().unwrap(),
            "branch",
            "create",
            "unfinished-worktree",
            "--start",
            &head.id().to_string(),
        ]
    );
}

#[tokio::test]
async fn a_rebase_plan_that_paused_is_one_undo_step_after_continue() {
    let (_root, path, scope, scheduler) = fixture();
    let text = path.to_str().unwrap().to_owned();
    let repository = git2::Repository::open(&path).unwrap();
    let base = repository.head().unwrap().target().unwrap();
    for body in ["first\n", "second\n"] {
        subtree_commit(&repository, "file.txt", body);
    }
    let head = repository.head().unwrap().target().unwrap();
    let mut plan =
        git_engine::build_rebase_plan(&text, &base.to_string(), &head.to_string()).unwrap();
    plan.steps[1].action = shared_types::RebaseAction::Edit;
    let pause = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::ExecuteRebase { plan },
        None,
    )
    .await
    .unwrap()
    .into_execute_rebase_plan()
    .unwrap()
    .pause
    .unwrap();
    assert!(git_engine::list_undo_steps(&text).unwrap().entries.is_empty());
    let sequencer = git2::Repository::open(&pause.sequencer_path).unwrap();
    std::fs::write(sequencer.workdir().unwrap().join("file.txt"), "edited\n").unwrap();
    let mut index = sequencer.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    execute_mutation(scope, &scheduler, path, MutationOperation::ContinueRebase { pause }, None)
        .await
        .unwrap();
    assert_ne!(repository.head().unwrap().target().unwrap(), head);
    let steps = git_engine::list_undo_steps(&text).unwrap().entries;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].kind, shared_types::UndoKind::Rebase);
    assert_eq!(steps[0].status, shared_types::UndoStepStatus::Applied);
}

#[tokio::test]
async fn all_ten_mutations_preserve_real_git_effects() {
    let (_root, path, scope, scheduler) = fixture();
    let mut seen = std::collections::BTreeSet::new();
    macro_rules! run {
        ($operation:expr) => {{
            let operation = $operation;
            seen.insert(operation.command_name());
            let result =
                execute_mutation(scope.clone(), &scheduler, path.clone(), operation.clone(), None)
                    .await
                    .unwrap();
            assert!(result.matches(&operation));
            result
        }};
    }
    let text = path.to_str().unwrap();
    std::fs::write(path.join("file.txt"), "changed\n").unwrap();
    run!(MutationOperation::StageFile { path: "file.txt".into() });
    assert_eq!(git_engine::get_diff(text, &DiffTarget::IndexToHead).unwrap().len(), 1);
    run!(MutationOperation::UnstageFile { path: "file.txt".into() });
    assert!(git_engine::get_diff(text, &DiffTarget::IndexToHead).unwrap().is_empty());
    let selection = git_engine::get_diff(text, &DiffTarget::WorkdirToIndex).unwrap()[0].hunks[0]
        .selection
        .clone()
        .unwrap();
    run!(MutationOperation::StageHunk { selection });
    assert_eq!(git_engine::get_diff(text, &DiffTarget::IndexToHead).unwrap().len(), 1);
    let selection = git_engine::get_diff(text, &DiffTarget::IndexToHead).unwrap()[0].hunks[0]
        .selection
        .clone()
        .unwrap();
    run!(MutationOperation::UnstageHunk { selection });
    assert!(git_engine::get_diff(text, &DiffTarget::IndexToHead).unwrap().is_empty());
    run!(MutationOperation::StageFile { path: "file.txt".into() });
    let first = run!(MutationOperation::CreateCommit { request: commit("created") })
        .into_create_commit()
        .unwrap();
    let reworded = run!(MutationOperation::AmendCommit {
        request: commit("reworded"),
        author: Default::default(),
    })
    .into_amend_commit()
    .unwrap();
    assert_ne!(reworded.commit_oid, first.commit_oid);
    let reworded_repo = git2::Repository::open(&path).unwrap();
    let created =
        reworded_repo.find_commit(git2::Oid::from_str(&first.commit_oid).unwrap()).unwrap();
    let rewritten = reworded_repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(rewritten.tree_id(), created.tree_id());
    assert_eq!(
        rewritten.parent_ids().collect::<Vec<_>>(),
        created.parent_ids().collect::<Vec<_>>()
    );
    assert_eq!(rewritten.summary(), Ok(Some("reworded")));
    std::fs::write(path.join("file.txt"), "amended content\n").unwrap();
    run!(MutationOperation::StageFile { path: "file.txt".into() });
    let amended = run!(MutationOperation::AmendCommit {
        request: commit("amended"),
        author: Default::default(),
    })
    .into_amend_commit()
    .unwrap();
    assert_ne!(reworded.commit_oid, amended.commit_oid);
    let amended_repo = git2::Repository::open(&path).unwrap();
    let amended_tree = amended_repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    let amended_entry = amended_tree.get_path(std::path::Path::new("file.txt")).unwrap();
    assert_eq!(amended_repo.find_blob(amended_entry.id()).unwrap().content(), b"amended content\n");
    assert_eq!(
        git2::Repository::open(&path)
            .unwrap()
            .head()
            .unwrap()
            .peel_to_commit()
            .unwrap()
            .summary()
            .unwrap(),
        Some("amended")
    );
    run!(MutationOperation::CreateBranch {
        request: BranchCreateRequest { branch_name: "topic".into(), start_point: "HEAD".into() }
    });
    run!(MutationOperation::RenameBranch {
        request: BranchRenameRequest { current_name: "topic".into(), new_name: "renamed".into() }
    });
    let checkout =
        run!(MutationOperation::Checkout { request: CheckoutRequest { target: "renamed".into() } })
            .into_checkout_branch()
            .unwrap();
    assert_eq!(checkout.branch_name.as_deref(), Some("renamed"));
    run!(MutationOperation::Checkout { request: CheckoutRequest { target: "main".into() } });
    run!(MutationOperation::DeleteBranch {
        request: BranchDeleteRequest {
            branch_name: "renamed".into(),
            force: false,
            expected_tip_oid: None
        }
    });
    assert!(
        git2::Repository::open(&path)
            .unwrap()
            .find_branch("renamed", git2::BranchType::Local)
            .is_err()
    );
    assert_eq!(seen.len(), 10);
    let denied = execute_mutation(
        Arc::new(RepositoryScope::default()),
        &scheduler,
        path.clone(),
        MutationOperation::CreateBranch {
            request: BranchCreateRequest {
                branch_name: "denied".into(),
                start_point: "HEAD".into(),
            },
        },
        None,
    )
    .await;
    assert!(matches!(denied, Err(Error::RepositoryNotInSession { .. })));
    assert!(
        git2::Repository::open(&path)
            .unwrap()
            .find_branch("denied", git2::BranchType::Local)
            .is_err()
    );
}

#[tokio::test]
async fn queued_same_directory_regrant_cannot_authorize_stale_mutation() {
    let (_root, path, scope, scheduler) = fixture();
    let common = scope.admit(&path).unwrap().common().to_path_buf();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("test-scheduler-job").expect("test job")),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let job = JobId { query_key: "mutation-regrant".into(), sequence: 1 };
    let queued_job = job.clone();
    let queued_scope = scope.clone();
    let queued_scheduler = scheduler.clone();
    let queued_path = path.clone();
    let queued = tokio::spawn(async move {
        execute_mutation(
            queued_scope,
            &queued_scheduler,
            queued_path,
            MutationOperation::CreateBranch {
                request: BranchCreateRequest {
                    branch_name: "stale".into(),
                    start_point: "HEAD".into(),
                },
            },
            Some(queued_job),
        )
        .await
    });
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Ok(progress) = scheduler.poll(&job) {
                assert_eq!(progress.phase, JobPhase::Queued);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    release.send(()).unwrap();
    tokio::time::timeout(DEADLINE, held).await.unwrap().unwrap().unwrap();
    let error = tokio::time::timeout(DEADLINE, queued).await.unwrap().unwrap().unwrap_err();
    assert!(matches!(error, Error::RepositoryNotInSession { .. }));
    assert!(
        git2::Repository::open(&path)
            .unwrap()
            .find_branch("stale", git2::BranchType::Local)
            .is_err()
    );
}

#[test]
fn mutation_wire_refuses_unknown_parameters_and_wrong_result() {
    for value in [
        serde_json::json!({"operation":"stageFile","parameters":{"path":"file","force":true}}),
        serde_json::json!({"operation":"shell","parameters":{}}),
    ] {
        assert!(serde_json::from_value::<MutationOperation>(value).is_err());
    }
    assert!(matches!(
        MutationResult::StageFile(()).into_create_commit(),
        Err(Error::Validation { .. })
    ));
}

#[tokio::test]
async fn staging_a_file_with_conflict_markers_asks_first() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let side = |content: &str| {
        let blob = repository.blob(content.as_bytes()).unwrap();
        let mut builder = repository.treebuilder(Some(&base.tree().unwrap())).unwrap();
        builder.insert("file.txt", blob, 0o100644).unwrap();
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        repository.commit(None, &signature, &signature, content, &tree, &[&base]).unwrap()
    };
    let (ours, theirs) = (side("ours\n"), side("theirs\n"));
    repository.reference("refs/heads/main", ours, true, "ours").unwrap();
    repository.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    let incoming = repository.find_annotated_commit(theirs).unwrap();
    repository.merge(&[&incoming], None, None).unwrap();
    let stage = MutationOperation::StageFile { path: "file.txt".into() };

    let refused =
        execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), stage.clone(), None).await;
    assert!(
        matches!(
            &refused,
            Err(Error::ConflictMarkers { files })
                if files.len() == 1 && files[0].path == "file.txt" && !files[0].lines.is_empty()
        ),
        "{refused:?}"
    );

    let kept = MutationOperation::KeepConflictMarkers { operation: Box::new(stage) };
    let staged = execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), kept, None).await;
    assert!(matches!(staged, Ok(MutationResult::StageFile(()))), "{staged:?}");

    std::fs::write(path.join("README.rst"), "Install\n=======\n").unwrap();
    let readme = MutationOperation::StageFile { path: "README.rst".into() };
    execute_mutation(scope, &scheduler, path.clone(), readme, None).await.unwrap();
    let kept_only = git_engine::refuse_staged_markers(path.to_str().unwrap(), false);
    assert!(
        matches!(&kept_only, Err(Error::ConflictMarkers { files }) if files.len() == 1),
        "{kept_only:?}"
    );
}

#[tokio::test]
async fn continuing_an_integration_rebase_checks_the_sequencer_checkout() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let target_ref = repository.head().unwrap().name().unwrap().to_owned();
    let base = repository.head().unwrap().peel_to_commit().unwrap();
    subtree_commit(&repository, "file.txt", "source\n");
    let source = repository.head().unwrap().peel_to_commit().unwrap();
    repository.branch("feature", &source, false).unwrap();
    repository.reset(base.as_object(), git2::ResetType::Hard, None).unwrap();
    subtree_commit(&repository, "file.txt", "target\n");
    let request = shared_types::BranchIntegrationRequest {
        source_ref: "refs/heads/feature".to_owned(),
        target_ref,
        expected_source_oid: source.id().to_string(),
        expected_target_oid: repository.head().unwrap().target().unwrap().to_string(),
        operation: shared_types::BranchIntegrationOperation::Rebase,
    };
    let integrate = MutationOperation::IntegrateBranches { request: request.clone() };
    let paused = execute_mutation(scope.clone(), &scheduler, path.clone(), integrate, None)
        .await
        .unwrap()
        .into_integrate_branches()
        .unwrap();
    let shared_types::BranchIntegrationOutcome::Conflicted {
        source_worktree_path: Some(source_worktree_path),
        pause: Some(pause),
        ..
    } = paused
    else {
        panic!("{paused:?}");
    };
    let sequencer = git2::Repository::open(&pause.sequencer_path).unwrap();
    let stage = |content: &str| {
        std::fs::write(sequencer.workdir().unwrap().join("file.txt"), content).unwrap();
        let mut index = sequencer.index().unwrap();
        index.add_path(std::path::Path::new("file.txt")).unwrap();
        index.write().unwrap();
    };
    let operation =
        MutationOperation::ContinueBranchIntegrationRebase { source_worktree_path, request, pause };

    stage("<<<<<<< ours\n");
    let refused =
        execute_mutation(scope.clone(), &scheduler, path.clone(), operation.clone(), None).await;
    assert!(matches!(refused, Err(Error::ConflictMarkers { .. })), "{refused:?}");

    stage("resolved\n");
    let applied = execute_mutation(scope, &scheduler, path, operation, None).await.unwrap();
    assert!(matches!(
        applied.into_continue_branch_integration_rebase(),
        Ok(shared_types::BranchIntegrationOutcome::Applied { .. })
    ));
}

#[tokio::test]
async fn removing_a_worktree_with_its_branch_can_be_undone_for_the_branch() {
    let (_root, path, scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let head = repository.head().unwrap().peel_to_commit().unwrap();
    let add = MutationOperation::AddWorktree {
        name: "linked".into(),
        worktree_path: "linked".into(),
        branch_name: "topic".into(),
        placement: git_engine::WorktreePlacement::ContainedInRepository,
    };
    let added = execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), add, None)
        .await
        .unwrap()
        .into_add_worktree()
        .unwrap();
    let remove = MutationOperation::RemoveWorktreeWithBranch {
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        request: shared_types::WorktreeRemoveWithBranchRequest {
            worktree_path: added.worktree.path,
            branch_name: "topic".into(),
        },
        force: 0,
    };
    execute_mutation(Arc::clone(&scope), &scheduler, path.clone(), remove, None).await.unwrap();
    let request = shared_types::UndoRequest {
        entry_id: None,
        expected_entry_oid: None,
        confirm_published: false,
    };
    let undo = MutationOperation::Undo { request };

    execute_mutation(scope, &scheduler, path, undo, None).await.unwrap();

    let restored = repository.find_branch("topic", git2::BranchType::Local).unwrap();
    assert_eq!(restored.get().target(), Some(head.id()));
}
