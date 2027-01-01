use std::path::Path;
use std::sync::Arc;

use shared_types::{RepositoryStatus, StatusEntry, WorkingTreeStatus};
use workspace_runtime::last_status::{known, remember};

fn commit(repository: &git2::Repository, message: &str) -> String {
    let signature = git2::Signature::now("Ada", "ada@example.com").expect("signature");
    let tree = repository.treebuilder(None).and_then(|tree| tree.write()).expect("tree");
    let tree = repository.find_tree(tree).expect("tree");
    let parent = repository.head().ok().map(|head| head.peel_to_commit().expect("parent"));
    let parents: Vec<_> = parent.iter().collect();
    repository
        .commit(Some("HEAD"), &signature, &signature, message, &tree, &parents)
        .expect("commit")
        .to_string()
}

fn open_store(directory: &Path) -> store::SqlStore {
    let sql = store::open_app_sql_store(directory).expect("sql store");
    let cache = store::open_or_create(&directory.join("cache.redb")).expect("cache");
    sql.attach_issue_cache(Arc::new(cache)).expect("attached");
    sql
}

#[test]
fn a_kept_status_is_only_known_for_the_same_branch_and_commit() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head("main").unwrap();
    let repository = git2::Repository::init_opts(work.path(), &options).expect("repository");
    let head_sha = commit(&repository, "first");
    let sql = open_store(data.path());
    let status = RepositoryStatus {
        head: Some("main".to_owned()),
        head_sha: Some(head_sha.clone()),
        detached: false,
        merge_state: None,
        jujutsu: false,
        lore: false,
        stale: false,
        entries: vec![StatusEntry {
            path: "a.rs".to_owned(),
            orig_path: None,
            index_status: WorkingTreeStatus::Unmodified,
            worktree_status: WorkingTreeStatus::Modified,
        }],
    };

    assert!(known(&sql, work.path()).expect("nothing yet").is_none());
    remember(&sql, work.path(), status.clone()).expect("remember");
    let kept = known(&sql, work.path()).expect("read").expect("kept");
    assert_eq!(kept.status.entries.len(), 1);
    assert!(known(&sql, data.path()).expect("other folder").is_none());

    let target = repository.head().expect("head").peel_to_commit().expect("commit");
    repository.branch("other", &target, false).expect("branch");
    repository.set_head("refs/heads/other").expect("switch");
    assert!(known(&sql, work.path()).expect("other branch").is_none());

    repository.set_head("refs/heads/main").expect("switch back");
    assert!(known(&sql, work.path()).expect("same branch").is_some());
    commit(&repository, "second");
    assert!(known(&sql, work.path()).expect("moved head").is_none());

    remember(&sql, work.path(), status).expect("remember again");
    sql.forget_status(work.path()).expect("forget");
    assert!(sql.last_status(work.path()).expect("read").is_none());
}
