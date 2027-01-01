use std::fs;
use std::path::{Path, PathBuf};

use git2::{Index, Repository, Signature};
use shared_errors::{AgentToolingRejection, Error, MicroVmRefusal};
use shared_types::{AgentRunId, WorktreeId};
use tempfile::TempDir;

use git_engine::{
    CloneCancelHandle, MICROVM_WORKTREE_GIT_DIRECTORY, discard_unstarted_microvm_worktree_gitdir,
    reconcile_microvm_worktree_gitdir, stage_microvm_worktree_gitdir,
};

const AUTHOR: &str = "Snapshot Test";
const EMAIL: &str = "snapshot@example.test";
const CASE_PATHS: [&str; 3] = ["Cargo.lock", "CLAUDE.md", "ci/x"];
const CASE_CHANGED_PATH: &str = "Cargo.lock";
const CASE_INITIAL_CONTENT: &[u8] = b"initial index entry\n";
const CASE_CHANGED_CONTENT: &[u8] = b"changed index entry\n";
const CASE_CONFIG_KEY: &str = "core.ignorecase";
const CASE_REPOSITORY_DIRECTORY: &str = "case-host";
const CASE_COMMIT_MESSAGE: &str = "case index";
const CASE_RUN_BYTES: [u8; 16] = [54; 16];
const CASE_WORKTREE_BYTES: [u8; 16] = [55; 16];
const CASE_INDEX_STAGE: i32 = 0;
const GUEST_WORKTREE_ROOT: &str = "/worktree";
const INDEX_FILE: &str = "index";
const CHECKSUM: [u8; 20] = [0; 20];
const LONG_HISTORY_COMMITS: i64 = 300;
const MAX_GUEST_FILES: usize = 20;
const BARE_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tbare = true\n";

fn case_insensitive_worktree() -> (TempDir, PathBuf, Vec<Vec<u8>>) {
    let root = tempfile::tempdir().expect("temporary root");
    let repository_path = root.path().join(CASE_REPOSITORY_DIRECTORY);
    let repo = Repository::init(&repository_path).expect("host repository");
    repo.config()
        .expect("host config")
        .set_bool(CASE_CONFIG_KEY, true)
        .expect("case-insensitive host config");
    let mut index = repo.index().expect("host index");
    for path in CASE_PATHS {
        let file = repository_path.join(path);
        fs::create_dir_all(file.parent().expect("file parent")).expect("file directory");
        fs::write(file, CASE_INITIAL_CONTENT).expect("host file");
        index.add_path(Path::new(path)).expect("stage host file");
    }
    index.write().expect("write host index");
    let tree_id = index.write_tree().expect("host tree id");
    let tree = repo.find_tree(tree_id).expect("host tree");
    let author = Signature::now(AUTHOR, EMAIL).expect("host author");
    repo.commit(Some("HEAD"), &author, &author, CASE_COMMIT_MESSAGE, &tree, &[])
        .expect("host commit");
    let identity = git_engine::create_agent_worktree(
        repository_path.to_str().expect("host path"),
        AgentRunId::from_bytes(CASE_RUN_BYTES),
        WorktreeId::from_bytes(CASE_WORKTREE_BYTES),
    )
    .expect("linked agent worktree");
    let byte_order = assert_case_insensitive_index(&identity.canonical_path);
    (root, identity.canonical_path, byte_order)
}

fn assert_case_insensitive_index(worktree: &Path) -> Vec<Vec<u8>> {
    let repo = Repository::open(worktree).expect("linked repository");
    assert!(repo.config().expect("linked config").get_bool(CASE_CONFIG_KEY).expect("ignorecase"));
    let paths: Vec<_> =
        repo.index().expect("linked index").iter().map(|entry| entry.path).collect();
    assert!(paths.len() >= CASE_PATHS.len());
    for path in CASE_PATHS {
        assert!(paths.iter().any(|entry| entry == path.as_bytes()));
    }
    let mut byte_order = paths.clone();
    byte_order.sort();
    let mut case_insensitive_order = paths.clone();
    case_insensitive_order.sort_by(|left, right| {
        left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()).then_with(|| left.cmp(right))
    });
    assert_ne!(byte_order, case_insensitive_order);
    assert_eq!(paths, case_insensitive_order);
    byte_order
}

