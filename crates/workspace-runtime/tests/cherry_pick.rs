use crate::guarded_mutation_execution::execute_mutation;
use git_fixtures::commit_staged_to;
use shared_types::{ConflictResolution, ConflictResolutionChoice};
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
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
    git_fixtures::write_and_stage(repo, FILE, content);
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parents: Vec<_> = parent.into_iter().collect();
    commit_staged_to(repo, Some("HEAD"), &parents, content, &signature)
}

impl Fixture {
    fn new(conflict: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("repository");
        let repo = git2::Repository::init(&path).unwrap();
        git_fixtures::configure_identity(&repo, AUTHOR, EMAIL);
        let mut config = repo.config().unwrap();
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
            ReadOperation::InProgressOperations {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap()
        .into_in_progress_operations()
        .unwrap()
        .cherry_picking
    }
}

#[tokio::test]
async fn admitted_conflict_resolution_and_continue_preserve_the_cherry_pick_sequence() {
    let fixture = Fixture::new(true);
    let outcome = fixture
        .mutate(MutationOperation::CherryPickCommits {
            revisions: vec![fixture.pick.to_string()],
            expected_head: None,
        })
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
                workdir_oid: conflicts[0].workdir_oid.clone(),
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
        MutationOperation::CherryPickCommits {
            revisions: vec![fixture.pick.to_string()],
            expected_head: None,
        },
        None,
    )
    .await;
    assert!(matches!(result, Err(shared_errors::Error::RepositoryNotInSession { .. })));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.target));
    assert_eq!(std::fs::read_to_string(fixture.path.join(FILE)).unwrap(), BASE_CONTENT);
}

#[tokio::test]
async fn a_moved_head_is_refused_and_an_empty_pick_names_the_way_out() {
    let fixture = Fixture::new(false);
    let pick = |expected_head| MutationOperation::CherryPickCommits {
        revisions: vec![fixture.pick.to_string()],
        expected_head,
    };
    let branch = Some("main".to_owned());
    let stale = (Some(fixture.pick.to_string()), branch.clone());
    let refused = fixture.mutate(pick(Some(stale))).await;
    assert!(matches!(
        refused,
        Err(shared_errors::Error::Validation { reason }) if reason.contains("moved")
    ));
    assert_eq!(fixture.repo.head().unwrap().target(), Some(fixture.target));
    let current = (Some(fixture.target.to_string()), branch);
    fixture.mutate(pick(Some(current))).await.unwrap();
    let stopped = fixture.mutate(pick(None)).await;
    assert!(matches!(
        stopped,
        Err(shared_errors::Error::Validation { reason }) if reason.contains("skip")
    ));
    assert!(fixture.in_progress().await);
    fixture.mutate(MutationOperation::SkipCherryPick {}).await.unwrap();
    assert!(!fixture.in_progress().await);
}
