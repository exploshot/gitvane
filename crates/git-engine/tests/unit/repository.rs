#![cfg(test)]

#[cfg(target_os = "macos")]
use super::pinned_repository_config_after_pin;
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
const GIT_DIR_SELECTION_TEST_ENV: &str = "GITVANE_GIT_DIR_SELECTION_TEST";
const GIT_DIR_SELECTION_TEST_NAME: &str =
    "repository::tests::bound_open_accepts_git_dir_selection_with_different_inferred_workdir";
const ISOLATED_TEST_MARKER: &str = "1";
const SELECTED_REMOTE_NAME: &str = "origin";
const SELECTED_REMOTE_URL: &str = "https://example.test/selected.git";

#[test]
fn bound_open_accepts_git_dir_selection_with_different_inferred_workdir() {
    if std::env::var_os(GIT_DIR_SELECTION_TEST_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", GIT_DIR_SELECTION_TEST_NAME, "--nocapture"])
            .env(GIT_DIR_SELECTION_TEST_ENV, ISOLATED_TEST_MARKER)
            .env_remove(super::GIT_DIR_ENV)
            .env_remove(super::GIT_WORK_TREE_ENV)
            .output()
            .expect("isolated test process");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
        return;
    }

    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("selected checkout");
    let inferred = git2::Repository::init(root.path().join("inferred")).expect("Git directory");
    inferred.remote(SELECTED_REMOTE_NAME, SELECTED_REMOTE_URL).expect("selected remote");
    let git_dir = inferred.path().canonicalize().expect("selected Git directory");
    let inferred_workdir = git2::Repository::open(&git_dir)
        .expect("open Git directory")
        .workdir()
        .expect("workdir")
        .to_path_buf();
    assert_ne!(inferred_workdir.canonicalize().expect("inferred workdir"), checkout);

    unsafe { std::env::set_var(super::GIT_DIR_ENV, &git_dir) };
    super::configure_repository_selection(&checkout, true).expect("select Git directory");
    let checkout_text = checkout.to_str().expect("checkout path");
    let admitted = super::repository_metadata(checkout_text).expect("admitted metadata");
    assert_eq!(admitted.gitdir(), git_dir);
    let directory = std::fs::File::open(&checkout).expect("selected checkout directory");
    let unrelated = std::fs::File::open(root.path()).expect("unrelated directory");

    with_repository_binding(&checkout, &admitted, || {
        let repository = open_repository(checkout_text)?;
        assert_eq!(repository.workdir().expect("selected workdir"), checkout);
        assert_eq!(repository.path().canonicalize().expect("opened Git directory"), git_dir);
        let remotes = crate::remotes::list_remotes_pinned(&directory)?;
        assert_eq!(remotes.len(), 1);
        assert_eq!(remotes[0].name, SELECTED_REMOTE_NAME);
        assert_eq!(remotes[0].sanitized_url, SELECTED_REMOTE_URL);
        assert!(matches!(
            crate::remotes::list_remotes_pinned(&unrelated),
            Err(Error::Validation { .. })
        ));
        Ok(())
    })
    .expect("bound selected checkout");
}
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL: &str = "https://example.test/admitted.git";
#[cfg(target_os = "macos")]
const REPLACEMENT_REMOTE_URL: &str = "https://example.test/replacement.git";
#[cfg(target_os = "macos")]
const PINNED_REMOTE_URL_KEY: &str = "remote.origin.url";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_CONFIG: &str = "included.config";
#[cfg(target_os = "macos")]
const PINNED_INCLUDED_REMOTE_KEY: &str = "remote.included.url";
#[cfg(target_os = "macos")]
const PINNED_REFRESHED_REMOTE_KEY: &str = "remote.refreshed.url";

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
fn local_check_cache_object_write_refuses_fanout_swap_after_pin() {
    let root = tempfile::tempdir().expect("cache root");
    let cache = root.path().join("cache");
    let repository = git2::Repository::init_bare(&cache).expect("cache repository");
    let guarded = super::open_local_check_cache_repository(&cache).expect("guarded repository");
    let oid = git2::Oid::hash_object_ext(
        git2::ObjectType::Blob,
        LOCAL_CHECK_NEW_BLOB,
        repository.object_format(),
    )
    .expect("object id");
    let hex = oid.to_string();
    let (prefix, suffix) = hex.split_at(OBJECT_ID_DIRECTORY_HEX_LENGTH);
    let fanout = cache.join("objects").join(prefix);
    let displaced = cache.join("objects").join("displaced");

    let result =
        guarded.write_pinned_object_after_pin(git2::ObjectType::Blob, LOCAL_CHECK_NEW_BLOB, || {
            std::fs::rename(&fanout, &displaced).expect("displace pinned fanout");
            std::fs::create_dir(&fanout).expect("replacement fanout");
        });

    assert!(matches!(
        result,
        Err(Error::Repo { operation, .. }) if operation == super::LOCAL_CHECK_CACHE_OPERATION
    ));
    assert!(displaced.join(suffix).is_file());
    assert!(!fanout.join(suffix).exists());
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

#[cfg(unix)]
#[test]
fn bound_open_rejects_checkout_redirected_to_sibling_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let opened_first = git2::Repository::open(&first).expect("first open");
    let admitted = repository_directories(&opened_first).expect("admitted metadata");
    let first_text = first.to_str().expect("first path");
    with_repository_binding(&first, &admitted, || {
        open_repository(first_text)?;
        std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
        std::os::unix::fs::symlink(&second, &first).expect("redirect first worktree");
        assert!(matches!(open_repository(first_text), Err(Error::Validation { .. })));
        assert!(matches!(subprocess_git_directory(&opened_first), Err(Error::Validation { .. })));
        Ok(())
    })
    .expect("bound checks");
}