#[test]
fn case_insensitive_host_index_stages_reuses_and_discards_guest_gitdir() {
    let (_root, worktree, byte_order) = case_insensitive_worktree();
    let guest_path = PathBuf::from(GUEST_WORKTREE_ROOT).join(MICROVM_WORKTREE_GIT_DIRECTORY);
    assert_eq!(
        stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage guest"),
        guest_path
    );
    let staged = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let guest_index = Index::open(&staged.join(INDEX_FILE)).expect("guest index");
    let guest_paths: Vec<_> = guest_index.iter().map(|entry| entry.path).collect();
    assert_eq!(guest_paths, byte_order);
    assert_eq!(
        stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("reuse guest"),
        guest_path
    );
    discard_unstarted_microvm_worktree_gitdir(&worktree).expect("discard guest");
    assert!(!staged.exists());
}

#[test]
fn case_insensitive_host_index_change_is_refused_after_staging() {
    let (_root, worktree, _) = case_insensitive_worktree();
    stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage guest");
    let repo = Repository::open(&worktree).expect("linked repository");
    let original = repo
        .index()
        .expect("original index")
        .get_path(Path::new(CASE_CHANGED_PATH), CASE_INDEX_STAGE)
        .expect("original entry")
        .id;
    fs::write(worktree.join(CASE_CHANGED_PATH), CASE_CHANGED_CONTENT).expect("change host file");
    let mut index = repo.index().expect("changed index");
    index.add_path(Path::new(CASE_CHANGED_PATH)).expect("stage changed file");
    index.write().expect("write changed index");
    let changed =
        index.get_path(Path::new(CASE_CHANGED_PATH), CASE_INDEX_STAGE).expect("changed entry").id;
    assert_ne!(original, changed);
    assert_case_insensitive_index(&worktree);
    let error = stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new())
        .expect_err("changed index refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. }));
    let error = discard_unstarted_microvm_worktree_gitdir(&worktree)
        .expect_err("changed index discard refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. }));
}

#[test]
fn a_guest_index_that_needs_another_file_or_tree_is_refused() {
    let (_root, worktree, _) = case_insensitive_worktree();
    stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage guest");
    let file = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY).join(INDEX_FILE);
    let index = fs::read(&file).expect("guest index");
    let entries = &index[..index.len() - CHECKSUM.len()];
    fs::write(&file, [entries, b"sdir\0\0\0\0", &CHECKSUM].concat()).expect("sparse guest index");
    let error = discard_unstarted_microvm_worktree_gitdir(&worktree).expect_err("sparse refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. }));
    fs::write(&file, index).expect("plain guest index");
    discard_unstarted_microvm_worktree_gitdir(&worktree).expect("discard guest");
}

fn committed(repo: &Repository, parent: git2::Oid, author: &str, seconds: i64) -> git2::Oid {
    let time = git2::Time::new(seconds, 0);
    let author = Signature::new(AUTHOR, author, &time).expect("author");
    let committer = Signature::new(AUTHOR, EMAIL, &time).expect("committer");
    let parent = repo.find_commit(parent).expect("parent");
    let tree = parent.tree().expect("tree");
    let message = "fixture";
    repo.commit(None, &author, &committer, message, &tree, &[&parent]).expect("commit")
}

#[test]
fn oversized_guest_reflog_is_skipped_without_refusing_the_harvest() {
    let (_root, worktree, _) = case_insensitive_worktree();
    git_engine::stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage");
    let logs = worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).join("logs");
    fs::create_dir_all(&logs).expect("logs");
    fs::write(logs.join("HEAD"), vec![b'\n'; 20_000]).expect("oversized reflog");

    git_engine::reconcile_microvm_worktree_gitdir(&worktree).expect("harvest");

    assert!(!worktree.join(git_engine::MICROVM_WORKTREE_GIT_DIRECTORY).exists());
}

