use std::sync::Arc;

use shared_types::repository_open_preview::RepositoryOpenPreview;
use shared_types::{
    BranchRef, RefKind, RemoteEntry, RepositoryStatus, StatusEntry, WorkingTreeStatus,
};
use workspace_runtime::graph_cache::GraphCacheService;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_open_preview::{
    read_repository_open_preview, repository_open_preview_key, update_repository_refs_preview,
    update_repository_status_preview,
};

fn services(database: &Arc<store::StoreHandle>) -> ReadServices {
    ReadServices {
        remote_credentials: None,
        graph_cache: Some(Arc::new(GraphCacheService::new(Arc::clone(database)).unwrap())),
        graph_pages: None,
        history_index: None,
        review_store: None,
        code_index: None,
    }
}

fn branch(name: &str) -> BranchRef {
    BranchRef {
        name: name.to_string(),
        full_name: format!("refs/heads/{name}"),
        kind: RefKind::LocalBranch,
        remote_name: None,
        target_sha: "a".repeat(40),
        is_head: true,
        upstream: None,
        ahead: 0,
        behind: 0,
    }
}

fn status(dirty_paths: usize) -> RepositoryStatus {
    RepositoryStatus {
        head: Some("main".to_string()),
        head_sha: Some("a".repeat(40)),
        detached: false,
        merge_state: None,
        entries: (0..dirty_paths)
            .map(|index| StatusEntry {
                path: format!("file-{index}.txt"),
                orig_path: None,
                index_status: WorkingTreeStatus::Unmodified,
                worktree_status: WorkingTreeStatus::Modified,
            })
            .collect(),
    }
}

#[test]
fn refs_and_status_written_independently_are_read_back_merged() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let read_services = services(&database);
    let repository = directory.path().join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    update_repository_refs_preview(
        &read_services,
        &repository,
        vec![branch("main")],
        vec![RemoteEntry { name: "origin".to_string(), sanitized_url: "origin".to_string() }],
        Some(vec!["v1".to_string()]),
    )
    .unwrap();
    update_repository_status_preview(&read_services, &repository, status(2)).unwrap();
    let preview = read_repository_open_preview(&read_services, &repository).unwrap().unwrap();
    assert_eq!(preview.branches.len(), 1);
    assert_eq!(preview.branches[0].name, "main");
    assert_eq!(preview.remotes.len(), 1);
    assert_eq!(preview.tags, vec!["v1".to_string()]);
    assert_eq!(preview.status.unwrap().entries.len(), 2);
}

#[test]
fn stored_row_for_a_different_repository_is_dropped_silently() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let read_services = services(&database);
    let repository = directory.path().join("repository");
    std::fs::create_dir_all(&repository).unwrap();
    let key = repository_open_preview_key(&repository).unwrap();
    let foreign = RepositoryOpenPreview::empty("some-other-repository".to_string());
    store::put_repository_open_preview(&database, &key, key.as_bytes(), &foreign).unwrap();
    let preview = read_repository_open_preview(&read_services, &repository).unwrap();
    assert!(preview.is_none());
}
