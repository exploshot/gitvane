use super::{
    across_filesystem_enabled, observed_ref_target, open_repository, open_repository_directory,
    open_repository_worktree, repository_directories, subprocess_git_directory,
    with_repository_binding,
};
use shared_errors::Error;

const DIRECT_REF: &str = "refs/heads/direct";
const SYMBOLIC_REF: &str = "refs/heads/symbolic";
const MISSING_REF: &str = "refs/heads/missing";
const OPERATION: &str = "test_observe_ref";
const EXPECTED_BOUND_WORKTREE_COUNT: usize = 2;
#[cfg(unix)]
const OBJECT_SWAP_FILE: &str = "object-swap.txt";
#[cfg(unix)]
const OBJECT_SWAP_ORIGINAL: &[u8] = b"original content\n";
#[cfg(unix)]
const OBJECT_SWAP_REPLACEMENT: &[u8] = b"replacement content\n";
#[cfg(unix)]
const OBJECT_ID_DIRECTORY_HEX_LENGTH: usize = 2;
#[cfg(unix)]
const LOCAL_CHECK_PINNED_BLOB: &[u8] = b"pinned cache object";
#[cfg(unix)]
const LOCAL_CHECK_NEW_BLOB: &[u8] = b"new cache object";
#[cfg(unix)]
const LOCAL_CHECK_TEST_REF: &str = "refs/remotes/origin/HEAD";
#[cfg(unix)]
const LOCAL_CHECK_TEST_URL: &str = "file:///pinned-cache";

#[test]
fn discovery_across_filesystem_accepts_git_boolean_values() {
    for value in ["1", "true", "yes", "on", "TRUE", "Yes", "ON"] {
        assert!(across_filesystem_enabled(value), "{value}");
    }
    for value in ["0", "false", "no", "off", "unknown"] {
        assert!(!across_filesystem_enabled(value), "{value}");
    }
}

#[test]
fn observed_ref_target_preserves_direct_symbolic_missing_and_error_results() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    let oid = repository.blob(b"target").expect("blob");
    repository.reference(DIRECT_REF, oid, false, "test").expect("direct reference");
    repository
        .reference_symbolic(SYMBOLIC_REF, DIRECT_REF, false, "test")
        .expect("symbolic reference");

    assert_eq!(
        observed_ref_target(&repository, DIRECT_REF, OPERATION).expect("direct"),
        Some(oid.to_string())
    );
    assert_eq!(observed_ref_target(&repository, SYMBOLIC_REF, OPERATION).expect("symbolic"), None);
    assert_eq!(observed_ref_target(&repository, MISSING_REF, OPERATION).expect("missing"), None);
    let error =
        observed_ref_target(&repository, "invalid ref", OPERATION).expect_err("invalid reference");
    assert!(matches!(error, Error::Git { operation, .. } if operation == OPERATION));
}

#[cfg(unix)]
#[test]
fn local_check_cache_open_refuses_a_symlink_swap_after_pin() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");

    let result = super::open_local_check_cache_repository_with(&cache, |path| {
        std::fs::rename(path, &displaced).expect("displace cache repository");
        std::os::unix::fs::symlink(&outside, path).expect("swap cache path");
        let opened = git2::Repository::open_bare(path).expect("outside repository opens");
        assert_eq!(
            opened.commondir().canonicalize().expect("opened path"),
            outside.canonicalize().expect("outside path")
        );
        Ok(opened)
    });

    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert!(std::fs::symlink_metadata(&cache).expect("cache path").file_type().is_symlink());
}

#[cfg(unix)]
#[test]
fn local_check_cache_init_writes_to_pinned_target_after_symlink_swap() {
    let root = tempfile::tempdir().expect("cache root");
    let destination = root.path().join("staged");
    let target = destination.join("fixture-abcdef");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    std::fs::create_dir(&outside).expect("outside directory");

    let result = super::open_or_create_local_check_cache_repository_with(
        &destination,
        std::ffi::OsStr::new("fixture-abcdef"),
        || {
            std::fs::rename(&target, &displaced).expect("displace target");
            std::os::unix::fs::symlink(&outside, &target).expect("redirect target");
        },
    );

    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert_eq!(std::fs::read_dir(&outside).expect("outside entries").count(), 0);
    assert!(displaced.join("HEAD").is_file());
    assert!(displaced.join("config").is_file());
}

