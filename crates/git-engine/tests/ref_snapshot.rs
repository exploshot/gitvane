use std::collections::BTreeSet;

use git_engine::{
    CommitGraphRefSnapshot, GraphPageLimits, GraphPageSession, capture_commit_graph_refs,
    capture_commit_history_snapshot, get_commit_graph_from_snapshot, stream_commit_history,
    stream_first_parent_history, with_repository_binding,
};
use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::CommitNode;
use tempfile::TempDir;

struct Fixture {
    repo: Repository,
    directory: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let repo = Repository::init(directory.path()).expect("repository");
        Self { repo, directory }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().expect("UTF-8 path")
    }

    fn commit(&self, message: &str, parents: &[Oid]) -> Oid {
        let signature = Signature::now("Snapshot", "snapshot@example.test").expect("signature");
        let tree_oid = self.repo.treebuilder(None).expect("tree builder").write().expect("tree");
        let tree = self.repo.find_tree(tree_oid).expect("tree object");
        let parents: Vec<_> =
            parents.iter().map(|oid| self.repo.find_commit(*oid).unwrap()).collect();
        let parents: Vec<_> = parents.iter().collect();
        self.repo.commit(None, &signature, &signature, message, &tree, &parents).expect("commit")
    }

    fn branch(&self, name: &str, oid: Oid) {
        self.repo.reference(name, oid, true, "snapshot fixture").expect("reference");
    }

    fn snapshot(&self) -> CommitGraphRefSnapshot {
        capture_commit_graph_refs(self.path()).expect("snapshot")
    }
}

fn key(snapshot: &CommitGraphRefSnapshot) -> Vec<u8> {
    let tips: Vec<_> = snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
    store::commit_graph_cache_key(snapshot.repository_id(), &tips)
}

fn assert_graph(nodes: &[CommitNode], expected: &[Oid]) {
    assert!(!nodes.is_empty(), "runtime graph population must be nonzero");
    assert_eq!(nodes.len(), expected.len());
    let actual: BTreeSet<_> = nodes.iter().map(|node| node.sha.clone()).collect();
    let expected: BTreeSet<_> = expected.iter().map(ToString::to_string).collect();
    assert_eq!(actual.len(), nodes.len(), "no duplicate commits");
    assert_eq!(actual, expected);
}

