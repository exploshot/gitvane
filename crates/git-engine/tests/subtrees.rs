use std::cell::Cell;
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::thread;

use git2::{FileMode, Oid, Repository};
use shared_errors::{Error, SubtreeMutationRefusal, SubtreeTrailerRejection};
use test_support::{configure_identity, isolate_ambient_git_config, signature, write_file};

const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const HEAD_REF: &str = "HEAD";
const README_FILE: &str = "README.md";
const README_BODY: &str = "root\n";
const DISCOVERY_LIMIT: usize = 5_000;
const FETCH_REVOCATION_CHECKPOINT: usize = 4;
const REVOCATION_FILE: &str = "lib.txt";
const REVOCATION_PREFIX: &str = "vendor/lib";
const CONFIGURED_REMOTE_NAME: &str = "origin";
const PUSH_WALK_CHECKPOINT_LIMIT: usize = 3;
const PUSH_WALK_EXHAUSTED_REASON: &str = "push walk budget exhausted";
const SPLIT_TARGET_REF: &str = "refs/heads/split-target";
const OTHER_BRANCH_REF: &str = "refs/heads/other-branch";
const SLASHED_BRANCH_REF: &str = "refs/heads/feature/x";
const REMOTE_TRACKING_REF: &str = "refs/remotes/origin/other-branch";
const TREE_TAG_REF: &str = "refs/tags/tree-tag";
const TAG_REF: &str = "refs/tags/add-only-tag";
const PRIVATE_PREFIX: &str = "vendor/private";
const MINIMUM_LEAKED_COMMITS: usize = 2;
const MINIMUM_FOREIGN_SUBTREES: usize = 1;
const LONG_MAINLINE_COMMITS: usize = DISCOVERY_LIMIT + 1;

fn commit(repository: &Repository, message: &str) -> Oid {
    let mut index = repository.index().unwrap();
    index.read(true).unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    let parents = match repository.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let borrowed: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repository.commit(Some(HEAD_REF), &author, &author, message, &tree, &borrowed).unwrap()
}

fn no_checkpoint() -> Result<(), Error> {
    Ok(())
}

#[test]
fn subtree_source_resolves_configured_remote_and_preserves_its_identity() {
    let remote = Fixture::new();
    let main = Fixture::new();
    let remote_url = remote.path_argument();
    main.repository.remote(CONFIGURED_REMOTE_NAME, &remote_url).unwrap();

    let source = git_engine::subtree_source(
        &main.path_argument(),
        CONFIGURED_REMOTE_NAME,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    assert_eq!(source.url, remote_url);
    let configured = source.configured_remote.expect("configured remote identity");
    assert_eq!(configured.name, CONFIGURED_REMOTE_NAME);
    assert_eq!(configured.url, remote_url);
}

#[test]
fn older_subtree_outside_discovery_window_is_reported_as_incomplete() {
    let fixture = Fixture::new();
    fixture.add_file_under("vendor/old", "lib.txt", "old\n");
    let split = split_oid(0xAB);
    fixture.commit_with_message(&format!(
        "older subtree\n\ngit-subtree-dir: vendor/old\ngit-subtree-split: {split}\n"
    ));
    for _ in 0..DISCOVERY_LIMIT {
        fixture.commit_with_message("later commit");
    }
    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert!(listing.entries.is_empty());
    assert!(!listing.complete);
    assert_eq!(listing.malformed_count, 0);
    let error = git_engine::pull_subtree_with_remote(
        &fixture.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/old".to_owned(),
            remote_url: "https://example.test/lib.git".to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::HistoryIncomplete, .. }
    ));
}

fn split_oid(seed: u8) -> Oid {
    let hex = format!("{seed:02x}").repeat(20);
    Oid::from_str(&hex).unwrap()
}

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
}

impl Fixture {
    fn new() -> Self {
        isolate_ambient_git_config();
        let directory = tempfile::tempdir().unwrap();
        let repository = Repository::init(directory.path()).unwrap();
        write_file(directory.path(), README_FILE, README_BODY);
        let mut index = repository.index().unwrap();
        index.add_path(Path::new(README_FILE)).unwrap();
        index.write().unwrap();
        Self { directory, repository }
    }

    fn path_argument(&self) -> String {
        self.directory.path().to_string_lossy().to_string()
    }

    fn add_file_under(&self, prefix: &str, name: &str, body: &str) {
        let relative = format!("{prefix}/{name}");
        write_file(self.directory.path(), &relative, body);
        let mut index = self.repository.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(&relative)).unwrap();
        index.write().unwrap();
    }

    fn add_root_file(&self, name: &str, body: &str) {
        write_file(self.directory.path(), name, body);
        let mut index = self.repository.index().unwrap();
        index.read(true).unwrap();
        index.add_path(Path::new(name)).unwrap();
        index.write().unwrap();
    }

    fn commit_with_message(&self, message: &str) -> Oid {
        commit(&self.repository, message)
    }
}

#[test]
fn discovers_prefixes_from_add_and_pull_trailers_in_recency_order() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");

    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let split_a = split_oid(0xAA);
    let add_a_oid = fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{split_a}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_a}\n"
    ));

    fixture.add_file_under("vendor/lib-b", "b.txt", "b\n");
    let split_b = split_oid(0xBB);
    let add_b_oid = fixture.commit_with_message(&format!(
        "Add 'vendor/lib-b/' from commit '{split_b}'\n\n\
         git-subtree-dir: vendor/lib-b\n\
         git-subtree-mainline: {add_a_oid}\n\
         git-subtree-split: {split_b}\n"
    ));

    fixture.add_file_under("vendor/lib-a", "a.txt", "a2\n");
    let split_a_pulled = split_oid(0xCC);
    let pull_oid = fixture.commit_with_message(&format!(
        "Merge commit '{split_a_pulled}' into vendor/lib-a\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {add_b_oid}\n\
         git-subtree-split: {split_a_pulled}\n"
    ));

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 2, "expected exactly the two distinct subtree prefixes");

    let lib_a = &listing.entries[0];
    assert_eq!(lib_a.prefix, "vendor/lib-a");
    assert_eq!(lib_a.split_commit.as_deref(), Some(split_a_pulled.to_string().as_str()));
    assert_eq!(lib_a.mainline_commit.as_deref(), Some(add_b_oid.to_string().as_str()));
    assert_eq!(lib_a.last_sync_commit, pull_oid.to_string());
    assert!(lib_a.remote_hint.is_none());

    let lib_b = &listing.entries[1];
    assert_eq!(lib_b.prefix, "vendor/lib-b");
    assert_eq!(lib_b.split_commit.as_deref(), Some(split_b.to_string().as_str()));
    assert_eq!(lib_b.last_sync_commit, add_b_oid.to_string());
}