#[cfg(unix)]
#[test]
fn bound_checkout_open_rejects_git_pointer_redirected_to_sibling_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let admitted = repository_directories(&git2::Repository::open(&first).expect("first open"))
        .expect("admitted metadata");
    let second_pointer = std::fs::read(second.join(".git")).expect("second Git pointer");
    std::fs::write(first.join(".git"), second_pointer).expect("redirect first Git pointer");
    let redirected = git2::Repository::open(&first).expect("redirected repository opens");
    let redirected_metadata = repository_directories(&redirected).expect("redirected metadata");
    assert_eq!(redirected_metadata.common(), admitted.common());
    assert_ne!(redirected_metadata.gitdir(), admitted.gitdir());
    assert_eq!(
        redirected.workdir().expect("redirected workdir").canonicalize().expect("workdir path"),
        second.canonicalize().expect("second path")
    );

    with_repository_binding(&first, &admitted, || {
        assert!(matches!(
            open_repository(first.to_str().expect("first path")),
            Err(Error::Validation { .. })
        ));
        assert!(matches!(
            open_repository_worktree(&first, OPERATION),
            Err(Error::Validation { .. })
        ));
        assert!(matches!(
            open_repository_directory(&first, OPERATION),
            Err(Error::Validation { .. })
        ));
        Ok(())
    })
    .expect("bound pointer checks");
}

#[cfg(unix)]
#[test]
fn binding_rejects_checkout_redirected_to_sibling_worktree_after_admission() {
    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let admitted = repository_directories(&git2::Repository::open(&first).expect("first open"))
        .expect("admitted metadata");
    let sibling = repository_directories(&git2::Repository::open(&second).expect("second open"))
        .expect("sibling metadata");
    assert_eq!(admitted.common(), sibling.common());
    std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
    std::os::unix::fs::symlink(&second, &first).expect("redirect first worktree");

    let reached = std::cell::Cell::new(false);
    let result = with_repository_binding(&first, &admitted, || {
        reached.set(true);
        Ok(())
    });
    assert!(matches!(result, Err(Error::Validation { .. })));
    assert!(!reached.get());
}

#[cfg(unix)]
#[test]
fn bound_open_accepts_checkout_through_symlinked_parent() {
    let root = tempfile::tempdir().expect("temporary directory");
    let parent = root.path().join("actual");
    std::fs::create_dir(&parent).expect("checkout parent");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&parent, &alias).expect("parent alias");
    let checkout = parent.join("checkout");
    git2::Repository::init(&checkout).expect("repository");
    let aliased_checkout = alias.join("checkout");
    let admitted = repository_directories(
        &git2::Repository::open(&aliased_checkout).expect("aliased repository"),
    )
    .expect("admitted metadata");
    let aliased_text = aliased_checkout.to_str().expect("aliased checkout path");
    let resolved_checkout = checkout.canonicalize().expect("resolved checkout path");
    let canonical_text = resolved_checkout.to_str().expect("canonical checkout path");

    with_repository_binding(&aliased_checkout, &admitted, || {
        let opened = open_repository(aliased_text)?;
        assert_ne!(opened.workdir(), Some(aliased_checkout.as_path()));
        assert_eq!(subprocess_git_directory(&opened)?, admitted.gitdir());
        open_repository(canonical_text)?;
        let replacement = git2::Repository::init(root.path().join("replacement"))
            .expect("replacement repository");
        let gitdir = checkout.join(".git");
        std::fs::rename(&gitdir, root.path().join("displaced-gitdir"))
            .expect("displace Git directory");
        std::os::unix::fs::symlink(replacement.path(), &gitdir).expect("redirect Git directory");
        assert!(matches!(subprocess_git_directory(&opened), Err(Error::Validation { .. })));
        Ok(())
    })
    .expect("bound opens through symlinked parent");
}