#[test]
fn only_commits_of_the_run_identity_since_its_start_count_as_created() {
    let (_root, worktree, _) = case_insensitive_worktree();
    let repo = Repository::open(&worktree).expect("linked repository");
    let base = repo.head().expect("head").peel_to_commit().expect("base").id();
    let start = 1_000;
    let before = committed(&repo, base, EMAIL, start - 1);
    let replayed = committed(&repo, before, "someone@example.com", start);
    let written = committed(&repo, replayed, EMAIL, start);
    let mut log = repo.reflog("HEAD").expect("reflog");
    let who = Signature::now(AUTHOR, EMAIL).expect("signature");
    for (oid, message) in [(before, "commit: a"), (replayed, "cherry-pick: b"), (written, "am: c")]
    {
        log.append(oid, &who, Some(message)).expect("entry");
    }
    log.write().expect("write");

    let created = |sandboxed| {
        let (base, head) = (base.to_string(), written.to_string());
        git_engine::worktree_created_commits(&worktree, &base, &head, start, sandboxed)
            .expect("created")
    };

    assert_eq!(created(false), [written.to_string()]);
    assert!(created(true).is_empty());
}

fn files_below(directory: &Path) -> usize {
    fs::read_dir(directory)
        .expect("guest directory")
        .map(|entry| entry.expect("guest entry").path())
        .map(|path| if path.is_dir() { files_below(&path) } else { 1 })
        .sum()
}

#[test]
fn a_long_history_reaches_the_guest_as_a_few_files_and_its_new_commit_comes_back() {
    let (_root, worktree, _) = case_insensitive_worktree();
    let repo = Repository::open(&worktree).expect("linked repository");
    let first = repo.head().expect("head").target().expect("first commit");
    let head = (1..=LONG_HISTORY_COMMITS)
        .fold(first, |parent, seconds| committed(&repo, parent, EMAIL, seconds));
    repo.set_head_detached(head).expect("long history");
    let unreachable = committed(&repo, head, EMAIL, LONG_HISTORY_COMMITS + 1);
    let secret = repo.blob(b"never committed\n").expect("unreachable blob");

    stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage guest");

    let staged = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    assert!(files_below(&staged) <= MAX_GUEST_FILES, "{} files", files_below(&staged));
    fs::write(staged.join("config"), BARE_CONFIG).expect("bare guest config");
    let guest = Repository::open_bare(&staged).expect("guest repository");
    let objects = guest.odb().expect("guest objects");
    assert!(objects.exists(head));
    assert!(!objects.exists(unreachable) && !objects.exists(secret) && !objects.exists(first));
    assert!(guest.is_shallow());
    let mut walk = guest.revwalk().expect("guest history");
    walk.push_head().expect("guest head");
    let commits = walk.collect::<Result<Vec<_>, _>>().expect("readable guest history").len();
    assert!(commits > 1 && commits < LONG_HISTORY_COMMITS as usize);

    let blob = guest.blob(b"from the guest\n").expect("guest blob");
    let parent = guest.find_commit(head).expect("guest parent");
    let parent_tree = parent.tree().expect("parent tree");
    let mut tree = guest.treebuilder(Some(&parent_tree)).expect("guest tree");
    tree.insert("guest-file", blob, 0o100644).expect("guest entry");
    let tree = guest.find_tree(tree.write().expect("tree id")).expect("guest tree");
    let author = Signature::now(AUTHOR, EMAIL).expect("guest author");
    let created = guest
        .commit(Some("HEAD"), &author, &author, "guest", &tree, &[&parent])
        .expect("guest commit");

    reconcile_microvm_worktree_gitdir(&worktree).expect("harvest");

    let host = Repository::open(&worktree).expect("host repository");
    assert_eq!(host.head().expect("host head").target(), Some(created));
    assert_eq!(host.find_blob(blob).expect("harvested blob").content(), b"from the guest\n");
    assert!(host.graph_descendant_of(created, first).expect("whole host history"));
    assert!(!host.is_shallow());
}

#[test]
fn a_cancelled_stage_leaves_nothing_behind() {
    let (_root, worktree, _) = case_insensitive_worktree();
    let before = files_below(&worktree);
    let cancel = CloneCancelHandle::new();
    cancel.cancel();

    let error = stage_microvm_worktree_gitdir(&worktree, &cancel).expect_err("cancelled stage");

    assert!(matches!(error, Error::AgentTooling { reason: AgentToolingRejection::Cancelled }));
    assert_eq!(files_below(&worktree), before);
    stage_microvm_worktree_gitdir(&worktree, &CloneCancelHandle::new()).expect("stage again");
}