#[test]
fn malformed_split_trailer_is_skipped_and_walk_continues() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");

    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let split_a = split_oid(0xAA);
    fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{split_a}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_a}\n"
    ));

    fixture.add_file_under("vendor/lib-b", "b.txt", "b\n");
    fixture.commit_with_message(
        "Add 'vendor/lib-b/' from commit\n\n\
         git-subtree-dir: vendor/lib-b\n\
         git-subtree-split: not-a-valid-oid\n",
    );

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "the malformed trailer commit must be skipped, not fatal to the walk"
    );
    assert_eq!(listing.entries[0].prefix, "vendor/lib-a");
    assert!(!listing.complete);
    assert_eq!(listing.malformed_count, 1);
}

#[test]
fn malformed_only_subtree_history_is_incomplete() {
    let fixture = Fixture::new();
    fixture.commit_with_message(
        "malformed subtree\n\ngit-subtree-dir: vendor/lib\ngit-subtree-split: invalid\n",
    );
    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert!(listing.entries.is_empty());
    assert!(!listing.complete);
    assert_eq!(listing.malformed_count, 1);
}

#[test]
fn prefix_with_parent_traversal_is_skipped_not_fatal() {
    let fixture = Fixture::new();
    fixture.commit_with_message("root commit");
    fixture.commit_with_message(
        "Add from commit\n\n\
         git-subtree-dir: ../outside\n",
    );

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert!(
        listing.entries.is_empty(),
        "a parent-traversal prefix must be skipped, not fatal to the walk"
    );
}

#[test]
fn absolute_prefix_is_skipped_not_fatal() {
    let fixture = Fixture::new();
    fixture.commit_with_message("root commit");
    fixture.commit_with_message(
        "Add from commit\n\n\
         git-subtree-dir: /etc/passwd\n",
    );

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert!(
        listing.entries.is_empty(),
        "an absolute prefix must be skipped, not fatal to the walk"
    );
}

#[test]
fn non_utf8_commit_message_is_skipped_not_fatal() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");
    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let split_a = split_oid(0xAA);
    let add_a_oid = fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{split_a}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_a}\n"
    ));

    let tree_oid = fixture.repository.index().unwrap().write_tree().unwrap();
    let tree = fixture.repository.find_tree(tree_oid).unwrap();
    let parent = fixture.repository.find_commit(add_a_oid).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    let buffer = fixture
        .repository
        .commit_create_buffer(&author, &author, "root commit\n", &tree, &[&parent])
        .unwrap();
    let mut bytes = buffer.to_vec();
    let separator = b"\n\n";
    let position = bytes
        .windows(separator.len())
        .position(|window| window == separator)
        .expect("commit buffer carries a header/message separator");
    bytes.truncate(position + separator.len());
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    let corrupt_oid =
        fixture.repository.odb().unwrap().write(git2::ObjectType::Commit, &bytes).unwrap();
    let head_name = fixture.repository.head().unwrap().name().unwrap().to_string();
    fixture.repository.reference(&head_name, corrupt_oid, true, "corrupt message").unwrap();

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1, "the earlier valid subtree prefix must survive");
    assert_eq!(listing.entries[0].prefix, "vendor/lib-a");
    assert_eq!(listing.entries[0].last_sync_commit, add_a_oid.to_string());
}

#[test]
fn latin1_body_with_valid_trailers_is_discovered() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");
    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let split_a = split_oid(0xAA);

    let tree_oid = fixture.repository.index().unwrap().write_tree().unwrap();
    let tree = fixture.repository.find_tree(tree_oid).unwrap();
    let parent = fixture.repository.find_commit(root_oid).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    let placeholder = "NOTE_PLACEHOLDER";
    let summary = format!(
        "Add 'vendor/lib-a/' from commit '{split_a}' {placeholder}\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_a}\n"
    );
    let buffer = fixture
        .repository
        .commit_create_buffer(&author, &author, &summary, &tree, &[&parent])
        .unwrap();
    let mut bytes = buffer.to_vec();
    let marker = placeholder.as_bytes();
    let marker_position = bytes
        .windows(marker.len())
        .position(|window| window == marker)
        .expect("summary carries the placeholder marker");
    bytes.splice(marker_position..marker_position + marker.len(), [0xE9]);
    assert!(
        std::str::from_utf8(&bytes).is_err(),
        "fixture population check: the corrupted buffer must not be valid UTF-8"
    );
    let corrupt_oid =
        fixture.repository.odb().unwrap().write(git2::ObjectType::Commit, &bytes).unwrap();
    let head_name = fixture.repository.head().unwrap().name().unwrap().to_string();
    fixture.repository.reference(&head_name, corrupt_oid, true, "latin-1 summary").unwrap();

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "a non-UTF-8 body must not hide its ASCII git-subtree-* trailers"
    );
    assert_eq!(listing.entries[0].prefix, "vendor/lib-a");
    assert_eq!(listing.entries[0].split_commit.as_deref(), Some(split_a.to_string().as_str()));
    assert_eq!(listing.entries[0].last_sync_commit, corrupt_oid.to_string());
}

#[test]
fn unreadable_head_is_a_typed_error_not_an_empty_list() {
    let fixture = Fixture::new();
    let head_path = fixture.directory.path().join(".git").join("HEAD");
    std::fs::write(&head_path, b"not a valid head reference\n").unwrap();

    let error = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap_err();
    assert!(matches!(error, Error::Git { .. }), "expected a typed Git error, got {error:?}");
}