#[cfg(unix)]
#[test]
fn bound_subprocess_reports_unavailable_after_checkout_disappears() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let admitted = repository_directories(&repository).expect("admitted metadata");

    with_repository_binding(&checkout, &admitted, || {
        std::fs::rename(&checkout, root.path().join("moved")).expect("move bound checkout");
        let error = subprocess_git_directory(&repository)
            .expect_err("missing checkout must be unavailable");
        assert!(matches!(
            error,
            Error::RepositoryPathUnavailable { path } if path == checkout
        ));
        Ok(())
    })
    .expect("bound disappearance check");
}

#[cfg(unix)]
#[test]
fn bound_open_rejects_sibling_worktree_replaced_at_same_checkout_path() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("temporary directory");
    let main = git2::Repository::init(root.path().join("main")).expect("main repository");
    let tree_id = main.treebuilder(None).expect("tree builder").write().expect("empty tree");
    let tree = main.find_tree(tree_id).expect("tree");
    let signature = git2::Signature::now("Test", "test@example.com").expect("signature");
    main.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let first = root.path().join("first");
    let second = root.path().join("second");
    main.worktree("first", &first, None).expect("first worktree");
    main.worktree("second", &second, None).expect("second worktree");
    let opened_first = git2::Repository::open(&first).expect("first open");
    let admitted = repository_directories(&opened_first).expect("admitted metadata");
    let original_path = first.canonicalize().expect("original path");
    let original_directory = std::fs::metadata(&first).expect("original directory");

    with_repository_binding(&first, &admitted, || {
        std::fs::rename(&first, root.path().join("parked-first")).expect("park first worktree");
        std::fs::rename(&second, &first).expect("replace first with sibling worktree");
        std::os::unix::fs::symlink(&first, &second).expect("preserve sibling backpointer");
        assert_eq!(first.canonicalize().expect("replacement path"), original_path);
        let replacement_directory = std::fs::metadata(&first).expect("replacement directory");
        assert_ne!(
            (replacement_directory.dev(), replacement_directory.ino()),
            (original_directory.dev(), original_directory.ino())
        );
        git2::Repository::open(&first).expect("replacement repository can be opened");
        assert!(matches!(
            open_repository_directory(&first, OPERATION),
            Err(Error::Validation { .. })
        ));
        Ok(())
    })
    .expect("bound replacement check");
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_config_keeps_admitted_git_directory_after_path_swap() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let original = git2::Repository::init(&checkout).expect("admitted repository");
    original.remote("origin", PINNED_REMOTE_URL).expect("admitted remote");
    let config_path = original.path().join("config");
    let original_config = std::fs::read_to_string(&config_path).expect("repository config");
    std::fs::write(
        &config_path,
        format!("{original_config}\n[include]\n\tpath = {PINNED_INCLUDED_CONFIG}\n"),
    )
    .expect("include directive");
    std::fs::write(
        original.path().join(PINNED_INCLUDED_CONFIG),
        format!("[remote \"included\"]\n\turl = {PINNED_REMOTE_URL}\n"),
    )
    .expect("included config");
    let admitted = repository_directories(&original).expect("admitted metadata");
    let directory = std::fs::File::open(&checkout).expect("pinned checkout");
    let parked_gitdir = root.path().join("admitted.git");

    let observed = with_repository_binding(&checkout, &admitted, || {
        pinned_repository_config_after_pin(
            &directory,
            || {
                std::fs::rename(checkout.join(".git"), &parked_gitdir)
                    .expect("move admitted Git directory");
                let replacement =
                    git2::Repository::init(&checkout).expect("replacement repository");
                replacement.remote("origin", REPLACEMENT_REMOTE_URL).expect("replacement remote");
                Ok(())
            },
            |config| {
                assert_eq!(
                    config.get_string(PINNED_INCLUDED_REMOTE_KEY).expect("included remote"),
                    PINNED_REMOTE_URL
                );
                std::fs::write(
                    parked_gitdir.join("config"),
                    format!(
                        "{original_config}\n[include]\n\tpath = {PINNED_INCLUDED_CONFIG}\n[remote \"refreshed\"]\n\turl = {REPLACEMENT_REMOTE_URL}\n"
                    ),
                )
                .expect("updated config");
                assert_eq!(
                    config.get_string(PINNED_REFRESHED_REMOTE_KEY).expect("refreshed remote"),
                    REPLACEMENT_REMOTE_URL
                );
                assert_eq!(
                    config.get_string(PINNED_INCLUDED_REMOTE_KEY).expect("included remote"),
                    PINNED_REMOTE_URL
                );
                Ok(config.get_string(PINNED_REMOTE_URL_KEY).expect("pinned remote URL"))
            },
        )
    })
    .expect("pinned configuration");
    assert_eq!(observed, PINNED_REMOTE_URL);
}