#[cfg(unix)]
#[test]
fn captured_reads_refuse_replaced_main_git_directory() {
    let fixture = Fixture::new();
    let original = fixture.commit("original", &[]);
    fixture.branch("refs/heads/main", original);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let graph = fixture.snapshot();
    let history = capture_commit_history_snapshot(fixture.path(), None, || Ok(())).unwrap();
    let metadata = git_engine::repository_metadata(fixture.path()).unwrap();
    let replacement = fixture.directory.path().join("replacement");
    Repository::init(&replacement).unwrap();
    let gitdir = fixture.directory.path().join(".git");
    std::fs::rename(&gitdir, fixture.directory.path().join("old.git")).unwrap();
    std::fs::rename(replacement.join(".git"), &gitdir).unwrap();
    let result = with_repository_binding(fixture.directory.path(), &metadata, || {
        assert!(matches!(
            get_commit_graph_from_snapshot(&graph),
            Err(Error::RepositoryMetadataChanged { role: "common directory", path })
                if path == gitdir
        ));
        assert!(matches!(
            stream_commit_history(&history, 1, || Ok(()), |_, _| Ok(())),
            Err(Error::RepositoryMetadataChanged { role: "common directory", path })
                if path == gitdir
        ));
        assert!(matches!(
            stream_first_parent_history(
                &history,
                "refs/heads/main",
                &original.to_string(),
                || Ok(()),
                |_| Ok(()),
            ),
            Err(Error::RepositoryMetadataChanged { role: "common directory", path })
                if path == gitdir
        ));
        assert!(matches!(
            GraphPageSession::capture(
                fixture.path(),
                GraphPageLimits::default(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                || Ok(())
            ),
            Err(Error::RepositoryMetadataChanged { role: "common directory", path })
                if path == gitdir
        ));
        Ok(())
    });
    assert!(result.is_ok());
}

#[test]
fn moved_branch_cache_miss_and_restarted_hit_use_the_captured_snapshot() {
    let fixture = Fixture::new();
    let original = fixture.commit("original", &[]);
    fixture.branch("refs/heads/main", original);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let snapshot = fixture.snapshot();
    let cache_key = key(&snapshot);
    let replacement = fixture.commit("replacement", &[]);
    fixture.branch("refs/heads/main", replacement);
    let refreshed = fixture.snapshot();
    assert_ne!(cache_key, key(&refreshed));
    let database_path = fixture.directory.path().join("cache.redb");
    let database = store::open_or_create(&database_path).unwrap();
    assert!(store::get_commit_graph(&database, &cache_key).unwrap().is_none());
    let nodes = store::get_or_compute_commit_graph(&database, &cache_key, || {
        get_commit_graph_from_snapshot(&snapshot)
    })
    .unwrap();
    assert_graph(&nodes, &[original]);
    assert_graph(&get_commit_graph_from_snapshot(&refreshed).unwrap(), &[replacement]);
    assert!(store::get_commit_graph(&database, &key(&refreshed)).unwrap().is_none());
    drop(database);
    let database = store::open_or_create(&database_path).unwrap();
    let cached = store::get_or_compute_commit_graph(&database, &cache_key, || {
        panic!("cache hit must not compute or capture refs")
    })
    .unwrap();
    assert_graph(&cached, &[original]);
    assert_eq!(cache_key, key(&snapshot));
}

#[test]
fn prunable_linked_worktree_does_not_block_main_history() {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    let main = fixture.commit("main", &[base]);
    fixture.branch("refs/heads/main", main);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let linked_directory = tempfile::tempdir().unwrap();
    let linked_path = linked_directory.path().join("linked");
    let worktree = fixture.repo.worktree("linked", &linked_path, None).unwrap();
    let linked_repo = Repository::open_from_worktree(&worktree).unwrap();
    let detached = fixture.commit("linked detached", &[base]);
    linked_repo.set_head_detached(detached).unwrap();
    drop(linked_repo);
    std::fs::remove_dir_all(&linked_path).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
    assert!(worktree.is_prunable(None).unwrap());

    let snapshot = fixture.snapshot();
    assert!(!snapshot.tips().iter().any(|tip| tip.name().starts_with("worktree:")));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, main]);
}

#[test]
fn locked_recreated_unrelated_gitlink_does_not_seed_foreign_history() {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    let main = fixture.commit("main", &[base]);
    fixture.branch("refs/heads/main", main);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let linked_directory = tempfile::tempdir().unwrap();
    let linked_path = linked_directory.path().join("linked");
    let worktree = fixture.repo.worktree("linked", &linked_path, None).unwrap();
    worktree.lock(None).unwrap();
    std::fs::remove_dir_all(&linked_path).unwrap();
    std::fs::create_dir(&linked_path).unwrap();
    let foreign = Fixture::new();
    let foreign_oid = foreign.commit("foreign", &[]);
    foreign.branch("refs/heads/main", foreign_oid);
    foreign.repo.set_head("refs/heads/main").unwrap();
    std::fs::write(
        linked_path.join(".git"),
        format!("gitdir: {}\n", foreign.repo.path().display()),
    )
    .unwrap();
    assert!(!worktree.is_prunable(None).unwrap());

    let snapshot = fixture.snapshot();
    assert!(!snapshot.tips().iter().any(|tip| tip.name().starts_with("worktree:")));
    assert!(!snapshot.tips().iter().any(|tip| tip.target_oid() == foreign_oid.to_string()));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, main]);
}