#[test]
fn empty_history_yields_an_empty_list() {
    let fixture = Fixture::new();
    assert!(
        fixture.repository.head().is_err(),
        "fixture population check: HEAD must be unborn for this case to exercise the empty path"
    );
    assert!(
        fixture.directory.path().join(README_FILE).exists(),
        "fixture population check: the staged file must exist on disk"
    );

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert!(listing.entries.is_empty());
}

#[test]
fn add_subtree_non_squash_produces_trailers_and_is_discoverable() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.add_file_under("nested", "deep.txt", "deep v1\n");
    let remote_tip = remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    let main_root = main.commit_with_message("main root commit");

    let entry = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    assert_eq!(entry.prefix, "vendor/lib");
    assert_eq!(entry.split_commit.as_deref(), Some(remote_tip.to_string().as_str()));
    assert_eq!(entry.mainline_commit.as_deref(), Some(main_root.to_string().as_str()));

    let root_file =
        std::fs::read_to_string(main.directory.path().join("vendor/lib/lib.txt")).unwrap();
    assert_eq!(root_file, "lib v1\n");
    let nested_file =
        std::fs::read_to_string(main.directory.path().join("vendor/lib/nested/deep.txt")).unwrap();
    assert_eq!(nested_file, "deep v1\n", "checkout must recurse past one path segment");
    assert!(main.directory.path().join(README_FILE).exists());

    let head_commit =
        main.repository.find_commit(Oid::from_str(&entry.last_sync_commit).unwrap()).unwrap();
    assert_eq!(head_commit.parent_count(), 2);

    let listing = git_engine::list_subtrees(&main.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1, "expected exactly one discovered subtree prefix");
    assert_eq!(listing.entries[0].prefix, "vendor/lib");
    assert_eq!(listing.entries[0].last_sync_commit, entry.last_sync_commit);
}

#[test]
fn add_subtree_squash_produces_split_trailer_without_mainline() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    let remote_tip = remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let entry = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    assert_eq!(entry.split_commit.as_deref(), Some(remote_tip.to_string().as_str()));
    assert!(entry.mainline_commit.is_none());

    let head_commit =
        main.repository.find_commit(Oid::from_str(&entry.last_sync_commit).unwrap()).unwrap();
    assert_eq!(head_commit.parent_count(), 1);

    let listing = git_engine::list_subtrees(&main.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1, "expected exactly one discovered subtree prefix");
    assert_eq!(listing.entries[0].prefix, "vendor/lib");
}

#[test]
fn subtree_fetch_refuses_userinfo_in_a_configured_remote() {
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    main.repository
        .remote(
            "origin",
            &format!("https://user:subtree-secret@{}/repo.git", listener.local_addr().unwrap()),
        )
        .unwrap();
    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: "origin".to_owned(),
            git_ref: "main".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::UrlRejected, .. }
    ));
    assert!(!error.to_string().contains("subtree-secret"));
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn subtree_mutations_reject_unadmitted_network_url_with_configured_header() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit");
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    main.repository.remote("origin", &remote.path_argument()).unwrap();
    main.repository
        .config()
        .unwrap()
        .set_str("http.extraHeader", "Authorization: Bearer subtree-secret")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let hostile = format!("http://{}/hostile.git", listener.local_addr().unwrap());
    let head_before = main.repository.head().unwrap().target();

    let add = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: hostile.to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    );
    assert!(matches!(
        add,
        Err(Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::UrlRejected, .. })
    ));
    assert_eq!(main.repository.head().unwrap().target(), head_before);

    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: "origin".to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    let head_before_pull = main.repository.head().unwrap().target();
    let pull = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: hostile.to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    );
    assert!(matches!(
        pull,
        Err(Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::UrlRejected, .. })
    ));
    assert_eq!(main.repository.head().unwrap().target(), head_before_pull);
    assert!(
        matches!(listener.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
}

#[test]
fn pull_subtree_refuses_valid_older_split_after_newer_malformed_trailer() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    let added = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    let head = main.commit_with_message(
        "malformed newer subtree\n\ngit-subtree-dir: vendor/lib\ngit-subtree-split: invalid\n",
    );
    remote.add_root_file("lib.txt", "lib v2\n");
    remote.commit_with_message("remote lib commit v2");

    let listing = git_engine::list_subtrees(&main.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].last_sync_commit, added.last_sync_commit);
    assert_eq!(listing.malformed_count, 1);
    let error = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::HistoryIncomplete, .. }
    ));
    assert_eq!(main.repository.head().unwrap().target(), Some(head));
    assert_eq!(
        std::fs::read_to_string(main.directory.path().join("vendor/lib/lib.txt")).unwrap(),
        "lib v1\n"
    );
}

#[test]
fn push_subtree_publishes_split_history_of_the_prefix_only() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    main.add_file_under("vendor/lib", "added.txt", "local change\n");
    main.add_root_file("outside.txt", "outside\n");
    main.commit_with_message("local change inside and outside the prefix");

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let pushed = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();

    let tip =
        destination.find_reference("refs/heads/split-target").unwrap().peel_to_commit().unwrap();
    assert_eq!(tip.id().to_string(), pushed.split_commit);
    assert!(pushed.skipped.is_empty());
    let mut walk = destination.revwalk().unwrap();
    walk.push(tip.id()).unwrap();
    let published = walk.count();
    assert!(published >= 2);
    assert!(tip.tree().unwrap().get_name("added.txt").is_some());
    assert!(tip.tree().unwrap().get_name("lib.txt").is_some());
    assert!(tip.tree().unwrap().get_name("outside.txt").is_none());
}

#[test]
fn push_subtree_after_pull_keeps_local_edits_under_the_prefix() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    main.add_file_under("vendor/lib", "local.txt", "local edit\n");
    main.commit_with_message("local edit under the prefix");
    remote.add_root_file("lib.txt", "lib v2\n");
    remote.commit_with_message("remote lib commit v2");
    git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();

    let tree =
        destination.find_reference("refs/heads/split-target").unwrap().peel_to_tree().unwrap();
    assert!(tree.get_name("local.txt").is_some());
    let lib = destination.find_blob(tree.get_name("lib.txt").unwrap().id()).unwrap();
    assert_eq!(lib.content(), b"lib v2\n");
}

