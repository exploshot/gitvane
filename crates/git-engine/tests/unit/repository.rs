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
const GIT_DIR_SELECTION_TEST_ENV: &str = "GITVANE_GIT_DIR_SELECTION_TEST";
const GIT_DIR_SELECTION_TEST_NAME: &str =
    "repository::tests::bound_open_accepts_git_dir_selection_with_different_inferred_workdir";
const ISOLATED_TEST_MARKER: &str = "1";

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

    with_repository_binding(&checkout, &admitted, || {
        let repository = open_repository(checkout_text)?;
        assert_eq!(repository.workdir().expect("selected workdir"), checkout);
        assert_eq!(repository.path().canonicalize().expect("opened Git directory"), git_dir);
        Ok(())
    })
    .expect("bound selected checkout");
}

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
        open_repository(workdir)?;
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
        first.canonicalize().expect("first path")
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
        open_repository(aliased_text)?;
        open_repository(canonical_text)?;
        Ok(())
    })
    .expect("bound opens through symlinked parent");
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
