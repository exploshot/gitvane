use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use git2::{Index, Oid, Repository, Signature};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal};
use shared_types::{AgentRunId, WorktreeId};
use tempfile::TempDir;

use git_engine::{
    AgentSnapshotSession, MICROVM_WORKTREE_GIT_DIRECTORY, ObjectSnapshot,
    create_agent_object_snapshot, discard_unstarted_microvm_worktree_gitdir, harvest_microvm_ref,
    stage_microvm_worktree_gitdir,
};

const RUN_BYTES: [u8; 16] = [53; 16];
const FENCE: u64 = 17;
const STALE_FENCE: u64 = 18;
const AUTHOR: &str = "Snapshot Test";
const EMAIL: &str = "snapshot@example.test";
const PARENT_CONTENT: &[u8] = b"parent content\n";
const BASE_CONTENT: &[u8] = b"base content\n";
const UNREACHABLE_CONTENT: &[u8] = b"unreachable secret\n";
const GUEST_CONFIG: &str = "[core]\n\thooksPath = hooks\n[filter \"unsafe\"]\n\tclean = echo unsafe\n\tsmudge = echo unsafe\n[include]\n\tpath = /missing/guest-config\n[credential]\n\thelper = echo unsafe\n";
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

struct Fixture {
    _root: TempDir,
    repo: Repository,
    session: AgentSnapshotSession,
    parent: Oid,
    parent_tree: Oid,
    parent_blob: Oid,
    base: Oid,
    tree: Oid,
    blob: Oid,
    unreachable: Oid,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary root");
        let repo = Repository::init(root.path().join("host")).expect("host repository");
        let parent_blob = repo.blob(PARENT_CONTENT).expect("parent blob");
        let mut parent_builder = repo.treebuilder(None).expect("parent tree builder");
        parent_builder.insert("file.txt", parent_blob, 0o100644).expect("parent tree entry");
        let parent_tree = parent_builder.write().expect("parent tree");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let parent_tree_object = repo.find_tree(parent_tree).expect("parent tree lookup");
        let parent = repo
            .commit(Some("HEAD"), &signature, &signature, "parent", &parent_tree_object, &[])
            .expect("parent commit");
        let blob = repo.blob(BASE_CONTENT).expect("base blob");
        let mut builder = repo.treebuilder(None).expect("tree builder");
        builder.insert("file.txt", blob, 0o100644).expect("tree entry");
        let tree = builder.write().expect("base tree");
        let base_tree = repo.find_tree(tree).expect("tree lookup");
        let parent_commit = repo.find_commit(parent).expect("parent lookup");
        let base = repo
            .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[&parent_commit])
            .expect("base commit");
        drop((parent_builder, parent_tree_object, builder, base_tree, parent_commit));
        let unreachable = repo.blob(UNREACHABLE_CONTENT).expect("unreachable blob");
        fs::create_dir(root.path().join("session")).expect("session directory");
        let session = AgentSnapshotSession::new(
            root.path().join("session"),
            AgentRunId::from_bytes(RUN_BYTES),
            base,
        );
        Self {
            _root: root,
            repo,
            session,
            parent,
            parent_tree,
            parent_blob,
            base,
            tree,
            blob,
            unreachable,
        }
    }

    fn snapshot(&self) -> ObjectSnapshot {
        create_agent_object_snapshot(&self.repo, &self.session, FENCE).expect("snapshot")
    }

    fn namespace(&self) -> String {
        format!("refs/gitvane/agents/{}/result", AgentRunId::from_bytes(RUN_BYTES))
    }

    fn guest(&self, snapshot: &ObjectSnapshot, reference: &str) -> (Repository, Oid) {
        let guest = Repository::init_bare(snapshot.guest_gitdir_path()).expect("guest repository");
        fs::write(
            snapshot.guest_gitdir_path().join("objects/info/alternates"),
            format!("{}\n", snapshot.objects_path().display()),
        )
        .expect("snapshot alternate");
        let hooks = snapshot.guest_gitdir_path().join("hooks");
        fs::create_dir_all(&hooks).expect("guest hooks");
        fs::write(
            hooks.join("pre-push"),
            format!(
                "#!/bin/sh\ntouch {}\n",
                snapshot.guest_gitdir_path().join("guest-hook-ran").display()
            ),
        )
        .expect("guest hook");
        let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
        let tree = guest.find_tree(self.tree).expect("snapshot tree through alternate");
        let base = guest.find_commit(self.base).expect("snapshot parent through alternate");
        let target = guest
            .commit(Some(reference), &signature, &signature, "guest", &tree, &[&base])
            .expect("guest commit");
        let config_path = snapshot.guest_gitdir_path().join("config");
        let original = fs::read_to_string(&config_path).expect("original guest config");
        let fsmonitor_marker = snapshot.guest_gitdir_path().join("fsmonitor-ran");
        fs::write(
            config_path,
            format!(
                "{original}\n[core]\n\tfsmonitor = touch {}\n{GUEST_CONFIG}",
                fsmonitor_marker.display()
            ),
        )
        .expect("hostile guest config");
        drop((tree, base));
        (guest, target)
    }
}