fn vendored_lib_fixture(remote: &Fixture) -> Fixture {
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    main
}

fn assert_forged_split_refused(main: &Fixture, forged_split: Oid) {
    main.add_file_under("vendor/lib", "injected.txt", "injected\n");
    let carrier = main.commit_with_message(&format!(
        "innocent change\n\ngit-subtree-dir: vendor/lib\ngit-subtree-split: {forged_split}\n"
    ));
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap_err();
    match error {
        Error::SubtreeTrailerMalformed { commit_oid, reason } => {
            assert_eq!(commit_oid, carrier.to_string());
            assert_eq!(reason, SubtreeTrailerRejection::SplitCommitInvalid);
        }
        other => panic!("expected a forged trailer refusal, got {other:?}"),
    }
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_err());
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_a_non_commit_object() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let blob = main.repository.blob(b"not a commit").unwrap();
    assert_forged_split_refused(&main, blob);
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_the_mainline_parent() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let mainline = main.repository.head().unwrap().peel_to_commit().unwrap().id();
    assert_forged_split_refused(&main, mainline);
}

#[test]
fn push_subtree_refuses_a_split_trailer_whose_history_reaches_the_mainline() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let mainline_head = main.repository.head().unwrap().peel_to_commit().unwrap();
    let mainline_root = mainline_head.parent(0).unwrap();
    let forged_tree = mainline_head.tree().unwrap().get_path(Path::new("vendor/lib")).unwrap().id();
    let forged_tree = main.repository.find_tree(forged_tree).unwrap();
    let forged_split = main
        .repository
        .commit(
            None,
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            "forged split",
            &forged_tree,
            &[&mainline_root],
        )
        .unwrap();
    let mut walk = main.repository.revwalk().unwrap();
    walk.push(forged_split).unwrap();
    let leaked: Vec<Oid> = walk.map(|step| step.unwrap()).collect();
    assert!(leaked.len() >= MINIMUM_LEAKED_COMMITS);
    assert!(leaked.contains(&mainline_root.id()));
    main.add_file_under("vendor/lib", "local.txt", "local\n");
    main.commit_with_message(&format!(
        "innocent change\n\ngit-subtree-dir: vendor/lib\ngit-subtree-split: {forged_split}\n"
    ));
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::SubtreeTrailerMalformed { reason: SubtreeTrailerRejection::SplitCommitInvalid, .. }
    ));
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_err());
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_another_subtrees_upstream() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let listing = git_engine::list_subtrees(&main.path_argument(), no_checkpoint).unwrap();
    assert!(listing.entries.len() >= MINIMUM_FOREIGN_SUBTREES);
    let foreign_upstream =
        Oid::from_str(listing.entries[0].split_commit.as_deref().unwrap()).unwrap();
    main.add_file_under("vendor/other", "other.txt", "other\n");
    main.commit_with_message(&format!(
        "innocent change\n\ngit-subtree-dir: vendor/other\ngit-subtree-split: {foreign_upstream}\n"
    ));
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/other".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::SubtreeUpstreamShared { ref prefix, ref owner_prefix, .. }
            if prefix == "vendor/other" && owner_prefix == REVOCATION_PREFIX
    ));
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_err());
}

fn assert_upstream_added_on_ref_is_protected(add_ref: &str) {
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    let head = main.commit_with_message("main root commit");
    let head = main.repository.find_commit(head).unwrap();
    let empty_tree = main.repository.treebuilder(None).unwrap().write().unwrap();
    let empty_tree = main.repository.find_tree(empty_tree).unwrap();
    let private_upstream = main
        .repository
        .commit(
            None,
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            "private upstream",
            &empty_tree,
            &[],
        )
        .unwrap();
    main.repository
        .commit(
            Some(add_ref),
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            &signature(AUTHOR_NAME, AUTHOR_EMAIL),
            &format!(
                "Add '{PRIVATE_PREFIX}/'\n\ngit-subtree-dir: {PRIVATE_PREFIX}\n\
                 git-subtree-split: {private_upstream}\n"
            ),
            &empty_tree,
            &[&head],
        )
        .unwrap();
    main.add_file_under("vendor/other", "other.txt", "other\n");
    main.commit_with_message(&format!(
        "innocent change\n\ngit-subtree-dir: vendor/other\n\
         git-subtree-split: {private_upstream}\n"
    ));
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/other".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::SubtreeUpstreamShared { ref owner_prefix, .. } if owner_prefix == PRIVATE_PREFIX
    ));
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_err());
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_an_upstream_added_on_another_local_branch() {
    assert_upstream_added_on_ref_is_protected(OTHER_BRANCH_REF);
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_an_upstream_added_on_a_slashed_branch() {
    assert_upstream_added_on_ref_is_protected(SLASHED_BRANCH_REF);
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_an_upstream_added_only_on_a_remote_tracking_ref() {
    assert_upstream_added_on_ref_is_protected(REMOTE_TRACKING_REF);
}

#[test]
fn push_subtree_refuses_a_split_trailer_naming_an_upstream_added_only_under_a_tag() {
    assert_upstream_added_on_ref_is_protected(TAG_REF);
}

#[test]
fn push_subtree_ignores_a_lightweight_tag_that_names_a_tree() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let tree = main.repository.head().unwrap().peel_to_tree().unwrap().id();
    main.repository.reference(TREE_TAG_REF, tree, false, "tag a tree").unwrap();
    main.add_file_under("vendor/lib", "local.txt", "local\n");
    main.commit_with_message("local change under the prefix");
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let outcome = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();
    assert_eq!(outcome.skipped.unpeelable_refs, 1);
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_ok());
}