#[cfg(unix)]
#[test]
fn local_check_cache_read_database_stays_pinned_and_ref_updates_guarded() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    let original = git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");
    let oid = original.blob(LOCAL_CHECK_PINNED_BLOB).expect("original blob");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    guarded.attach_pinned_read_database().expect("pinned objects");

    std::fs::rename(&cache, &displaced).expect("displace cache repository");
    std::os::unix::fs::symlink(&outside, &cache).expect("swap cache path");

    assert!(guarded.repository.find_blob(oid).is_ok());
    assert!(
        guarded
            .repository
            .odb()
            .expect("object database")
            .write(git2::ObjectType::Blob, LOCAL_CHECK_NEW_BLOB)
            .is_err()
    );
    let original = git2::Repository::open_bare(&displaced).expect("original repository");
    let redirected = git2::Repository::open_bare(&outside).expect("redirected repository");
    assert!(original.find_blob(oid).is_ok());
    assert!(redirected.find_blob(oid).is_err());

    let result = guarded.update_reference(LOCAL_CHECK_TEST_REF, oid);
    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert!(original.find_reference(LOCAL_CHECK_TEST_REF).is_err());
    assert!(redirected.find_reference(LOCAL_CHECK_TEST_REF).is_err());
}

#[cfg(unix)]
#[test]
fn local_check_cache_metadata_writes_stay_pinned_after_verified_path_swap() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let displaced = root.path().join("displaced");
    let outside = root.path().join("outside");
    let original = git2::Repository::init_bare(&cache).expect("cache repository");
    git2::Repository::init_bare(&outside).expect("outside repository");
    let oid = original.blob(LOCAL_CHECK_PINNED_BLOB).expect("cached blob");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    guarded.verify().expect("verified cache path");

    std::fs::rename(&cache, &displaced).expect("displace cache repository");
    std::os::unix::fs::symlink(&outside, &cache).expect("swap cache path");

    guarded.write_pinned_reference(LOCAL_CHECK_TEST_REF, oid).expect("pinned reference write");
    guarded.write_pinned_remote(LOCAL_CHECK_TEST_URL).expect("pinned config write");

    let original = git2::Repository::open_bare(&displaced).expect("original repository");
    let redirected = git2::Repository::open_bare(&outside).expect("redirected repository");
    assert_eq!(
        original.find_reference(LOCAL_CHECK_TEST_REF).expect("original reference").target(),
        Some(oid)
    );
    assert!(redirected.find_reference(LOCAL_CHECK_TEST_REF).is_err());
    assert_eq!(
        original.find_remote("origin").expect("original remote").url().ok(),
        Some(LOCAL_CHECK_TEST_URL)
    );
    assert!(redirected.find_remote("origin").is_err());
}

