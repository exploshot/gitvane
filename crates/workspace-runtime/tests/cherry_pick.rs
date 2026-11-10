use crate::guarded_mutation_execution::execute_mutation;
use shared_types::remote_protocol::{RpcMethod, RpcOperation};
use shared_types::{
    CherryPickOutcome, CommitOutcome, ConflictResolution, ConflictResolutionChoice,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const FILE: &str = "picked.txt";
const BASE_CONTENT: &str = "base\n";
const PICKED_CONTENT: &str = "picked\n";
const TARGET_CONTENT: &str = "target\n";
const AUTHOR: &str = "Cherry-pick runtime";
const EMAIL: &str = "cherry-pick@example.invalid";
const TARGET_BRANCH: &str = "refs/heads/main";
const SOURCE_BRANCH: &str = "refs/heads/source";
const PROTOCOL_PAIRINGS: usize = 16;

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    repo: git2::Repository,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
    target: git2::Oid,
    pick: git2::Oid,
}

fn commit(repo: &git2::Repository, content: &str, parent: Option<git2::Oid>) -> git2::Oid {
    std::fs::write(repo.workdir().unwrap().join(FILE), content).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(FILE)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = parent.map(|oid| repo.find_commit(oid).unwrap());
    let parents: Vec<_> = parent.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, content, &tree, &parents).unwrap()
}

impl Fixture {
    fn new(conflict: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("repository");
        let repo = git2::Repository::init(&path).unwrap();
        let mut config = repo.config().unwrap();
        config.set_str("user.name", AUTHOR).unwrap();
        config.set_str("user.email", EMAIL).unwrap();
        config.set_bool("commit.gpgsign", false).unwrap();
        config.set_str("core.editor", "true").unwrap();
        repo.set_head(TARGET_BRANCH).unwrap();
        let base = commit(&repo, BASE_CONTENT, None);
        repo.reference(SOURCE_BRANCH, base, false, "fixture").unwrap();
        repo.set_head(SOURCE_BRANCH).unwrap();
        let pick = commit(&repo, PICKED_CONTENT, Some(base));
        repo.set_head(TARGET_BRANCH).unwrap();
        repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
        let target = if conflict { commit(&repo, TARGET_CONTENT, Some(base)) } else { base };
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&path).unwrap(),
                &path,
                GrantSource::UserDialog,
            )
            .unwrap();
        Self {
            _root: root,
            path,
            repo,
            scope,
            scheduler: GitScheduler::new(Default::default()).unwrap(),
            target,
            pick,
        }
    }

    async fn mutate(&self, operation: MutationOperation) -> shared_errors::Result<MutationResult> {
        execute_mutation(
            Arc::clone(&self.scope),
            &self.scheduler,
            self.path.clone(),
            operation,
            None,
        )
        .await
    }

    async fn in_progress(&self) -> bool {
        execute_read(
            Arc::clone(&self.scope),
            &self.scheduler,
            ReadServices::default(),
            self.path.clone(),
            ReadOperation::CherryPickInProgress {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_cherry_pick_in_progress()
        .unwrap()
    }
}

#[tokio::test]
async fn admitted_cherry_pick_mutation_and_state_read_use_the_scheduled_runtime() {
    let fixture = Fixture::new(false);
    assert!(!fixture.in_progress().await);
    let outcome = fixture
        .mutate(MutationOperation::CherryPickCommits { revisions: vec![fixture.pick.to_string()] })
        .await
        .unwrap()
        .into_cherry_pick_commits()
        .unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert!(outcome.conflict.is_none());
    assert_eq!(outcome.commit.commit_oid, head.id().to_string());
    assert_eq!(head.parent_id(0).unwrap(), fixture.target);
    assert_eq!(std::fs::read_to_string(fixture.path.join(FILE)).unwrap(), PICKED_CONTENT);
    assert!(!fixture.in_progress().await);
    assert!(fixture.scheduler.submitted_job_count() >= 3);
}

#[tokio::test]
async fn admitted_conflict_resolution_and_continue_preserve_the_cherry_pick_sequence() {
    let fixture = Fixture::new(true);
    let outcome = fixture
        .mutate(MutationOperation::CherryPickCommits { revisions: vec![fixture.pick.to_string()] })
        .await
        .unwrap()
        .into_cherry_pick_commits()
        .unwrap();
    assert!(outcome.conflict.is_some());
    assert!(fixture.in_progress().await);
    let conflicts = git_engine::get_merge_conflicts(fixture.path.to_str().unwrap()).unwrap();
    assert!(!conflicts.is_empty());
    assert_eq!(conflicts[0].path, FILE);
    fixture
        .mutate(MutationOperation::ResolveConflicts {
            resolutions: vec![ConflictResolution {
                path: FILE.to_owned(),
                choice: ConflictResolutionChoice::Theirs,
            }],
        })
        .await
        .unwrap()
        .into_resolve_merge_conflicts()
        .unwrap();
    let outcome = fixture
        .mutate(MutationOperation::ContinueCherryPick {})
        .await
        .unwrap()
        .into_continue_cherry_pick()
        .unwrap();
    let head = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    assert!(outcome.conflict.is_none());
    assert_eq!(outcome.commit.commit_oid, head.id().to_string());
    assert_eq!(head.parent_id(0).unwrap(), fixture.target);
    assert_eq!(std::fs::read_to_string(fixture.path.join(FILE)).unwrap(), PICKED_CONTENT);
    assert!(!fixture.in_progress().await);
}

#[tokio::test]
async fn cherry_pick_requires_repository_admission_before_applying_any_commit() {
    let fixture = Fixture::new(false);
    let result = execute_mutation(
        Arc::new(RepositoryScope::default()),
        &fixture.scheduler,
        fixture.path.clone(),
        MutationOperation::CherryPickCommits { revisions: vec![fixture.pick.to_string()] },
        None,
    )
    .await;
    assert!(matches!(result, Err(shared_errors::Error::RepositoryNotInSession { .. })));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.target));
    assert_eq!(std::fs::read_to_string(fixture.path.join(FILE)).unwrap(), BASE_CONTENT);
}