#[test]
fn push_subtree_ignores_a_malformed_split_trailer_for_a_foreign_prefix() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    main.add_file_under("vendor/other", "other.txt", "other\n");
    main.commit_with_message(
        "forged foreign trailer\n\ngit-subtree-dir: vendor/other\n\
         git-subtree-split: not-an-object-id\n",
    );
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    main.add_file_under("vendor/lib", "local.txt", "local\n");
    main.commit_with_message("local change under the prefix");
    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let outcome = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();
    assert_eq!(outcome.skipped.malformed_trailers, 1);
    assert_eq!(outcome.skipped.missing_split_tips, 0);
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_ok());
}

#[test]
fn push_subtree_succeeds_when_the_mainline_below_the_add_exceeds_the_walk_cap() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    for index in 0..LONG_MAINLINE_COMMITS {
        main.commit_with_message(&format!("mainline commit {index}"));
    }
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    let mut walk = main.repository.revwalk().unwrap();
    walk.push_head().unwrap();
    assert!(walk.count() > DISCOVERY_LIMIT);

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_ok());
}

#[test]
fn push_subtree_after_squash_pull_keeps_local_edits_under_the_prefix() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    main.add_file_under("vendor/lib", "local.txt", "local edit\n");
    main.commit_with_message("local edit under the prefix");
    remote.add_root_file("lib.txt", "lib v2\n");
    remote.commit_with_message("remote lib commit v2");
    git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap();

    let tree = destination.find_reference(SPLIT_TARGET_REF).unwrap().peel_to_tree().unwrap();
    assert!(tree.get_name("local.txt").is_some());
    let lib = destination.find_blob(tree.get_name("lib.txt").unwrap().id()).unwrap();
    assert_eq!(lib.content(), b"lib v2\n");
}

#[test]
fn push_subtree_history_walk_observes_the_checkpoint_before_publishing() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();
    main.add_file_under("vendor/lib", "local.txt", "local\n");
    main.commit_with_message("local change under the prefix");

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let calls = Cell::new(0usize);
    let exhausted_after_limit = |_: git_engine::TransportCheckpointPhase| {
        calls.set(calls.get() + 1);
        if calls.get() >= PUSH_WALK_CHECKPOINT_LIMIT {
            return Err(Error::Validation { reason: PUSH_WALK_EXHAUSTED_REASON.to_string() });
        }
        Ok(())
    };
    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &exhausted_after_limit,
    )
    .unwrap_err();

    assert!(
        matches!(error, Error::Validation { ref reason } if reason == PUSH_WALK_EXHAUSTED_REASON)
    );
    assert!(destination.find_reference(SPLIT_TARGET_REF).is_err());
}

#[test]
fn push_subtree_without_the_prefix_is_refused() {
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    let destination_directory = tempfile::tempdir().unwrap();
    Repository::init_bare(destination_directory.path()).unwrap();

    let error = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/missing".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|_| no_checkpoint(),
    )
    .unwrap_err();

    assert!(matches!(
        error,
        Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::NoPriorSubtree, .. }
    ));
}

#[test]
fn pull_subtree_advances_last_sync_commit() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let added = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    remote.add_root_file("lib.txt", "lib v2\n");
    let remote_tip_v2 = remote.commit_with_message("remote lib commit v2");

    let pulled = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    assert_ne!(pulled.last_sync_commit, added.last_sync_commit);
    assert_eq!(pulled.split_commit.as_deref(), Some(remote_tip_v2.to_string().as_str()));
    let content =
        std::fs::read_to_string(main.directory.path().join("vendor/lib/lib.txt")).unwrap();
    assert_eq!(content, "lib v2\n");
}

#[test]
fn subtree_add_and_pull_observe_source_revocation_during_fetch() {
    let remote = Fixture::new();
    remote.add_root_file(REVOCATION_FILE, "first\n");
    remote.commit_with_message("source first");
    let remote_path = remote.path_argument();
    for pull in [false, true] {
        let main = Fixture::new();
        configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
        main.commit_with_message("main root");
        if pull {
            git_engine::add_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreeAddRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| Ok(()),
            )
            .unwrap();
            remote.add_root_file(REVOCATION_FILE, "second\n");
            remote.commit_with_message("source second");
        }
        let original_head = main.repository.head().unwrap().target();
        let calls = Cell::new(0);
        let checkpoint = || {
            let next = calls.get() + 1;
            calls.set(next);
            if next >= FETCH_REVOCATION_CHECKPOINT {
                Err(Error::RepositoryNotInSession {
                    path: Some(remote.directory.path().to_path_buf()),
                })
            } else {
                Ok(())
            }
        };
        let result = if pull {
            git_engine::pull_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreePullRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &checkpoint,
            )
        } else {
            git_engine::add_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreeAddRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &checkpoint,
            )
        };
        assert!(matches!(result, Err(Error::RepositoryNotInSession { .. })), "{result:?}");
        assert!(calls.get() >= FETCH_REVOCATION_CHECKPOINT);
        assert_eq!(main.repository.head().unwrap().target(), original_head);
        if !pull {
            assert!(!main.directory.path().join(REVOCATION_PREFIX).exists());
        }
    }
}

#[test]
fn subtree_add_and_pull_rollback_when_source_revoked_before_commit() {
    let remote = Fixture::new();
    remote.add_root_file(REVOCATION_FILE, "first\n");
    remote.commit_with_message("source first");
    let remote_path = remote.path_argument();
    for pull in [false, true] {
        let main = Fixture::new();
        configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
        main.commit_with_message("main root");
        if pull {
            git_engine::add_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreeAddRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| Ok(()),
            )
            .unwrap();
            remote.add_root_file(REVOCATION_FILE, "second\n");
            remote.commit_with_message("source second");
        }
        let original_head = main.repository.head().unwrap().target();
        let expected = if pull { Some("first\n") } else { None };
        let checkpoint = || {
            let file = main.directory.path().join(REVOCATION_PREFIX).join(REVOCATION_FILE);
            if std::fs::read_to_string(file).ok().as_deref() != expected {
                Err(Error::RepositoryNotInSession {
                    path: Some(remote.directory.path().to_path_buf()),
                })
            } else {
                Ok(())
            }
        };
        let result = if pull {
            git_engine::pull_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreePullRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &checkpoint,
            )
        } else {
            git_engine::add_subtree_with_remote(
                &main.path_argument(),
                &shared_types::SubtreeAddRequest {
                    prefix: REVOCATION_PREFIX.to_owned(),
                    remote_url: remote_path.to_owned(),
                    git_ref: HEAD_REF.to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &checkpoint,
            )
        };
        assert!(matches!(result, Err(Error::RepositoryNotInSession { .. })), "{result:?}");
        assert_eq!(main.repository.head().unwrap().target(), original_head);
        match expected {
            Some(body) => assert_eq!(
                std::fs::read_to_string(
                    main.directory.path().join(REVOCATION_PREFIX).join(REVOCATION_FILE)
                )
                .unwrap(),
                body
            ),
            None => assert!(!main.directory.path().join(REVOCATION_PREFIX).exists()),
        }
    }
}

