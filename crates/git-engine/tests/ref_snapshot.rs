use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::Duration;

use git_engine::{
    CommitGraphRefSnapshot, GraphPageLimits, GraphPageSession, capture_commit_graph_refs,
    capture_commit_history_snapshot, get_commit_graph_from_snapshot, stream_commit_history,
    stream_first_parent_history, with_repository_binding,
};
use git2::{Oid, Repository, Signature};
use shared_errors::Error;
use shared_types::CommitNode;
use tempfile::TempDir;

const CHANNEL_TIMEOUT: Duration = Duration::from_secs(30);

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
fn annotated_and_lightweight_tags_keep_their_captured_commit_targets() {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    fixture.branch("refs/heads/main", base);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let annotated = fixture.commit("annotated", &[base]);
    let lightweight = fixture.commit("lightweight", &[base]);
    let object = fixture.repo.find_commit(annotated).unwrap();
    let signature = Signature::now("Snapshot", "snapshot@example.test").unwrap();
    fixture.repo.tag("annotated", object.as_object(), &signature, "tag", false).unwrap();
    fixture.branch("refs/tags/lightweight", lightweight);
    let tag_count = fixture.repo.tag_names(None).unwrap().len();
    assert_eq!(tag_count, 2);
    let snapshot = fixture.snapshot();
    let cache_key = key(&snapshot);
    fixture.repo.tag_delete("annotated").unwrap();
    fixture.repo.tag_delete("lightweight").unwrap();
    assert_eq!(
        snapshot.tips().iter().filter(|tip| tip.name().starts_with("refs/tags/")).count(),
        tag_count
    );
    assert_ne!(cache_key, key(&fixture.snapshot()));
    assert_graph(
        &get_commit_graph_from_snapshot(&snapshot).unwrap(),
        &[base, annotated, lightweight],
    );
}

#[test]
fn detached_head_moves_do_not_change_a_captured_walk() {
    let fixture = Fixture::new();
    let original = fixture.commit("detached original", &[]);
    let replacement = fixture.commit("detached replacement", &[]);
    fixture.repo.set_head_detached(original).unwrap();
    let snapshot = fixture.snapshot();
    fixture.repo.set_head_detached(replacement).unwrap();
    assert_ne!(key(&snapshot), key(&fixture.snapshot()));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[original]);
}

#[test]
fn linked_worktree_head_moves_do_not_change_a_captured_walk() {
    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    fixture.branch("refs/heads/main", base);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let linked_directory = tempfile::tempdir().unwrap();
    let linked_path = linked_directory.path().join("linked");
    let worktree = fixture.repo.worktree("linked", &linked_path, None).unwrap();
    let linked_repo = Repository::open_from_worktree(&worktree).unwrap();
    let detached = fixture.commit("linked detached", &[base]);
    linked_repo.set_head_detached(detached).unwrap();
    let snapshot = fixture.snapshot();
    let linked_snapshot = capture_commit_graph_refs(linked_path.to_str().unwrap()).unwrap();
    assert_ne!(snapshot.repository_id(), linked_snapshot.repository_id());
    assert_ne!(key(&snapshot), key(&linked_snapshot));
    let worktree_count = fixture.repo.worktrees().unwrap().len();
    assert!(worktree_count > 0);
    assert_eq!(
        snapshot.tips().iter().filter(|tip| tip.name().starts_with("worktree:")).count(),
        worktree_count
    );
    linked_repo.set_head_detached(base).unwrap();
    assert_ne!(key(&snapshot), key(&fixture.snapshot()));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, detached]);
    assert_graph(&get_commit_graph_from_snapshot(&linked_snapshot).unwrap(), &[base, detached]);
}

#[cfg(unix)]
#[test]
fn non_utf8_linked_worktree_gitdir_keeps_its_detached_head_seed() {
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let base = fixture.commit("base", &[]);
    fixture.branch("refs/heads/main", base);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let linked_directory = tempfile::tempdir().unwrap();
    let linked_path = linked_directory.path().join("linked");
    let worktree = fixture.repo.worktree("linked", &linked_path, None).unwrap();
    let linked_repo = Repository::open_from_worktree(&worktree).unwrap();
    let detached = fixture.commit("linked detached", &[base]);
    linked_repo.set_head_detached(detached).unwrap();
    let admin_path = fixture.repo.path().join("worktrees").join("linked");
    let admin_alias = linked_directory.path().join(std::ffi::OsStr::from_bytes(b"admin-\xff"));
    std::os::unix::fs::symlink(&admin_path, &admin_alias).unwrap();
    let mut gitlink = b"gitdir: ".to_vec();
    gitlink.extend_from_slice(admin_alias.as_os_str().as_bytes());
    gitlink.push(b'\n');
    std::fs::write(linked_path.join(".git"), &gitlink).unwrap();
    assert!(!worktree.is_prunable(None).unwrap());
    assert!(!gitlink.is_ascii());
    assert_eq!(std::fs::read(linked_path.join(".git")).unwrap(), gitlink);
    assert_eq!(admin_alias.canonicalize().unwrap(), admin_path.canonicalize().unwrap());

    let snapshot = fixture.snapshot();
    let worktree_tips: Vec<_> =
        snapshot.tips().iter().filter(|tip| tip.name().starts_with("worktree:")).collect();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
    assert_eq!(worktree_tips.len(), 1);
    assert_eq!(worktree_tips[0].name(), "worktree:linked:HEAD");
    assert_eq!(worktree_tips[0].target_oid(), detached.to_string());
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, detached]);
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
fn locked_missing_linked_worktree_does_not_block_main_history() {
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
    worktree.lock(None).unwrap();
    drop(linked_repo);
    std::fs::remove_dir_all(&linked_path).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
    assert!(!worktree.is_prunable(None).unwrap());
    assert!(!linked_path.exists());

    let snapshot = fixture.snapshot();
    assert!(!snapshot.tips().iter().any(|tip| tip.name().starts_with("worktree:")));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, main]);
}

