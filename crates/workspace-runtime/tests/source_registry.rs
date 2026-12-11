use crate::guarded_mutation_execution::execute_mutation;
use shared_errors::Error;
use shared_types::{
    DiffTarget, PatchApplyRequest, RebaseAction, WorkingFileRead, WorkingFileSaveRequest,
};
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const REBASE_CONFLICT_FILE: &str = "file.txt";
const REBASE_FIRST_CONTENT: &str = "one\n";
const REBASE_SECOND_CONTENT: &str = "two\n";
const REBASE_RESOLVED_CONTENT: &str = "resolved replay\n";
const REBASE_STEP_COUNT: usize = 2;
const REBASE_RECOVERY_COUNT: usize = 1;
const REBASE_CONFLICT_COUNT: usize = 1;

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

fn append(repo: &git2::Repository, body: &str) -> String {
    std::fs::write(repo.workdir().unwrap().join("file.txt"), body).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let id = index.write_tree().unwrap();
    let tree = repo.find_tree(id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "next", &tree, &[&parent])
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn source_edit_handlers_preserve_stale_save_and_hunk_validation() {
    let (_root, path, scope, scheduler) = fixture();
    let text = path.to_str().unwrap();
    let WorkingFileRead::Editable { version, .. } =
        git_engine::read_working_file(text, "file.txt").unwrap()
    else {
        panic!("fixture must be editable")
    };
    let request =
        WorkingFileSaveRequest { path: "file.txt".into(), content: "edited\n".into(), version };
    execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::SaveWorkingFile { request: request.clone() },
        None,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "edited\n");
    let stale = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::SaveWorkingFile { request },
        None,
    )
    .await;
    assert!(matches!(stale, Err(Error::WorkingFileStale { .. })));
    let selection = git_engine::get_diff(text, &DiffTarget::WorkdirToIndex).unwrap()[0].hunks[0]
        .selection
        .clone()
        .unwrap();
    execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::DiscardHunk { selection },
        None,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "original\n");
    execute_mutation(scope.clone(), &scheduler, path.clone(), MutationOperation::ApplyPatch { request: PatchApplyRequest { patch_text: "diff --git a/file.txt b/file.txt\n--- a/file.txt\n+++ b/file.txt\n@@ -1 +1 @@\n-original\n+patched\n".into() } }, None).await.unwrap();
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "patched\n");
    std::fs::write(path.join("scratch.log"), "scratch").unwrap();
    execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::IgnoreFile { file: "scratch.log".into() },
        None,
    )
    .await
    .unwrap();
    assert!(
        git2::Repository::open(&path)
            .unwrap()
            .status_should_ignore(std::path::Path::new("scratch.log"))
            .unwrap()
    );
}

