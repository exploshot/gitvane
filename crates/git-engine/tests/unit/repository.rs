#![cfg(test)]

#[cfg(target_os = "macos")]
use super::pinned_repository_config_after_pin;
use super::{
    open_repository, open_repository_directory, open_repository_worktree, repository_directories,
    subprocess_git_directory, with_repository_binding,
};
use shared_errors::Error;
#[cfg(unix)]
use std::io::Write;
use std::path::Path;

const OPERATION: &str = "test_observe_ref";

#[cfg(unix)]
#[test]
fn cached_read_repository_refreshes_external_pack_before_lookup() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let linked = root.path().join("linked");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("tree lookup");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let initial = repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let parent = repository.find_commit(initial).expect("initial lookup");
    let branch = repository.branch("linked", &parent, false).expect("linked branch");
    let mut options = git2::WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    repository.worktree("linked", &linked, Some(&options)).expect("linked worktree");
    let path = checkout.to_str().expect("checkout path");
    let admitted = super::repository_metadata(path).expect("admitted metadata");
    let unrefreshed = repository.odb().expect("unrefreshed ODB");

    with_repository_binding(&checkout, &admitted, || {
        super::with_read_repository(path, |_| Ok(()))?;
        let linked_repository = git2::Repository::open(&linked).expect("linked repository");
        let tree = linked_repository.find_tree(tree_id).expect("linked tree");
        let parent = linked_repository.find_commit(initial).expect("linked parent");
        let updated = linked_repository
            .commit(Some("HEAD"), &signature, &signature, "linked update", &tree, &[&parent])
            .expect("linked commit");
        let mut builder = linked_repository.packbuilder().expect("pack builder");
        builder.insert_object(updated, None).expect("pack commit");
        let mut pack = git2::Buf::new();
        builder.write_buf(&mut pack).expect("pack bytes");
        let linked_odb = linked_repository.odb().expect("linked ODB");
        let mut writer = linked_odb.packwriter().expect("pack writer");
        writer.write_all(&pack).expect("write pack");
        writer.commit().expect("commit pack");
        let oid = updated.to_string();
        std::fs::remove_file(repository.path().join("objects").join(&oid[..2]).join(&oid[2..]))
            .expect("remove loose commit");

        assert!(!unrefreshed.exists_ext(updated, git2::OdbLookupFlags::NO_REFRESH));
        let visible = super::with_read_repository(path, |cached| {
            let odb = cached.odb().expect("cached ODB");
            Ok(odb.exists_ext(updated, git2::OdbLookupFlags::NO_REFRESH))
        })?;
        assert!(visible);
        Ok(())
    })
    .expect("cached read refreshes external pack");
}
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
#[cfg(target_os = "macos")]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 61;
#[cfg(all(unix, not(target_os = "macos")))]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 59;
#[cfg(not(unix))]
const EXPECTED_METADATA_CAUSE_COUNT: usize = 42;

fn assert_metadata_mismatch_detail(
    result: Result<(), Error>,
    cause: &str,
    role: &str,
    path: &Path,
) {
    let error = match result {
        Err(error) => error,
        other => panic!("expected metadata validation error, got {other:?}"),
    };
    assert_eq!(error.to_string(), "The repository changed on disk; reopen it.");
    assert!(!error.to_string().contains(cause));
    match error {
        Error::RepositoryMetadataChanged { role: actual_role, path: actual_path } => {
            assert_eq!(actual_role, role);
            assert_eq!(actual_path.as_path(), path);
        }
        other => panic!("expected typed metadata error, got {other:?}"),
    }
}

fn assert_repository_metadata_changed<T>(result: Result<T, Error>, role: &str, path: &Path) {
    match result {
        Err(Error::RepositoryMetadataChanged { role: actual_role, path: actual_path }) => {
            assert_eq!(actual_role, role);
            assert_eq!(actual_path.as_path(), path);
        }
        Err(error) => panic!("expected repository metadata change, got {error:?}"),
        Ok(_) => panic!("expected repository metadata change"),
    }
}

#[cfg(unix)]
#[test]
fn pinned_input_rejects_unrelated_descriptor_as_worktree() {
    let root = tempfile::tempdir().expect("temporary directory");
    let checkout = root.path().join("checkout");
    let repository = git2::Repository::init(&checkout).expect("repository");
    let metadata = repository_directories(&repository).expect("repository metadata");
    let workdir_identity = metadata.workdir_identity.expect("worktree identity");
    let binding = super::RepositoryBinding {
        workdir: checkout.clone(),
        resolved_workdir: checkout,
        workdir_identity,
        metadata,
    };
    let unrelated = std::fs::File::open(root.path()).expect("unrelated directory");
    let checked_path = super::pinned_descriptor_path(&unrelated);
    assert_metadata_mismatch_detail(
        super::pinned_gitdir(&unrelated, &binding).map(|_| ()),
        "PinnedInputWorkdirIdentity",
        "worktree",
        &checked_path,
    );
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

    assert_repository_metadata_changed(result, "object fanout directory", &fanout);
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
    assert_repository_metadata_changed(result, "Git directory", &checkout.join(".git"));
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
    assert_repository_metadata_changed(alias_result, "worktree", &alias);

    let main_alias = root.path().join("main-alias");
    std::os::unix::fs::symlink(&main, &main_alias).expect("main alias");
    let main_alias_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(main_alias.to_str().expect("main alias path"))
    });
    assert_repository_metadata_changed(main_alias_result, "worktree", &main_alias);

    let foreign = root.path().join("foreign");
    git2::Repository::init(&foreign).expect("foreign repository");
    let foreign_result = with_repository_binding(&main, &main_metadata, || {
        super::open_repository(foreign.to_str().expect("foreign path"))
    });
    assert_repository_metadata_changed(foreign_result, "worktree", &foreign);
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
    assert_repository_metadata_changed(guard.verify(), "objects directory", &objects);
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
    let role = if replace_admin { "Git directory" } else { "worktree" };
    assert_repository_metadata_changed(guard.verify(), role, path);
    assert_repository_metadata_changed(guard.attach_index(&repository), role, path);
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
        assert_repository_metadata_changed(open_repository(workdir), "worktree", &workdir_alias);
        open_repository_worktree(&workdir_alias, OPERATION)?;
        open_repository_directory(&gitdir_alias, OPERATION)?;
        std::fs::remove_file(&workdir_alias).expect("remove workdir alias");
        std::fs::remove_file(&gitdir_alias).expect("remove gitdir alias");
        std::os::unix::fs::symlink(&replacement_path, &workdir_alias)
            .expect("redirect workdir alias");
        std::os::unix::fs::symlink(replacement.path(), &gitdir_alias)
            .expect("redirect gitdir alias");
        assert_repository_metadata_changed(open_repository(workdir), "worktree", &workdir_alias);
        assert_repository_metadata_changed(
            open_repository_worktree(&workdir_alias, OPERATION),
            "worktree",
            &workdir_alias,
        );
        assert_repository_metadata_changed(
            open_repository_directory(&gitdir_alias, OPERATION),
            "common directory",
            replacement.path(),
        );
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
        assert_repository_metadata_changed(open_repository(first_text), "worktree", &first);
        assert_repository_metadata_changed(
            subprocess_git_directory(&opened_first),
            "worktree",
            &first,
        );
        Ok(())
    })
    .expect("bound checks");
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
        assert_repository_metadata_changed(
            subprocess_git_directory(&opened),
            "Git directory",
            replacement.path(),
        );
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