#[test]
fn pull_subtree_conflict_is_refused_and_head_unchanged() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "base\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    remote.add_root_file("lib.txt", "remote change\n");
    remote.commit_with_message("remote lib commit v2");

    main.add_file_under("vendor/lib", "lib.txt", "local change\n");
    main.commit_with_message("local edit under vendor/lib");

    let head_before = main.repository.head().unwrap().target().unwrap();

    let error = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(error, Error::SubtreeMergeConflict { ref prefix, .. } if prefix == "vendor/lib"),
        "expected a typed SubtreeMergeConflict, got {error:?}"
    );

    let head_after = main.repository.head().unwrap().target().unwrap();
    assert_eq!(head_before, head_after, "HEAD must be unchanged when a pull is refused");
}

#[test]
fn pull_subtree_without_prior_add_is_refused() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "base\n");
    remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.add_file_under("vendor/lib", "placeholder.txt", "placeholder\n");
    main.commit_with_message("main root commit with an untracked-by-trailers vendor/lib dir");

    let error = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::NoPriorSubtree, .. }
        ),
        "expected NoPriorSubtree, got {error:?}"
    );
}

#[test]
fn add_subtree_rejects_parent_traversal_prefix() {
    let remote = Fixture::new();
    remote.commit_with_message("remote root commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "../outside".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::PrefixEscapesRoot, .. }
        ),
        "expected PrefixEscapesRoot, got {error:?}"
    );
}

#[test]
fn add_subtree_rejects_existing_prefix() {
    let remote = Fixture::new();
    remote.commit_with_message("remote root commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.add_file_under("vendor", "existing.txt", "already here\n");
    main.commit_with_message("main root commit with existing vendor dir");

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::PrefixAlreadyExists,
                ..
            }
        ),
        "expected PrefixAlreadyExists, got {error:?}"
    );
}

#[test]
fn add_subtree_rejects_rejected_and_unsupported_remote_urls() {
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let rejected = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: "".to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(
        matches!(
            rejected,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::UrlRejected, .. }
        ),
        "expected UrlRejected for an empty url, got {rejected:?}"
    );

    let unsupported = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: "not-a-supported-remote-form".to_owned(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(
        matches!(
            unsupported,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::UrlUnsupportedForm,
                ..
            }
        ),
        "expected UrlUnsupportedForm, got {unsupported:?}"
    );
}

#[test]
fn add_subtree_rejects_prefix_with_trailing_slash_or_pathspec_negation() {
    let remote = Fixture::new();
    remote.commit_with_message("remote root commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let trailing_slash = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib/".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(
        matches!(
            trailing_slash,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::PrefixTrailingSlash,
                ..
            }
        ),
        "expected PrefixTrailingSlash, got {trailing_slash:?}"
    );

    let negated = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "!vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(
        matches!(
            negated,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::PrefixNegatesPathspec,
                ..
            }
        ),
        "expected PrefixNegatesPathspec, got {negated:?}"
    );
}

#[test]
fn add_subtree_rejects_ref_that_smuggles_a_refspec() {
    let remote = Fixture::new();
    remote.commit_with_message("remote root commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    let head_before = main.repository.head().unwrap().target().unwrap();

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD:refs/heads/evil".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::RefInvalid, .. }
        ),
        "expected RefInvalid, got {error:?}"
    );
    let head_after = main.repository.head().unwrap().target().unwrap();
    assert_eq!(head_before, head_after, "HEAD must be unchanged when the ref is refused");
    assert!(
        main.repository.find_reference("refs/heads/evil").is_err(),
        "a rejected ref must never be allowed to smuggle a local ref update"
    );
}

#[cfg(unix)]
#[test]
fn add_subtree_rejects_prefix_that_walks_through_a_symlink() {
    let remote = Fixture::new();
    remote.commit_with_message("remote root commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let outside = tempfile::tempdir().unwrap();
    let link_path = main.directory.path().join("vendor");
    std::os::unix::fs::symlink(outside.path(), &link_path).unwrap();

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::PrefixComponentIsSymlink,
                ..
            }
        ),
        "expected PrefixComponentIsSymlink, got {error:?}"
    );
    assert!(
        !outside.path().join("lib").exists(),
        "the symlink target must never receive a checked-out subtree"
    );
}

#[test]
fn add_subtree_omits_remote_hint_for_a_local_path_remote() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let entry = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    assert!(
        entry.remote_hint.is_none(),
        "a local filesystem path must never be recorded as a remote hint"
    );

    let listing = git_engine::list_subtrees(&main.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1, "expected exactly one discovered subtree prefix");
    assert!(listing.entries[0].remote_hint.is_none());
}

#[test]
fn add_subtree_refuses_a_rewritten_local_source_path() {
    let authorized = Fixture::new();
    authorized.add_root_file("lib.txt", "authorized\n");
    authorized.commit_with_message("authorized source");
    let ungranted = Fixture::new();
    ungranted.add_root_file("lib.txt", "ungranted\n");
    ungranted.commit_with_message("ungranted source");
    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    let head = main.commit_with_message("main root commit");
    main.repository
        .config()
        .unwrap()
        .set_str(
            &format!("url.{}.insteadOf", ungranted.path_argument()),
            &authorized.path_argument(),
        )
        .unwrap();

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: authorized.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: true,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, Error::Validation { reason } if reason.contains("rewritten")));
    assert_eq!(main.repository.head().unwrap().target(), Some(head));
    assert!(!main.directory.path().join("vendor/lib").exists());
}

