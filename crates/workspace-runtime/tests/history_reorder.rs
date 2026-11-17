use std::path::PathBuf;
use std::sync::Arc;

use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::history_reorder::{
    HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRowRefusal,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const BRANCH: &str = "main";
const MIN_ROWS: usize = 2;
const ORIGIN_URL: &str = "https://example.invalid/origin.git";

struct Fixture {
    _root: tempfile::TempDir,
    path: PathBuf,
    repo: Repository,
    scope: Arc<RepositoryScope>,
    scheduler: GitScheduler,
}

fn commit(repo: &Repository, parents: &[Oid], reference: Option<&str>, message: &str) -> Oid {
    let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let parents: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect();
    let parents: Vec<_> = parents.iter().collect();
    repo.commit(reference, &signature, &signature, message, &tree, &parents).unwrap()
}

fn fixture() -> (Fixture, Oid) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = Repository::init(&path).unwrap();
    let base = commit(&repo, &[], Some("refs/heads/main"), "base");
    repo.set_head("refs/heads/main").unwrap();
    repo.remote("origin", ORIGIN_URL).unwrap();
    repo.reference("refs/remotes/origin/main", base, true, "fixture").unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("branch.main.remote", "origin").unwrap();
    config.set_str("branch.main.merge", "refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    (Fixture { _root: root, path, repo, scope, scheduler }, base)
}

async fn preflight(fixture: &Fixture, branch_name: &str) -> Result<HistoryReorderPreflight, Error> {
    execute_read(
        fixture.scope.clone(),
        &fixture.scheduler,
        ReadServices::default(),
        fixture.path.clone(),
        ReadOperation::HistoryReorderPreflight { branch_name: branch_name.to_string() },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .and_then(|result| result.into_history_reorder_preflight())
}

#[tokio::test]
async fn plain_picks_are_reorderable() {
    let (fixture, base) = fixture();
    let first = commit(&fixture.repo, &[base], Some("refs/heads/main"), "first");
    let second = commit(&fixture.repo, &[first], Some("refs/heads/main"), "second");
    let HistoryReorderPreflight::Reorderable { plan, rows } =
        preflight(&fixture, BRANCH).await.unwrap()
    else {
        panic!("plain picks must be reorderable");
    };
    assert!(rows.len() >= MIN_ROWS);
    assert_eq!(plan.steps.len(), rows.len());
    assert_eq!(rows[0].commit_oid, first.to_string());
    assert_eq!(rows[1].commit_oid, second.to_string());
    assert!(rows.iter().all(|row| row.refusal.is_none()));
}

#[tokio::test]
async fn commit_reachable_from_another_remote_is_refused_per_row() {
    let (fixture, base) = fixture();
    let first = commit(&fixture.repo, &[base], Some("refs/heads/main"), "first");
    let second = commit(&fixture.repo, &[first], Some("refs/heads/main"), "second");
    fixture.repo.reference("refs/remotes/other/shared", first, true, "fixture").unwrap();
    let HistoryReorderPreflight::Reorderable { rows, .. } =
        preflight(&fixture, BRANCH).await.unwrap()
    else {
        panic!("published rows must not refuse the whole branch");
    };
    assert!(rows.len() >= MIN_ROWS);
    assert_eq!(rows[0].commit_oid, first.to_string());
    assert_eq!(rows[0].refusal, Some(HistoryReorderRowRefusal::Published));
    assert_eq!(rows[1].commit_oid, second.to_string());
    assert_eq!(rows[1].refusal, None);
}

#[tokio::test]
async fn merge_commit_in_range_is_refused() {
    let (fixture, base) = fixture();
    let side = commit(&fixture.repo, &[base], None, "side");
    let first = commit(&fixture.repo, &[base], Some("refs/heads/main"), "first");
    let merge = commit(&fixture.repo, &[first, side], Some("refs/heads/main"), "merge");
    let result = preflight(&fixture, BRANCH).await.unwrap();
    let HistoryReorderPreflight::Refused {
        reason: HistoryReorderRefusal::MergeCommit { merge_oid },
    } = result
    else {
        panic!("a merge in range must be refused: {result:?}");
    };
    assert_eq!(merge_oid, merge.to_string());
}

#[tokio::test]
async fn branch_behind_its_upstream_is_refused() {
    let (fixture, base) = fixture();
    let first = commit(&fixture.repo, &[base], Some("refs/heads/main"), "first");
    commit(&fixture.repo, &[first], Some("refs/heads/main"), "second");
    let remote_only = commit(&fixture.repo, &[base], None, "remote only");
    fixture.repo.reference("refs/remotes/origin/main", remote_only, true, "fixture").unwrap();
    let result = preflight(&fixture, BRANCH).await.unwrap();
    assert!(
        matches!(
            result,
            HistoryReorderPreflight::Refused { reason: HistoryReorderRefusal::BehindUpstream }
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn single_unpublished_commit_has_no_range() {
    let (fixture, base) = fixture();
    commit(&fixture.repo, &[base], Some("refs/heads/main"), "only");
    let result = preflight(&fixture, BRANCH).await.unwrap();
    assert!(
        matches!(
            result,
            HistoryReorderPreflight::Refused { reason: HistoryReorderRefusal::NoRange }
        ),
        "{result:?}"
    );
}

#[tokio::test]
async fn unknown_branch_fails_instead_of_falling_back() {
    let (fixture, _base) = fixture();
    let error = preflight(&fixture, "missing").await.unwrap_err();
    assert!(matches!(error, Error::RevisionNotFound { .. }), "{error:?}");
}