fn directory_digest(path: &Path) -> (String, usize) {
    let mut paths = Vec::<PathBuf>::new();
    let mut pending = vec![path.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).expect("directory entries") {
            let entry = entry.expect("directory entry");
            if entry.file_type().expect("entry type").is_dir() {
                pending.push(entry.path());
            } else {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    assert!(!paths.is_empty());
    let mut digest = Sha256::new();
    for file in &paths {
        digest.update(file.strip_prefix(path).expect("relative path").to_string_lossy().as_bytes());
        digest.update(fs::read(file).expect("file bytes"));
    }
    (format!("{:x}", digest.finalize()), paths.len())
}

#[test]
fn snapshot_contains_reachable_objects_without_writing_host_gitdir() {
    let fixture = Fixture::new();
    fixture
        .repo
        .config()
        .expect("host config")
        .set_str("core.fsmonitor", "echo unsafe")
        .expect("host fsmonitor");
    let before = directory_digest(fixture.repo.path());
    let snapshot = fixture.snapshot();
    let after = directory_digest(fixture.repo.path());
    assert_eq!(before, after);
    let bare = Repository::open_bare(snapshot.objects_path().parent().expect("snapshot root"))
        .expect("snapshot repository");
    let odb = bare.odb().expect("snapshot object database");
    let reachable = [
        fixture.base,
        fixture.tree,
        fixture.blob,
        fixture.parent,
        fixture.parent_tree,
        fixture.parent_blob,
    ];
    assert!(!reachable.is_empty());
    assert_eq!(snapshot.object_count(), reachable.len());
    for oid in reachable {
        assert!(odb.exists(oid));
    }
    assert!(!odb.exists(fixture.unreachable));
}

#[test]
fn snapshot_config_has_no_hostile_settings_or_hooks() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let objects = snapshot.objects_path();
    let root = objects.parent().expect("snapshot root");
    let config = fs::read_to_string(root.join("config")).expect("snapshot config");
    assert!(config.contains("bare = true"));
    for forbidden in ["fsmonitor", "hooksPath", "filter", "include", "credential", "sshCommand"] {
        assert!(!config.contains(forbidden));
    }
    assert!(!root.join("hooks").exists());
    assert!(!root.join("objects/info/alternates").exists());
}

#[test]
fn harvest_imports_only_the_requested_session_ref_without_guest_hooks() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    let (_guest, target) = fixture.guest(&snapshot, &namespace);
    let harvested = harvest_microvm_ref(&snapshot, FENCE, &namespace).expect("harvest");
    assert_eq!(harvested.target, target);
    assert_eq!(harvested.ref_name, namespace);
    assert!(harvested.object_count > snapshot.object_count());
    let refs: Vec<_> = fixture
        .repo
        .references_glob("refs/gitvane/agents/*/*")
        .expect("agent references")
        .collect::<Result<_, _>>()
        .expect("reference entries");
    assert!(!refs.is_empty());
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].target(), Some(target));
    assert!(!snapshot.guest_gitdir_path().join("guest-hook-ran").exists());
    assert!(!snapshot.guest_gitdir_path().join("fsmonitor-ran").exists());
    assert!(!fixture.repo.path().join("guest-hook-ran").exists());
}

#[test]
fn harvest_replaces_guest_alternates_and_config_before_opening() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    let (_guest, target) = fixture.guest(&snapshot, &namespace);
    fs::write(
        snapshot.guest_gitdir_path().join("objects/info/alternates"),
        "/host/private.git/objects\n",
    )
    .expect("hostile alternate");
    let harvested = harvest_microvm_ref(&snapshot, FENCE, &namespace).expect("sanitized harvest");
    assert_eq!(harvested.target, target);
    let alternate =
        fs::read_to_string(snapshot.guest_gitdir_path().join("objects/info/alternates"))
            .expect("sanitized alternate");
    assert_eq!(alternate, format!("{}\n", snapshot.objects_path().display()));
    let config = fs::read_to_string(snapshot.guest_gitdir_path().join("config"))
        .expect("sanitized guest config");
    assert!(!config.contains("fsmonitor"));
    assert!(!config.contains("include"));
}

#[cfg(unix)]
#[test]
fn harvest_refuses_a_guest_symlink_to_host_config() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    fixture.guest(&snapshot, &namespace);
    let alternate = snapshot.guest_gitdir_path().join("objects/info/alternates");
    let host_config = fixture.repo.path().join("config");
    let before = fs::read(&host_config).expect("host config");
    fs::remove_file(&alternate).expect("remove guest alternate");
    symlink(&host_config, &alternate).expect("guest alternate symlink");
    let error =
        harvest_microvm_ref(&snapshot, FENCE, &namespace).expect_err("guest symlink refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert_eq!(fs::read(host_config).expect("host config after harvest"), before);
    assert!(fixture.repo.find_reference(&namespace).is_err());
}