#[test]
fn locked_recreated_empty_linked_worktree_does_not_block_main_history() {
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
    worktree.lock(None).unwrap();
    drop(linked_repo);
    std::fs::remove_dir_all(&linked_path).unwrap();
    std::fs::create_dir(&linked_path).unwrap();
    assert_eq!(fixture.repo.worktrees().unwrap().len(), 1);
    assert!(!worktree.is_prunable(None).unwrap());
    assert!(linked_path.try_exists().unwrap());
    assert!(!linked_path.join(".git").try_exists().unwrap());

    let snapshot = fixture.snapshot();
    assert!(!snapshot.tips().iter().any(|tip| tip.name().starts_with("worktree:")));
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[base, main]);
}

#[test]
fn locked_recreated_invalid_gitlink_does_not_block_main_history() {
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
    std::fs::write(linked_path.join(".git"), "invalid gitlink").unwrap();
    assert!(!worktree.is_prunable(None).unwrap());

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

#[test]
fn missing_ancestor_fails_without_publishing_a_partial_cache_entry() {
    let fixture = Fixture::new();
    let ancestor = fixture.commit("ancestor", &[]);
    let tip = fixture.commit("tip", &[ancestor]);
    fixture.branch("refs/heads/main", tip);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let snapshot = fixture.snapshot();
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[ancestor, tip]);
    let oid = ancestor.to_string();
    let object_path = fixture.repo.path().join("objects").join(&oid[..2]).join(&oid[2..]);
    assert!(object_path.is_file());
    std::fs::remove_file(object_path).unwrap();
    let database = store::open_or_create(&fixture.directory.path().join("cache.redb")).unwrap();
    let cache_key = key(&snapshot);
    let result = store::get_or_compute_commit_graph(&database, &cache_key, || {
        get_commit_graph_from_snapshot(&snapshot)
    });
    assert!(matches!(result, Err(shared_errors::Error::Git { .. })));
    assert!(store::get_commit_graph(&database, &cache_key).unwrap().is_none());
}

#[test]
fn concurrent_refresh_finishing_out_of_order_keeps_both_snapshot_keys_correct() {
    let fixture = Fixture::new();
    let original = fixture.commit("original", &[]);
    fixture.branch("refs/heads/main", original);
    fixture.repo.set_head("refs/heads/main").unwrap();
    let snapshot = fixture.snapshot();
    let old_key = key(&snapshot);
    let database = store::open_or_create(&fixture.directory.path().join("cache.redb")).unwrap();
    let (started_tx, started_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let database_ref = &database;
        let old_key_ref = &old_key;
        let older = scope.spawn(move || {
            store::get_or_compute_commit_graph(database_ref, old_key_ref, || {
                started_tx.send(()).unwrap();
                resume_rx.recv_timeout(CHANNEL_TIMEOUT).unwrap();
                get_commit_graph_from_snapshot(&snapshot)
            })
            .unwrap()
        });
        started_rx.recv_timeout(CHANNEL_TIMEOUT).unwrap();
        let replacement = fixture.commit("replacement", &[]);
        fixture.branch("refs/heads/main", replacement);
        let refreshed = fixture.snapshot();
        let new_key = key(&refreshed);
        assert_ne!(old_key, new_key);
        let newer = store::get_or_compute_commit_graph(&database, &new_key, || {
            get_commit_graph_from_snapshot(&refreshed)
        })
        .unwrap();
        assert_graph(&newer, &[replacement]);
        resume_tx.send(()).unwrap();
        assert_graph(&older.join().unwrap(), &[original]);
        assert_graph(&store::get_commit_graph(&database, &old_key).unwrap().unwrap(), &[original]);
        assert_graph(
            &store::get_commit_graph(&database, &new_key).unwrap().unwrap(),
            &[replacement],
        );
    });
}

#[test]
fn snapshots_are_canonical_and_preserve_the_existing_cache_key_encoding() {
    let fixture = Fixture::new();
    let oid = fixture.commit("base", &[]);
    fixture.branch("refs/heads/z", oid);
    fixture.branch("refs/heads/a", oid);
    fixture.repo.set_head("refs/heads/a").unwrap();
    let snapshot = fixture.snapshot();
    let tips: Vec<_> = snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
    assert!(tips.len() > 1);
    assert!(tips.windows(2).all(|pair| pair[0] < pair[1]));
    let mut reversed = tips.clone();
    reversed.reverse();
    assert_eq!(key(&snapshot), store::commit_graph_cache_key(snapshot.repository_id(), &reversed));
    fixture.repo.find_reference("refs/heads/z").unwrap().delete().unwrap();
    fixture.branch("refs/heads/z", oid);
    assert_eq!(snapshot, fixture.snapshot());
    assert_graph(&get_commit_graph_from_snapshot(&snapshot).unwrap(), &[oid]);
}