#[cfg(unix)]
#[test]
fn bound_subprocess_refuses_replaced_git_directory_at_same_path() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let old_gitdir = root.path().join("old.git");
    std::fs::rename(checkout.join(".git"), &old_gitdir).expect("move admitted gitdir");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&replacement).expect("replacement repository");
    std::fs::rename(replacement.join(".git"), checkout.join(".git"))
        .expect("replace gitdir at same path");
    assert_eq!(admitted.gitdir(), checkout.join(".git").canonicalize().unwrap());
    let result =
        with_repository_binding(&checkout, &admitted, || subprocess_git_directory(&original));
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_refuses_resolved_path_mismatch() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let displaced = root.path().join("displaced");
    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    std::fs::rename(&checkout, &displaced).expect("move admitted checkout");
    std::os::unix::fs::symlink(&foreign, &checkout).expect("swap checkout path");
    let result = with_repository_binding(&checkout, &admitted, || {
        super::open_repository(checkout.to_str().expect("checkout path"))
    });
    assert!(matches!(result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_admits_registered_linked_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    let commit = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("commit");
    let commit = repository.find_commit(commit).expect("commit lookup");
    let branch = repository.branch("linked", &commit, false).expect("branch");
    let linked = root.path().join("linked");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let admitted = repository_directories(&repository).expect("admitted metadata");
    let opened = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&linked, OPERATION)
    })
    .expect("registered worktree");
    assert_eq!(opened.workdir(), Some(linked.as_path()));
    let linked_handle = repository.find_worktree("linked").expect("linked handle");
    let reopened = with_repository_binding(&checkout, &admitted, || {
        super::open_repository_from_worktree(&linked_handle, OPERATION)
    })
    .expect("registered worktree handle");
    assert_eq!(reopened.workdir(), Some(linked.as_path()));
    let listed = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::list_worktrees(checkout.to_str().expect("checkout path"))
    })
    .expect("bound worktree listing");
    assert_eq!(listed.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed.iter().all(|record| record.unavailable_reason.is_none()));
    let state = with_repository_binding(&checkout, &admitted, || {
        crate::worktrees::get_worktree_state(
            checkout.to_str().expect("checkout path"),
            linked.to_str().expect("linked path"),
        )
    })
    .expect("bound linked worktree state");
    assert!(state.worktree.unavailable_reason.is_none());
    let linked_repo = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repo).expect("linked metadata");
    let listed_from_linked = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::list_worktrees(linked.to_str().expect("linked path"))
    })
    .expect("bound listing from linked worktree");
    assert_eq!(listed_from_linked.len(), EXPECTED_BOUND_WORKTREE_COUNT);
    assert!(listed_from_linked.iter().all(|record| record.unavailable_reason.is_none()));
    let main_state = with_repository_binding(&linked, &linked_metadata, || {
        crate::worktrees::get_worktree_state(
            linked.to_str().expect("linked path"),
            checkout.to_str().expect("checkout path"),
        )
    })
    .expect("bound main worktree state");
    assert!(main_state.worktree.unavailable_reason.is_none());
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("worktree alias");
    let mismatch = with_repository_binding(&checkout, &admitted, || {
        super::open_admitted_linked_worktree(&alias, OPERATION)
    });
    assert!(matches!(mismatch, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_repository_open_admits_registered_checkouts_and_refuses_other_paths() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = root.path().join("main");
    let repository = git2::Repository::init(&main).expect("main repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = repository.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let linked = root.path().join("linked");
    repository.worktree("linked", &linked, None).expect("linked worktree");
    let main_metadata = repository_directories(&repository).expect("main metadata");
    let linked_repository = git2::Repository::open(&linked).expect("linked repository");
    let linked_metadata = repository_directories(&linked_repository).expect("linked metadata");

    let opened_linked = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(linked.to_str().expect("linked path"))
    })
    .expect("registered linked checkout");
    assert_eq!(opened_linked.workdir(), Some(linked.as_path()));
    let opened_main = with_repository_binding(&linked, &linked_metadata, || {
        super::open_repository(main.to_str().expect("main path"))
    })
    .expect("registered main checkout");
    assert_eq!(opened_main.workdir(), Some(main.as_path()));

    let alias = root.path().join("linked-alias");
    std::os::unix::fs::symlink(&linked, &alias).expect("linked alias");
    let alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(alias.to_str().expect("alias path"))
    });
    assert!(matches!(alias_result, Err(Error::Validation { .. })));

    let main_alias = root.path().join("main-alias");
    std::os::unix::fs::symlink(&main, &main_alias).expect("main alias");
    let main_alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(main_alias.to_str().expect("main alias path"))
    });
    assert!(matches!(main_alias_result, Err(Error::Validation { .. })));

    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    let foreign_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(foreign.to_str().expect("foreign path"))
    });
    assert!(matches!(foreign_result, Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn pinned_object_database_ignores_replaced_objects_directory_during_blob_write() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    std::fs::write(checkout.join(OBJECT_SWAP_FILE), OBJECT_SWAP_ORIGINAL).expect("fixture file");
    let mut index = repository.index().expect("index");
    index.add_path(std::path::Path::new(OBJECT_SWAP_FILE)).expect("stage fixture");
    index.write().expect("write fixture index");

    let guard = super::LinkedWorktreeWriteGuard::new(&repository).expect("guard");
    guard.attach_object_database(&repository).expect("pin object database");
    guard.attach_index(&repository).expect("pin index");
    let mut index = repository.index().expect("pinned index");
    let entry =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("staged fixture entry");
    guard.verify().expect("identity before swap");

    let objects = repository.commondir().join(super::OBJECTS_DIRECTORY_NAME);
    let admitted = root.path().join("admitted-objects");
    std::fs::rename(&objects, &admitted).expect("move admitted object database");
    std::fs::create_dir(&objects).expect("replacement object database");
    index
        .add_frombuffer(&entry, OBJECT_SWAP_REPLACEMENT)
        .expect("write through pinned object database");

    let staged =
        index.get_path(std::path::Path::new(OBJECT_SWAP_FILE), 0).expect("replacement index entry");
    let oid = staged.id.to_string();
    let suffix = oid.split_at(OBJECT_ID_DIRECTORY_HEX_LENGTH);
    assert!(admitted.join(suffix.0).join(suffix.1).is_file());
    assert!(!objects.join(suffix.0).join(suffix.1).exists());
    assert!(matches!(guard.verify(), Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn pinned_worktree_guard_refuses_directory_replacement() {
    run_pinned_directory_replacement(false);
}

#[cfg(unix)]
#[test]
fn pinned_admin_guard_refuses_directory_replacement() {
    run_pinned_directory_replacement(true);
}

#[cfg(unix)]
fn run_pinned_directory_replacement(replace_admin: bool) {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let guard = super::LinkedWorktreeWriteGuard::new(&repository).expect("pinned guard");
    let path = if replace_admin { repository.path() } else { checkout.as_path() };
    let displaced = root.path().join("displaced");
    guard.verify().expect("original directories");
    std::fs::rename(path, &displaced).expect("move pinned directory");
    std::fs::create_dir(path).expect("replace pinned directory");
    assert!(matches!(guard.verify(), Err(Error::Validation { .. })));
    assert!(matches!(guard.attach_index(&repository), Err(Error::Validation { .. })));
}

#[cfg(unix)]
#[test]
fn bound_opens_reject_aliases_redirected_to_replacement_repository() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("original repository");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let replacement_path = root.path().join("replacement");
    let replacement = git2::Repository::init(&replacement_path).expect("replacement repository");
    let workdir_alias = root.path().join("workdir-alias");
    let gitdir_alias = root.path().join("gitdir-alias");
    std::os::unix::fs::symlink(&checkout, &workdir_alias).expect("workdir alias");
    std::os::unix::fs::symlink(original.path(), &gitdir_alias).expect("gitdir alias");

    with_repository_binding(&checkout, &admitted, || {
        let workdir = workdir_alias.to_str().expect("workdir path");
        assert!(matches!(open_repository(workdir), Err(Error::Validation { .. })));
        open_repository_worktree(&workdir_alias, OPERATION)?;
        open_repository_directory(&gitdir_alias, OPERATION)?;
        std::fs::remove_file(&workdir_alias).expect("remove workdir alias");
        std::fs::remove_file(&gitdir_alias).expect("remove gitdir alias");
        std::os::unix::fs::symlink(&replacement_path, &workdir_alias)
            .expect("redirect workdir alias");
        std::os::unix::fs::symlink(replacement.path(), &gitdir_alias)
            .expect("redirect gitdir alias");
        assert!(matches!(open_repository(workdir), Err(Error::Validation { .. })));
        assert!(matches!(
            open_repository_worktree(&workdir_alias, OPERATION),
            Err(Error::Validation { .. })
        ));
        assert!(matches!(
            open_repository_directory(&gitdir_alias, OPERATION),
            Err(Error::Validation { .. })
        ));
        Ok(())
    })
    .expect("bound checks");
}