#[cfg(unix)]
#[test]
fn harvest_refuses_a_symlink_in_snapshot_objects() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    fixture.guest(&snapshot, &namespace);
    let snapshot_objects = snapshot.objects_path();
    let host_objects = fixture.repo.path().join("objects");
    let before = directory_digest(fixture.repo.path());
    fs::rename(&snapshot_objects, snapshot_objects.with_file_name("objects-hidden"))
        .expect("move snapshot objects");
    symlink(&host_objects, &snapshot_objects).expect("snapshot objects symlink");
    let error =
        harvest_microvm_ref(&snapshot, FENCE, &namespace).expect_err("snapshot symlink refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert_eq!(directory_digest(fixture.repo.path()), before);
    assert!(fixture.repo.find_reference(&namespace).is_err());
}

#[cfg(unix)]
#[test]
fn harvest_refuses_a_replaced_host_gitdir() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    fixture.guest(&snapshot, &namespace);
    let decoy = Repository::init(fixture._root.path().join("decoy")).expect("decoy repository");
    let host_gitdir = fixture.repo.commondir().canonicalize().expect("host gitdir");
    fs::rename(&host_gitdir, fixture._root.path().join("original-gitdir"))
        .expect("move original gitdir");
    symlink(decoy.path(), &host_gitdir).expect("replace host gitdir");
    let error =
        harvest_microvm_ref(&snapshot, FENCE, &namespace).expect_err("replaced gitdir refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert!(decoy.find_reference(&namespace).is_err());
}

#[test]
fn harvest_refuses_a_guest_common_directory_redirect() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    fixture.guest(&snapshot, &namespace);
    let host_gitdir = fixture.repo.path();
    fs::write(
        snapshot.guest_gitdir_path().join("commondir"),
        format!("{}\n", host_gitdir.display()),
    )
    .expect("guest common directory redirect");
    let before = directory_digest(host_gitdir);
    let error = harvest_microvm_ref(&snapshot, FENCE, &namespace)
        .expect_err("common directory redirect refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert_eq!(directory_digest(host_gitdir), before);
    assert!(fixture.repo.find_reference(&namespace).is_err());
}

#[test]
fn harvest_refuses_a_stale_fence() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let error = harvest_microvm_ref(&snapshot, STALE_FENCE, &fixture.namespace())
        .expect_err("stale fence refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. }));
    assert!(fixture.repo.find_reference(&fixture.namespace()).is_err());
}

#[test]
fn harvest_refuses_out_of_namespace_ref() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let outside = "refs/heads/guest-result";
    let (_guest, _) = fixture.guest(&snapshot, outside);
    let error = harvest_microvm_ref(&snapshot, FENCE, outside).expect_err("outside ref refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert!(fixture.repo.find_reference(outside).is_err());
}

#[test]
fn harvest_refuses_a_missing_parent_object() {
    let fixture = Fixture::new();
    let snapshot = fixture.snapshot();
    let namespace = fixture.namespace();
    let (guest, _) = fixture.guest(&snapshot, &namespace);
    let missing_parent =
        Oid::from_str("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").expect("missing parent oid");
    let tree = guest.find_tree(fixture.tree).expect("tree");
    let commit = format!(
        "tree {}\nparent {}\nauthor {} <{}> 0 +0000\ncommitter {} <{}> 0 +0000\n\nbroken\n",
        tree.id(),
        missing_parent,
        AUTHOR,
        EMAIL,
        AUTHOR,
        EMAIL
    );
    let target = guest
        .odb()
        .expect("guest odb")
        .write(git2::ObjectType::Commit, commit.as_bytes())
        .expect("malformed graph commit");
    guest.reference(&namespace, target, true, "test broken graph").expect("broken ref");
    let error =
        harvest_microvm_ref(&snapshot, FENCE, &namespace).expect_err("missing parent refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::HarvestRefused, .. }));
    assert!(fixture.repo.find_reference(&namespace).is_err());
}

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
    assert_eq!(stage_microvm_worktree_gitdir(&worktree).expect("stage guest"), guest_path);
    let staged = worktree.join(MICROVM_WORKTREE_GIT_DIRECTORY);
    let guest_index = Index::open(&staged.join(INDEX_FILE)).expect("guest index");
    let guest_paths: Vec<_> = guest_index.iter().map(|entry| entry.path).collect();
    assert_eq!(guest_paths, byte_order);
    assert_eq!(stage_microvm_worktree_gitdir(&worktree).expect("reuse guest"), guest_path);
    discard_unstarted_microvm_worktree_gitdir(&worktree).expect("discard guest");
    assert!(!staged.exists());
}

#[test]
fn case_insensitive_host_index_change_is_refused_after_staging() {
    let (_root, worktree, _) = case_insensitive_worktree();
    stage_microvm_worktree_gitdir(&worktree).expect("stage guest");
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
    let error = stage_microvm_worktree_gitdir(&worktree).expect_err("changed index refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. }));
    let error = discard_unstarted_microvm_worktree_gitdir(&worktree)
        .expect_err("changed index discard refused");
    assert!(matches!(error, Error::MicroVmRefused { reason: MicroVmRefusal::UnsafeWorktree, .. }));
}