#[test]
fn add_subtree_resolves_a_bare_tag_ref_via_dwim() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    let tip = remote.commit_with_message("remote lib commit");
    let target = remote.repository.find_object(tip, None).unwrap();
    remote.repository.tag_lightweight("v1", &target, false).unwrap();

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let entry = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "v1".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap();

    assert_eq!(
        entry.split_commit.as_deref(),
        Some(tip.to_string().as_str()),
        "a bare tag name must dwim-resolve against the remote without refs/heads/ requalification"
    );
}

#[test]
fn malformed_remote_trailer_is_skipped_and_walk_continues() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");

    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let split_a = split_oid(0xAA);
    fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{split_a}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_a}\n"
    ));

    fixture.add_file_under("vendor/lib-b", "b.txt", "b\n");
    fixture.commit_with_message(
        "Add 'vendor/lib-b/' from commit\n\n\
         git-subtree-dir: vendor/lib-b\n\
         git-subtree-remote: not a usable remote\n",
    );

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(
        listing.entries.len(),
        1,
        "a malformed git-subtree-remote trailer must reject the whole commit, not partially accept it"
    );
    assert_eq!(listing.entries[0].prefix, "vendor/lib-a");
}

#[test]
fn remote_hint_is_suppressed_when_its_split_commit_does_not_resolve() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");

    fixture.add_file_under("vendor/lib-a", "a.txt", "a\n");
    let dangling_split = split_oid(0xDD);
    fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{dangling_split}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {dangling_split}\n\
         git-subtree-remote: https://example.test/lib-a.git\n"
    ));

    let listing = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(
        listing.entries[0].remote_hint.is_none(),
        "a remote hint must not surface when its split commit does not resolve in this repository"
    );
}

#[test]
fn split_commit_lookup_error_is_a_typed_git_error() {
    let fixture = Fixture::new();
    let root_oid = fixture.commit_with_message("root commit");
    let tree_oid = fixture.repository.index().unwrap().write_tree().unwrap();
    let tree = fixture.repository.find_tree(tree_oid).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    let buffer = fixture
        .repository
        .commit_create_buffer(&author, &author, "detached split commit", &tree, &[])
        .unwrap();
    let split_oid =
        fixture.repository.odb().unwrap().write(git2::ObjectType::Commit, buffer.as_ref()).unwrap();
    fixture.commit_with_message(&format!(
        "Add 'vendor/lib-a/' from commit '{split_oid}'\n\n\
         git-subtree-dir: vendor/lib-a\n\
         git-subtree-mainline: {root_oid}\n\
         git-subtree-split: {split_oid}\n\
         git-subtree-remote: https://example.test/lib-a.git\n"
    ));

    let split_oid_text = split_oid.to_string();
    let object_path = fixture
        .repository
        .path()
        .join("objects")
        .join(&split_oid_text[..2])
        .join(&split_oid_text[2..]);
    std::fs::remove_file(&object_path).unwrap();
    std::fs::write(object_path, b"corrupt loose object").unwrap();

    let error = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap_err();
    assert!(matches!(error, Error::Git { .. }), "expected a typed Git error, got {error:?}");
}

#[test]
fn add_subtree_rolls_back_the_prefix_when_commit_fails_after_checkout() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let head_name = main.repository.head().unwrap().name().unwrap().to_string();
    let lock_path = main.directory.path().join(".git").join(format!("{head_name}.lock"));
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&lock_path, b"held by another process\n").unwrap();
    let head_before = main.repository.head().unwrap().target().unwrap();

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(error, Error::GitContention { .. }), "{error:?}");

    std::fs::remove_file(&lock_path).unwrap();

    let head_after = main.repository.head().unwrap().target().unwrap();
    assert_eq!(
        head_before, head_after,
        "HEAD must be unchanged after a rolled-back commit failure"
    );
    assert!(
        !main.directory.path().join("vendor/lib").exists(),
        "the checked-out prefix must be rolled back, not left behind, on commit failure"
    );

    let retry = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    );
    assert!(retry.is_ok(), "a retry after rollback must not be wrongly refused DirtyWorktree");
}

