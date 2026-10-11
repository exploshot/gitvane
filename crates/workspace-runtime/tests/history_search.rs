use std::path::Path;
use std::sync::Arc;

use shared_types::{
    HistorySearchHit, HistorySearchMode, HistorySearchOutcome, HistorySearchRequest, JobId,
    JobPhase,
};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

#[tokio::test]
async fn history_search_uses_the_repository_scheduler_and_reports_examined_commits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let repo = git2::Repository::init(path).unwrap();
    std::fs::write(path.join("code.txt"), "needle\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("code.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Search", "search@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "add", &tree, &[]).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(path).unwrap(),
            path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let job = JobId { query_key: "history-search-test".into(), sequence: 1 };
    let result = execute_read(
        scope,
        &scheduler,
        ReadServices::default(),
        path.to_path_buf(),
        ReadOperation::HistorySearch {
            request: HistorySearchRequest {
                mode: HistorySearchMode::Occurrences,
                pattern: "needle".into(),
                path: None,
            },
        },
        Some(job.clone()),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap();
    let ReadResult::HistorySearch(outcome) = result else {
        panic!("history search result expected")
    };
    assert_eq!(outcome.examined, 1);
    assert_eq!(outcome.hits.len(), 1);
    let progress = scheduler.poll(&job).unwrap();
    assert_eq!(progress.completed_units, outcome.examined);
    assert!(matches!(progress.phase, JobPhase::Succeeded));
}

#[test]
fn history_search_rejects_duplicate_remote_hits() {
    let request = ReadOperation::HistorySearch {
        request: HistorySearchRequest {
            mode: HistorySearchMode::Occurrences,
            pattern: "needle".into(),
            path: None,
        },
    };
    let hit = HistorySearchHit { sha: "a".repeat(40), summary: "add".into() };
    let hits = vec![hit.clone(), hit];
    assert_eq!(hits.len(), 2);
    let result =
        ReadResult::HistorySearch(HistorySearchOutcome { hits, examined: 2, truncated: false });
    assert!(result.validate_indexed_history(&request).is_err());
}