#[test]
fn remote_cherry_pick_envelopes_round_trip_and_reject_mismatched_controls() {
    let commit = CommitOutcome {
        commit_oid: "0123456789abcdef0123456789abcdef01234567".to_owned(),
        stdout: None,
        stderr: None,
    };
    let pick = CherryPickOutcome { commit: commit.clone(), conflict: None };
    let pairs = [
        (
            MutationOperation::CherryPickCommits { revisions: vec![commit.commit_oid.clone()] },
            MutationResult::CherryPickCommits(pick.clone()),
        ),
        (
            MutationOperation::ContinueCherryPick {},
            MutationResult::ContinueCherryPick(pick.clone()),
        ),
        (MutationOperation::AbortCherryPick {}, MutationResult::AbortCherryPick(commit.clone())),
        (MutationOperation::SkipCherryPick {}, MutationResult::SkipCherryPick(pick)),
    ];
    let decoded: Vec<(RepositoryOperation, RepositoryResult)> = pairs
        .into_iter()
        .map(|(operation, result)| {
            let operation: RepositoryOperation = serde_json::from_value(
                serde_json::to_value(RepositoryOperation::Mutation(operation)).unwrap(),
            )
            .unwrap();
            let result: RepositoryResult = serde_json::from_value(
                serde_json::to_value(RepositoryResult::Mutation(result)).unwrap(),
            )
            .unwrap();
            (operation, result)
        })
        .collect();
    assert!(decoded.len() >= 4);
    let mut checked = 0;
    for (index, (operation, result)) in decoded.iter().enumerate() {
        assert_eq!(operation.method(), RpcMethod::RepositoryMutation);
        for (candidate_index, (candidate, _)) in decoded.iter().enumerate() {
            assert_eq!(result.matches(candidate), index == candidate_index);
            checked += 1;
        }
    }
    assert!(checked >= PROTOCOL_PAIRINGS);
    let operation: RepositoryOperation = serde_json::from_value(
        serde_json::to_value(RepositoryOperation::Read(ReadOperation::CherryPickInProgress {}))
            .unwrap(),
    )
    .unwrap();
    let result: RepositoryResult = serde_json::from_value(
        serde_json::to_value(RepositoryResult::Read(ReadResult::CherryPickInProgress(true)))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(operation.method(), RpcMethod::RepositoryRead);
    assert!(result.matches(&operation));
    assert!(!result.matches(&decoded[0].0));
    assert!(!decoded[0].1.matches(&operation));
    assert!(ReadResult::CherryPickInProgress(true).into_cherry_pick_in_progress().unwrap());
    assert!(ReadResult::NativeRebaseInProgress(true).into_cherry_pick_in_progress().is_err());
}