#[test]
fn concurrent_add_subtree_across_linked_worktrees_does_not_race_on_fetch_ref() {
    let remote_a = Fixture::new();
    remote_a.add_root_file("a.txt", "a v1\n");
    remote_a.commit_with_message("remote a commit");

    let remote_b = Fixture::new();
    remote_b.add_root_file("b.txt", "b v1\n");
    remote_b.commit_with_message("remote b commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");

    let worktree_dir = tempfile::tempdir().unwrap();
    let linked_path = worktree_dir.path().join("linked");
    let worktree = main.repository.worktree("concurrent-subtree-wt", &linked_path, None).unwrap();
    let worktree_repo = Repository::open_from_worktree(&worktree).unwrap();
    configure_identity(&worktree_repo, AUTHOR_NAME, AUTHOR_EMAIL);

    let main_path = main.path_argument();
    let worktree_path = linked_path.to_str().unwrap().to_string();
    let remote_a_path = remote_a.path_argument();
    let remote_b_path = remote_b.path_argument();

    let barrier = Arc::new(Barrier::new(2));
    let barrier_a = Arc::clone(&barrier);
    let barrier_b = Arc::clone(&barrier);

    let handle_a = thread::spawn(move || {
        barrier_a.wait();
        git_engine::add_subtree_with_remote(
            &main_path,
            &shared_types::SubtreeAddRequest {
                prefix: "vendor/a".to_owned(),
                remote_url: remote_a_path.to_owned(),
                git_ref: "HEAD".to_owned(),
                squash: false,
                configured_remote: None,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            &|| Ok(()),
        )
    });
    let handle_b = thread::spawn(move || {
        barrier_b.wait();
        git_engine::add_subtree_with_remote(
            &worktree_path,
            &shared_types::SubtreeAddRequest {
                prefix: "vendor/b".to_owned(),
                remote_url: remote_b_path.to_owned(),
                git_ref: "HEAD".to_owned(),
                squash: false,
                configured_remote: None,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            &|| Ok(()),
        )
    });

    let entry_a =
        handle_a.join().unwrap().expect("main checkout add_subtree must succeed concurrently");
    let entry_b =
        handle_b.join().unwrap().expect("linked worktree add_subtree must succeed concurrently");

    assert_eq!(entry_a.prefix, "vendor/a");
    assert_eq!(entry_b.prefix, "vendor/b");

    let leftover_refs: Vec<String> = main
        .repository
        .references_glob("refs/gitvane/subtree-fetch/*")
        .unwrap()
        .filter_map(|reference| reference.ok().and_then(|r| r.name().ok().map(str::to_string)))
        .collect();
    assert!(
        leftover_refs.is_empty(),
        "expected no leftover subtree-fetch refs after a concurrent race, found {leftover_refs:?}"
    );
}

#[test]
fn add_subtree_refuses_when_gitmodules_is_not_valid_utf8() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    let invalid_utf8: [u8; 6] = [0x2e, 0x67, 0x69, 0x74, 0xff, 0xfe];
    std::fs::write(main.directory.path().join(".gitmodules"), invalid_utf8).unwrap();
    let mut index = main.repository.index().unwrap();
    index.add_path(Path::new(".gitmodules")).unwrap();
    index.write().unwrap();
    main.commit_with_message("add invalid gitmodules");

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::GitmodulesUnreadable,
                ..
            }
        ),
        "expected GitmodulesUnreadable, got {error:?}"
    );
    assert!(
        !main.directory.path().join("vendor/lib").exists(),
        "a refused add must not graft the prefix onto the worktree"
    );
}

#[test]
fn add_subtree_refuses_when_gitmodules_is_a_symlink() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    let gitmodules_path = main.directory.path().join(".gitmodules");
    symlink("README.md", &gitmodules_path).unwrap();
    let original_tree = main.repository.index().unwrap().write_tree().unwrap();
    let original_tree = main.repository.find_tree(original_tree).unwrap();
    let link_blob = main.repository.blob(b"README.md").unwrap();
    let mut tree = main.repository.treebuilder(Some(&original_tree)).unwrap();
    tree.insert(".gitmodules", link_blob, i32::from(FileMode::Link)).unwrap();
    let tree = main.repository.find_tree(tree.write().unwrap()).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    main.repository
        .commit(Some(HEAD_REF), &author, &author, "add symlinked gitmodules", &tree, &[])
        .unwrap();

    let committed_mode = main
        .repository
        .head()
        .unwrap()
        .peel_to_tree()
        .unwrap()
        .get_path(Path::new(".gitmodules"))
        .unwrap()
        .filemode();
    assert_eq!(
        committed_mode,
        i32::from(FileMode::Link),
        "fixture population check: .gitmodules must be committed as a symlink"
    );

    let error = git_engine::add_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreeAddRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: "HEAD".to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|| Ok(()),
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused {
                reason: SubtreeMutationRefusal::GitmodulesUnreadable,
                ..
            }
        ),
        "expected GitmodulesUnreadable, got {error:?}"
    );
}

#[test]
fn subtree_deadline_exhaustion_returns_incomplete_but_other_failures_propagate() {
    let fixture = Fixture::new();
    let split = split_oid(0xAB);
    fixture.add_file_under("vendor/lib", "lib.txt", "library");
    fixture.commit_with_message(&format!(
        "subtree\n\ngit-subtree-dir: vendor/lib\ngit-subtree-split: {split}\n"
    ));
    let full = git_engine::list_subtrees(&fixture.path_argument(), no_checkpoint).unwrap();
    assert_eq!(full.entries.len(), 1);
    assert!(full.complete);
    let budget = std::time::Duration::ZERO;
    let listing = git_engine::list_subtrees(&fixture.path_argument(), || {
        Err(Error::OperationTimedOut { operation: "subtree scan", budget })
    })
    .unwrap();
    assert!(listing.entries.is_empty());
    assert!(!listing.complete);
    assert_eq!(listing.malformed_count, 0);
    let other = git_engine::list_subtrees(&fixture.path_argument(), || {
        Err(Error::OperationTimedOut { operation: "another scan", budget })
    });
    assert!(matches!(other, Err(Error::OperationTimedOut { operation: "another scan", .. })));
}

#[test]
fn local_subtree_push_refuses_upload_before_publishing() {
    let remote = Fixture::new();
    remote.add_root_file("lib.txt", "lib v1\n");
    remote.commit_with_message("remote lib commit v1");

    let main = Fixture::new();
    configure_identity(&main.repository, AUTHOR_NAME, AUTHOR_EMAIL);
    main.commit_with_message("main root commit");
    git_engine::add_subtree(
        &main.path_argument(),
        "vendor/lib",
        &remote.path_argument(),
        "HEAD",
        false,
    )
    .unwrap();
    main.add_file_under("vendor/lib", "added.txt", "local change\n");
    main.add_root_file("outside.txt", "outside\n");
    main.commit_with_message("local change inside and outside the prefix");

    let destination_directory = tempfile::tempdir().unwrap();
    let destination = Repository::init_bare(destination_directory.path()).unwrap();
    let refused = git_engine::push_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePushRequest {
            prefix: "vendor/lib".to_string(),
            remote_url: destination_directory.path().to_string_lossy().to_string(),
            git_ref: "split-target".to_string(),
            configured_remote: None,
        },
        &git_engine::MissingCredentialSource,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &|phase| {
            if phase == git_engine::TransportCheckpointPhase::PushBeforeUpload {
                return Err(Error::Cancelled);
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(refused, Error::Cancelled));
    assert!(destination.find_reference("refs/heads/split-target").is_err());
}
