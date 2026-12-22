use std::net::TcpListener;
use std::path::Path;

use git2::{Oid, Repository};
use shared_errors::{Error, SubtreeMutationRefusal, SubtreeTrailerRejection};
use test_support::{
    commit_index, configure_identity, isolate_ambient_git_config, signature, write_file,
};

const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const HEAD_REF: &str = "HEAD";
const README_FILE: &str = "README.md";
const README_BODY: &str = "root\n";
const REVOCATION_FILE: &str = "lib.txt";
const REVOCATION_PREFIX: &str = "vendor/lib";
const SPLIT_TARGET_REF: &str = "refs/heads/split-target";
const MINIMUM_LEAKED_COMMITS: usize = 2;
const MINIMUM_FOREIGN_SUBTREES: usize = 1;

fn commit(repository: &Repository, message: &str) -> Oid {
    repository.index().unwrap().read(true).unwrap();
    commit_index(repository, message, &signature(AUTHOR_NAME, AUTHOR_EMAIL))
}

fn no_checkpoint() -> Result<(), Error> {
    Ok(())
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
fn pull_subtree_keeps_an_edit_made_during_the_fetch() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    remote.add_root_file("lib.txt", "lib v2\n");
    remote.commit_with_message("remote lib commit v2");
    let file = main.directory.path().join("vendor/lib/lib.txt");
    let started = std::cell::Cell::new(false);
    let checkpoint = || -> Result<(), Error> {
        if started.replace(true) {
            std::fs::write(&file, "local edit\n").unwrap();
        }
        Ok(())
    };

    let error = git_engine::pull_subtree_with_remote(
        &main.path_argument(),
        &shared_types::SubtreePullRequest {
            prefix: "vendor/lib".to_owned(),
            remote_url: remote.path_argument(),
            git_ref: HEAD_REF.to_owned(),
            squash: false,
            configured_remote: None,
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        &checkpoint,
    )
    .unwrap_err();

    assert!(
        matches!(
            error,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::DirtyWorktree, .. }
        ),
        "{error:?}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local edit\n");
}

#[test]
fn pull_subtree_keeps_the_local_edit_of_a_skip_worktree_file() {
    let remote = Fixture::new();
    let main = vendored_lib_fixture(&remote);
    let prefix = main.directory.path().join("vendor/lib");
    let (file, incoming) = (prefix.join("lib.txt"), prefix.join("new.txt"));
    let marked = std::process::Command::new("git")
        .args(["update-index", "--skip-worktree", "vendor/lib/lib.txt"])
        .current_dir(main.directory.path())
        .status()
        .unwrap();
    assert!(marked.success());
    std::fs::write(&file, "local edit\n").unwrap();
    let checkpoint = || -> Result<(), Error> {
        if incoming.exists() {
            return Err(Error::RepositoryNotInSession { path: None });
        }
        Ok(())
    };
    let pull = || {
        git_engine::pull_subtree_with_remote(
            &main.path_argument(),
            &shared_types::SubtreePullRequest {
                prefix: "vendor/lib".to_owned(),
                remote_url: remote.path_argument(),
                git_ref: HEAD_REF.to_owned(),
                squash: false,
                configured_remote: None,
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
            &checkpoint,
        )
        .unwrap_err()
    };

    remote.add_root_file("new.txt", "new\n");
    remote.commit_with_message("remote adds a file");
    let cancelled = pull();
    assert!(matches!(cancelled, Error::RepositoryNotInSession { .. }), "{cancelled:?}");
    assert!(!incoming.exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local edit\n");

    remote.add_root_file("lib.txt", "lib v2\n");
    remote.commit_with_message("remote changes the edited file");
    let refused = pull();
    assert!(
        matches!(
            refused,
            Error::SubtreeMutationRefused { reason: SubtreeMutationRefusal::DirtyWorktree, .. }
        ),
        "{refused:?}"
    );
    assert!(!incoming.exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "local edit\n");
}

#[test]
fn local_subtree_push_refuses_upload_before_publishing() {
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
                return Err(Error::HistoryIndexCancelled);
            }
            Ok(())
        },
    )
    .unwrap_err();
    assert!(matches!(refused, Error::HistoryIndexCancelled));
    assert!(destination.find_reference("refs/heads/split-target").is_err());
}
