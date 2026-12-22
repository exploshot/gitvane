use crate::guarded_mutation_execution::execute_mutation;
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
use workspace_runtime::mutations::{
    MutationAdmission, MutationOperation, MutationResult, execute_admitted_guarded_mutation,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const DEADLINE: Duration = Duration::from_secs(5);
const SUBTREE_REVOKE_CHECKPOINT: usize = 6;
const SUBTREE_PREFIX: &str = "vendor/source";
const SUBTREE_FILE: &str = "source.txt";
const SUBTREE_AUTHOR: &str = "Runtime Test";
const SUBTREE_EMAIL: &str = "runtime@example.test";
const HELD_JOB_COUNT: usize = 1;
const QUEUED_SUBMISSION_COUNT: usize = 2;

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

async fn submit_repeated_stage(
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    admission: Arc<workspace_runtime::repository_scope::RepositoryAdmission>,
    gate: Arc<dyn MutationAdmission>,
) -> Result<MutationResult, Error> {
    execute_admitted_guarded_mutation(
        scope,
        &scheduler,
        admission,
        gate,
        workspace_runtime::mutations::AdmittedMutationRequest {
            operation: MutationOperation::StagePathspec {
                paths: vec!["file.txt".to_owned()],
                force: false,
            },
            job: None,
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            submodule_source: None,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
        || Ok(()),
    )
    .await
}

#[tokio::test]
async fn separate_default_repository_mutations_both_complete_after_queueing() {
    use agents::{LeaseService, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let (_root, path, scope, scheduler) = fixture();
    let admission = Arc::new(scope.admit(&path).unwrap());
    let common = admission.common().to_path_buf();
    let leases =
        Arc::new(LeaseService::new(QUEUED_SUBMISSION_COUNT, Arc::new(SystemLeaseClock)).unwrap());
    let gate: Arc<dyn MutationAdmission> =
        Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), leases));
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let held_scheduler = scheduler.clone();
    let held = tokio::spawn(async move {
        held_scheduler
            .run(
                GitOperationKind::Mutation,
                Some(common),
                Some(workspace_runtime::jobs::named_job("repository-mutation-holder").unwrap()),
                move |_| {
                    entered.send(()).unwrap();
                    waiting.recv_timeout(DEADLINE).unwrap();
                    Ok(())
                },
            )
            .await
    });
    tokio::time::timeout(DEADLINE, started).await.unwrap().unwrap();
    let first = tokio::spawn(submit_repeated_stage(
        Arc::clone(&scope),
        scheduler.clone(),
        Arc::clone(&admission),
        Arc::clone(&gate),
    ));
    tokio::time::timeout(DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let second = tokio::spawn(submit_repeated_stage(scope, scheduler.clone(), admission, gate));
    tokio::time::timeout(DEADLINE, async {
        while scheduler.submitted_job_count() < HELD_JOB_COUNT + QUEUED_SUBMISSION_COUNT {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    release.send(()).unwrap();
    held.await.unwrap().unwrap();
    assert!(matches!(first.await.unwrap(), Ok(MutationResult::StagePathspec(_))));
    assert!(matches!(second.await.unwrap(), Ok(MutationResult::StagePathspec(_))));
    assert_eq!(scheduler.submitted_job_count(), HELD_JOB_COUNT + QUEUED_SUBMISSION_COUNT);
}

fn subtree_commit(repo: &git2::Repository, file: &str, body: &str) {
    let workdir = repo.workdir().unwrap();
    std::fs::write(workdir.join(file), body).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new(file)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(SUBTREE_AUTHOR, SUBTREE_EMAIL).unwrap();
    let parents = match repo.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, file, &tree, &parents).unwrap();
}

#[tokio::test]
async fn source_grant_revocation_during_subtree_fetch_stops_add_and_pull() {
    use agents::{LeaseService, SystemLeaseClock};
    use workspace_runtime::lease_gate::LeaseMutationAdmission;

    let source_dir = tempfile::tempdir().unwrap();
    let source = git2::Repository::init(source_dir.path()).unwrap();
    subtree_commit(&source, SUBTREE_FILE, "first\n");
    let source_path = source_dir.path().canonicalize().unwrap();
    let source_url = source_path.to_str().unwrap().to_owned();
    let scheduler = GitScheduler::new(Default::default()).unwrap();

    for pull in [false, true] {
        let destination_dir = tempfile::tempdir().unwrap();
        let destination = git2::Repository::init(destination_dir.path()).unwrap();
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
                    configured_remote: None,
                },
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
            MutationOperation::PullSubtree {
                request: SubtreePullRequest {
                    prefix: SUBTREE_PREFIX.to_owned(),
                    remote_url: source_url.clone(),
                    git_ref: "HEAD".to_owned(),
                    squash: true,
                    configured_remote: None,
                },
            }
        } else {
            MutationOperation::AddSubtree {
                request: SubtreeAddRequest {
                    prefix: SUBTREE_PREFIX.to_owned(),
                    remote_url: source_url.clone(),
                    git_ref: "HEAD".to_owned(),
                    squash: true,
                    configured_remote: None,
                },
            }
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let checkpoint_calls = Arc::clone(&calls);
        let rejected_source = source_path.clone();
        let result = execute_admitted_guarded_mutation(
            scope,
            &scheduler,
            admission,
            gate,
            workspace_runtime::mutations::AdmittedMutationRequest {
                operation,
                job: None,
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                submodule_source: None,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
            move || {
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

#[test]
fn merge_cleanup_verifies_recovery_contents_after_rename_before_deletion() {
    const EXPECTED_VERIFICATIONS: usize = 2;

    let source: String = include_str!("../../git-engine/src/merge_cleanup.rs")
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let body = source.split_once("fncleanup_branch_inner(").unwrap().1;
    let unix_move =
        body.find("move_merge_cleanup_recovery_with(&staging,&backup,after_move_phase)").unwrap();
    let rename = body.find("std::fs::rename(&staging,&recovery)").unwrap();
    let verifications: Vec<_> =
        body.match_indices("verify_snapshot_checkout(").map(|(offset, _)| offset).collect();
    let unix_delete = body.find("remove_merge_cleanup_snapshot_with(&recovery,").unwrap();
    let other_platform_delete =
        body.find("remove_snapshot_directory(&recovery,&deletion_entries)").unwrap();
    assert!(!source.contains("files_equal"));
    assert!(source.contains("unchanged_under"));
    assert!(source.contains("backing_files_match"));
    assert_eq!(verifications.len(), EXPECTED_VERIFICATIONS);
    for verify in verifications {
        assert!(body[verify..].starts_with(concat!(
            "verify_snapshot_checkout(&linked,&recovery,&backup,&entries,",
            "&candidate.branch_name,allow_ignored,)?;"
        )));
        assert!(unix_move < verify && rename < verify);
        assert!(verify < unix_delete && verify < other_platform_delete);
    }
}

#[test]
fn merge_cleanup_removes_recovery_before_branch_and_registration() {
    let source = include_str!("../../git-engine/src/merge_cleanup.rs");
    let body = source.split_once("pub fn cleanup_branch(").unwrap().1;
    let checkout = body.find("remove_snapshot_directory(&recovery, &deletion_entries)").unwrap();
    let branch = body.find(".arg(UPDATE_REF)").unwrap();
    let registration = body.find("registration.prune(None)").unwrap();
    assert!(checkout < branch && branch < registration);
    assert!(body.contains("restore_recovery_checkout(&linked, path, &backup"));
}

fn branch_with_new_commit(repo: &git2::Repository, branch_name: &str) {
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch(branch_name, &base, false).unwrap();
    let mut builder = repo.treebuilder(Some(&base.tree().unwrap())).unwrap();
    let blob = repo.blob(b"finished\n").unwrap();
    builder.insert("finished.txt", blob, 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(
        Some(&format!("refs/heads/{branch_name}")),
        &signature,
        &signature,
        "finished",
        &tree,
        &[&base],
    )
    .unwrap();
}

#[test]
fn merge_cleanup_ignores_an_unrelated_missing_worktree() {
    let (_root, path, _, _) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("stale", &head, false).unwrap();
    let path_text = path.to_str().unwrap();
    let stale = git_engine::add_worktree(
        path_text,
        "stale-worktree",
        "stale-worktree",
        "stale",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    std::fs::remove_dir_all(&stale.worktree.path).unwrap();
    let registered = git_engine::list_worktrees(path_text).unwrap();
    assert!(registered.len() >= 2);
    assert!(
        registered
            .iter()
            .any(|worktree| worktree.branch_name.as_deref() == Some("stale") && worktree.prunable)
    );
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

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert!(repo.find_branch("finished", git2::BranchType::Local).is_err());
    assert!(repo.find_branch("stale", git2::BranchType::Local).is_ok());
}

#[test]
fn merge_cleanup_prunes_a_missing_target_worktree() {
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
    std::fs::remove_dir_all(&linked.worktree.path).unwrap();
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

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert_eq!(result.worktree_removed.as_deref(), Some(linked.worktree.path.as_str()));
    assert!(repo.find_branch("finished", git2::BranchType::Local).is_err());
    assert!(repo.worktrees().unwrap().iter().all(|name| name.unwrap() != "finished-worktree"));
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

    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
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
fn merge_cleanup_removes_clean_linked_checkout_without_unborn_head() {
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

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert_eq!(result.worktree_removed.as_deref(), Some(linked.worktree.path.as_str()));
    assert!(!std::path::Path::new(&linked.worktree.path).exists());
    assert!(repo.find_reference("refs/heads/finished").is_err());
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

    let report = git_engine::classify_local_branches(
        path_text,
        "main",
        git_engine::BranchHygieneLimits::standard(),
    )
    .unwrap();
    assert!(!report.entries.is_empty());
    let finished = report.entries.iter().find(|entry| entry.branch_name == "finished").unwrap();
    assert!(matches!(finished.verdict, shared_types::BranchHygieneVerdict::Landed { .. }));
    let hygiene_condition = git_engine::BranchCleanupCondition::Hygiene {
        base_ref: report.base_ref.clone(),
        base_tip_oid: report.base_tip_oid.clone(),
        verdict: Box::new(finished.verdict.clone()),
        include_ignored: true,
    };
    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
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

    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(!created.exists());
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert!(git2::Repository::open(&linked.worktree.path).is_ok());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_keeps_linked_checkout_registered_when_directory_removal_fails() {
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
    let checkout = std::path::Path::new(&linked.worktree.path);
    let original = std::fs::metadata(checkout).unwrap().permissions();
    std::fs::set_permissions(checkout, std::fs::Permissions::from_mode(0o555)).unwrap();
    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    std::fs::set_permissions(checkout, original).unwrap();
    assert!(result.is_err());
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    let linked_repo = git2::Repository::open(&linked.worktree.path).unwrap();
    assert_eq!(linked_repo.head().unwrap().name().unwrap(), "refs/heads/finished");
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

    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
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

#[cfg(unix)]
#[test]
fn merge_cleanup_refuses_unremovable_admin_before_removing_checkout() {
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
    let admin = repo.path().join("worktrees/finished-worktree");
    let original = std::fs::metadata(&admin).unwrap().permissions();
    std::fs::set_permissions(&admin, std::fs::Permissions::from_mode(0o555)).unwrap();

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    std::fs::set_permissions(&admin, original).unwrap();
    assert!(matches!(result, Err(Error::BranchMutationRefused { .. })));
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

#[cfg(target_os = "macos")]
#[test]
fn merge_cleanup_preserves_checkout_when_a_tracked_file_is_immutable() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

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
    let checkout = std::path::Path::new(&linked.worktree.path);
    let protected = checkout.join("finished.txt");
    let protected_path = CString::new(protected.as_os_str().as_bytes()).unwrap();
    let status = unsafe { libc::chflags(protected_path.as_ptr(), libc::UF_IMMUTABLE) };
    assert_eq!(status, 0);

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    let reset = unsafe { libc::chflags(protected_path.as_ptr(), 0) };
    assert_eq!(reset, 0);
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(checkout.join("file.txt")).unwrap(), "original\n");
    assert_eq!(std::fs::read_to_string(&protected).unwrap(), "finished\n");
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert_eq!(
        git2::Repository::open(checkout).unwrap().head().unwrap().name().unwrap(),
        "refs/heads/finished"
    );
    assert!(!repo.worktrees().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_accepts_disabled_reference_transaction_hook() {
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
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();

    let result = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert!(result.branch_deleted);
    assert!(!std::path::Path::new(&linked.worktree.path).exists());
    assert!(repo.find_reference("refs/heads/finished").is_err());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_refuses_hook_before_detaching_linked_checkout() {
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
    let script = format!(
        "#!/bin/sh\nif [ \"$1\" = committed ]; then touch '{}/created-by-hook'; fi\nif [ \"$1\" = prepared ] && [ -e '{}/created-by-hook' ]; then exit 1; fi\n",
        linked.worktree.path, linked.worktree.path
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(repo.find_reference("refs/heads/finished").is_ok());
    assert!(std::path::Path::new(&linked.worktree.path).is_dir());
    assert!(!std::path::Path::new(&linked.worktree.path).join("created-by-hook").exists());
    let linked_repo = git2::Repository::open(&linked.worktree.path).unwrap();
    assert_eq!(linked_repo.head().unwrap().name().unwrap(), "refs/heads/finished");
}

#[cfg(unix)]
#[tokio::test]
async fn merge_cleanup_does_not_force_delete_the_branch() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    branch_with_new_commit(&repo, "finished");
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::write(
        &hook,
        "#!/bin/sh\ncase \"$(ps -p \"$PPID\" -o args=)\" in *'branch -D '*) exit 1;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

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
    let MutationResult::StartMerge(outcome) = result else {
        panic!("unexpected merge result");
    };
    assert!(outcome.cleanup.branch_deleted);
    assert!(repo.find_reference("refs/heads/finished").is_err());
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
    let error = git_engine::cleanup_merged_branch(
        path_text,
        &candidate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, Error::BranchMutationRefused { .. }));
    assert!(repo.find_reference("refs/heads/unmerged").is_ok());
}
#[cfg(unix)]
const GIT_TAG_HOOK_REFUSAL_EXIT_CODE: u8 = 128;

#[cfg(unix)]
#[tokio::test]
async fn tag_delete_hook_failure_propagates_git_exit_status() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    repo.tag_lightweight("v1", commit.as_object(), false).unwrap();
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nif [ \"$1\" = prepared ]; then exit 1; fi\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::DeleteTag { name: "v1".into() },
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        Error::GitExit { operation: "delete_tag", exit_code: GIT_TAG_HOOK_REFUSAL_EXIT_CODE, .. }
    ));
    assert!(repo.find_reference("refs/tags/v1").is_ok());
}

fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Arc<RepositoryScope>, GitScheduler) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join("file.txt"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let oid = index.write_tree().unwrap();
    let tree = repo.find_tree(oid).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    (root, path, scope, GitScheduler::new(Default::default()).unwrap())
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
    let reworded = run!(MutationOperation::AmendCommit { request: commit("reworded") })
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
    let amended = run!(MutationOperation::AmendCommit { request: commit("amended") })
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
async fn upstream_mutation_requires_scope_and_preserves_config_on_missing_target() {
    let (_root, path, scope, scheduler) = fixture();
    let config_path = path.join(".git/config");
    let before = std::fs::read(&config_path).unwrap();
    assert!(!before.is_empty());
    let operation = MutationOperation::SetBranchUpstream {
        request: shared_types::BranchUpstreamRequest {
            branch_name: "main".into(),
            upstream_ref: "refs/remotes/origin/missing".into(),
        },
    };
    let denied = execute_mutation(
        Arc::new(RepositoryScope::default()),
        &scheduler,
        path.clone(),
        operation.clone(),
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(denied, Error::RepositoryNotInSession { .. }));
    assert_eq!(std::fs::read(&config_path).unwrap(), before);
    let missing = execute_mutation(scope, &scheduler, path, operation, None).await.unwrap_err();
    assert!(matches!(
        missing,
        Error::BranchUpstreamRefused {
            reason: shared_errors::BranchUpstreamRejection::TargetMissing,
            ..
        }
    ));
    assert_eq!(std::fs::read(config_path).unwrap(), before);
}