#[tokio::test]
async fn rebase_registry_preserves_pause_recovery_continue_and_abort() {
    for abort in [false, true] {
        let (_root, path, scope, scheduler) = fixture();
        let repo = git2::Repository::open(&path).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", "Fixture").unwrap();
        config.set_str("user.email", "fixture@example.test").unwrap();
        let upstream = repo.head().unwrap().target().unwrap().to_string();
        append(&repo, "one\n");
        let head = append(&repo, "two\n");
        let mut plan = execute_read(
            scope.clone(),
            &scheduler,
            ReadServices::default(),
            path.clone(),
            ReadOperation::BuildRebase { upstream_oid: upstream, head_oid: head.clone() },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_build_rebase_plan()
        .unwrap();
        assert_eq!(plan.steps.len(), 2);
        plan.steps[0].action = RebaseAction::Edit;
        let plan = execute_read(
            scope.clone(),
            &scheduler,
            ReadServices::default(),
            path.clone(),
            ReadOperation::ParseRebase { plan },
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_parse_rebase_plan()
        .unwrap();
        let repeat_plan = plan.clone();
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
        let repeat = execute_mutation(
            scope.clone(),
            &scheduler,
            path.clone(),
            MutationOperation::ExecuteRebase { plan: repeat_plan },
            None,
        )
        .await;
        assert!(matches!(repeat, Err(Error::RebaseInProgress)));
        let listing = execute_read(
            scope.clone(),
            &scheduler,
            ReadServices::default(),
            path.clone(),
            ReadOperation::RebaseRecoveries {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_list_rebase_recoveries()
        .unwrap();
        assert_eq!(listing.entries.len(), 1);
        if abort {
            execute_mutation(
                scope.clone(),
                &scheduler,
                path.clone(),
                MutationOperation::AbortRebase { pause: pause.clone() },
                None,
            )
            .await
            .unwrap();
            assert_eq!(repo.head().unwrap().target().unwrap().to_string(), head);
        } else {
            let result = execute_mutation(
                scope.clone(),
                &scheduler,
                path.clone(),
                MutationOperation::ContinueRebase { pause: pause.clone() },
                None,
            )
            .await
            .unwrap()
            .into_continue_rebase_plan()
            .unwrap();
            assert!(result.pause.is_none());
            assert_eq!(result.applied_step_count, 2);
            assert_eq!(
                repo.head().unwrap().target().unwrap().to_string(),
                result.sequencer_head_oid
            );
        }
        if std::path::Path::new(&pause.sequencer_path).exists() {
            std::fs::remove_dir_all(&pause.sequencer_path).unwrap();
        }
    }
}

#[tokio::test]
async fn conflict_registry_reads_and_resolves_real_merge_conflict() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let base = repo.head().unwrap().peel_to_commit().unwrap();
    let ours = append(&repo, "ours\n");
    std::fs::write(path.join("file.txt"), "theirs\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let theirs = repo
        .commit(Some("refs/heads/theirs"), &signature, &signature, "theirs", &tree, &[&base])
        .unwrap();
    let ours = repo.find_commit(git2::Oid::from_str(&ours).unwrap()).unwrap();
    repo.checkout_tree(ours.as_object(), Some(git2::build::CheckoutBuilder::new().force()))
        .unwrap();
    let annotated = repo.find_annotated_commit(theirs).unwrap();
    repo.merge(&[&annotated], None, None).unwrap();
    let conflicts = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::MergeConflicts {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_get_merge_conflicts()
    .unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].path, "file.txt");
    execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::ResolveConflicts {
            resolutions: vec![shared_types::ConflictResolution {
                path: "file.txt".into(),
                choice: shared_types::ConflictResolutionChoice::Merged {
                    content: b"resolved\n".to_vec(),
                },
            }],
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "resolved\n");
    let mut refreshed_index = repo.index().unwrap();
    refreshed_index.read(true).unwrap();
    assert!(!refreshed_index.has_conflicts());
    let reopened = git2::Repository::open(&path).unwrap();
    let disk_index = reopened.index().unwrap();
    assert!(!disk_index.has_conflicts());
    let staged = disk_index.get_path(std::path::Path::new("file.txt"), 0).unwrap();
    assert_eq!(reopened.find_blob(staged.id).unwrap().content(), b"resolved\n");
    for stage in 1..=3 {
        assert!(disk_index.get_path(std::path::Path::new("file.txt"), stage).is_none());
    }
}

#[tokio::test]
async fn retained_rebase_sequencer_resolves_merged_buffer_and_continues() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    let upstream = repo.head().unwrap().target().unwrap().to_string();
    append(&repo, REBASE_FIRST_CONTENT);
    let head = append(&repo, REBASE_SECOND_CONTENT);
    let mut plan = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::BuildRebase { upstream_oid: upstream, head_oid: head },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_build_rebase_plan()
    .unwrap();
    assert_eq!(plan.steps.len(), REBASE_STEP_COUNT);
    plan.steps[0].action = RebaseAction::Drop;
    let plan = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::ParseRebase { plan },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_parse_rebase_plan()
    .unwrap();
    let conflict = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::ExecuteRebase { plan },
        None,
    )
    .await;
    let sequencer = match conflict {
        Err(Error::RebaseConflict { sequencer_path, .. }) => sequencer_path,
        other => panic!("expected a retained rebase conflict: {other:?}"),
    };
    let recoveries = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::RebaseRecoveries {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_list_rebase_recoveries()
    .unwrap();
    assert_eq!(recoveries.entries.len(), REBASE_RECOVERY_COUNT);
    let shared_types::RebaseRecoveryEntry::Available(recovery) = &recoveries.entries[0] else {
        panic!("retained rebase must be available")
    };
    let pause = recovery.execution.pause.clone().expect("retained rebase pause");
    assert_eq!(std::path::Path::new(&pause.sequencer_path), sequencer.as_path());
    let conflicts = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        sequencer.clone(),
        ReadOperation::MergeConflicts {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_get_merge_conflicts()
    .unwrap();
    assert_eq!(conflicts.len(), REBASE_CONFLICT_COUNT);
    assert_eq!(conflicts[0].path, REBASE_CONFLICT_FILE);
    execute_mutation(
        scope.clone(),
        &scheduler,
        sequencer.clone(),
        MutationOperation::ResolveConflicts {
            resolutions: vec![shared_types::ConflictResolution {
                path: REBASE_CONFLICT_FILE.into(),
                choice: shared_types::ConflictResolutionChoice::Merged {
                    content: REBASE_RESOLVED_CONTENT.as_bytes().to_vec(),
                },
            }],
        },
        None,
    )
    .await
    .unwrap();
    let remaining = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        sequencer.clone(),
        ReadOperation::MergeConflicts {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_get_merge_conflicts()
    .unwrap();
    assert!(remaining.is_empty());
    assert_eq!(
        std::fs::read_to_string(sequencer.join(REBASE_CONFLICT_FILE)).unwrap(),
        REBASE_RESOLVED_CONTENT
    );
    let result = execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::ContinueRebase { pause },
        None,
    )
    .await
    .unwrap()
    .into_continue_rebase_plan()
    .unwrap();
    assert!(result.pause.is_none());
    assert_eq!(
        std::fs::read_to_string(path.join(REBASE_CONFLICT_FILE)).unwrap(),
        REBASE_RESOLVED_CONTENT
    );
}
