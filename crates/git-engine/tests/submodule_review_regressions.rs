use std::path::Path;

use git2::{Repository, Signature};
use shared_types::{
    SubmoduleCheckout, SubmoduleDirty, SubmoduleDirtyUnknown, SubmoduleIssueReason,
    SubmoduleMetadata, SubmoduleRefusal, SubmoduleUrlScheme,
};

fn configured(parent: &Path, name: &str, path: &str) {
    std::fs::write(parent.join(".gitmodules"), format!(
        "[SuBmOdUlE \"{name}\"]\n\tpath = \"{path}\"\n\turl = https://user:secret@example.invalid/repo?token=secret#secret\n"
    )).unwrap();
}

#[test]
fn absolute_local_url_preserves_literal_path_without_accessing_its_target() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    let local_url = directory.path().join("missing-source@host?part#fragment");
    assert!(!local_url.exists());
    let display = local_url.to_str().unwrap();
    std::fs::write(
        parent.join(".gitmodules"),
        format!("[submodule \"child\"]\n\tpath = child\n\turl = \"{display}\"\n"),
    )
    .unwrap();
    let listing = git_engine::list_submodules(parent.to_str().unwrap(), || Ok(())).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert!(listing.issues.is_empty(), "{:?}", listing.issues);
    let SubmoduleMetadata::Configured { url: Some(url), .. } = &listing.entries[0].metadata else {
        panic!("expected the configured local URL");
    };
    assert_eq!(url.display, display);
    assert_eq!(url.scheme, SubmoduleUrlScheme::File);
    assert!(!url.redacted);
    assert!(!local_url.exists());
}

#[test]
fn local_url_paths_still_enforce_byte_and_control_character_bounds() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    for declaration in ["/tmp/source\\nname".to_string(), format!("/{}", "x".repeat(2048))] {
        std::fs::write(
            parent.join(".gitmodules"),
            format!("[submodule \"child\"]\n\tpath = child\n\turl = \"{declaration}\"\n"),
        )
        .unwrap();
        let listing = git_engine::list_submodules(parent.to_str().unwrap(), || Ok(())).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert!(
            listing.issues.iter().any(|issue| issue.reason == SubmoduleIssueReason::UrlRejected)
        );
        assert!(matches!(
            listing.entries[0].metadata,
            SubmoduleMetadata::Configured { url: None, .. }
        ));
    }
}

#[test]
fn configured_quoted_space_path_and_slash_name_keep_exact_relationship() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    Repository::init(parent.join(" child ")).unwrap();
    Repository::init(parent.join("child")).unwrap();
    configured(&parent, "nested/child", " child ");
    let listing = git_engine::list_submodules(parent.to_str().unwrap(), || Ok(())).unwrap();
    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, " child ");
    let SubmoduleMetadata::Configured { name, url: Some(url) } = &listing.entries[0].metadata
    else {
        panic!("expected declared metadata");
    };
    assert_eq!(name, "nested/child");
    assert_eq!(url.display, "https://example.invalid/repo");
    assert!(url.redacted);
    assert!(git_engine::inspect_submodule(parent.to_str().unwrap(), "child", || Ok(())).is_err());
    let inspected =
        git_engine::inspect_submodule(parent.to_str().unwrap(), " child ", || Ok(())).unwrap();
    assert!(matches!(inspected.checkout, SubmoduleCheckout::Available { .. }));
}

#[test]
fn corrupt_head_tree_is_unavailable_instead_of_unborn() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    let repository = Repository::init(&parent).unwrap();
    configured(&parent, "child", "child");
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitmodules")).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "parent", &tree, &[]).unwrap();
    drop(tree);
    drop(index);
    let encoded = tree_oid.to_string();
    let object = repository.path().join("objects").join(&encoded[..2]).join(&encoded[2..]);
    drop(repository);
    std::fs::remove_file(object).unwrap();
    let result = git_engine::list_submodules(parent.to_str().unwrap(), || Ok(()));
    assert!(
        matches!(result, Err(shared_errors::Error::Git { operation, .. }) if operation == "submodule_head_tree")
    );
}

#[test]
fn missing_nested_head_tree_reports_git_error_instead_of_budget_exhaustion() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    let repository = Repository::init(&parent).unwrap();
    configured(&parent, "child", "nested/child");
    std::fs::create_dir(parent.join("nested")).unwrap();
    std::fs::write(parent.join("nested/file.txt"), "nested").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(".gitmodules")).unwrap();
    index.add_path(Path::new("nested/file.txt")).unwrap();
    index.write().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let nested_oid = tree.get_name("nested").unwrap().id();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "parent", &tree, &[]).unwrap();
    drop(tree);
    drop(index);
    let encoded = nested_oid.to_string();
    let object = repository.path().join("objects").join(&encoded[..2]).join(&encoded[2..]);
    drop(repository);
    std::fs::remove_file(object).unwrap();
    let result = git_engine::list_submodules(parent.to_str().unwrap(), || Ok(()));
    assert!(
        matches!(result, Err(shared_errors::Error::Git { operation, .. }) if operation == "submodule_head_tree")
    );
}

#[test]
fn external_gitdir_is_refused_before_loading_its_invalid_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    let outside = Repository::init(directory.path().join("outside")).unwrap();
    let gitdir = outside.path().to_path_buf();
    drop(outside);
    std::fs::write(gitdir.join("config"), "invalid external configuration\n").unwrap();
    std::fs::create_dir(parent.join("child")).unwrap();
    std::fs::write(parent.join("child/.git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    configured(&parent, "child", "child");
    let inspected =
        git_engine::inspect_submodule(parent.to_str().unwrap(), "child", || Ok(())).unwrap();
    assert_eq!(
        inspected.checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirEscapesRepository }
    );
}

#[cfg(unix)]
#[test]
fn fifo_child_config_is_refused_before_libgit2_can_block_on_open() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    let child = Repository::init(parent.join("child")).unwrap();
    let config = child.path().join("config");
    drop(child);
    std::fs::remove_file(&config).unwrap();
    make_fifo(&config);
    configured(&parent, "child", "child");
    let inspected =
        git_engine::inspect_submodule(parent.to_str().unwrap(), "child", || Ok(())).unwrap();
    assert_eq!(
        inspected.checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirUnreadable }
    );
}

#[cfg(unix)]
#[test]
fn fifo_ignore_input_is_incomplete_without_hiding_confirmed_tracked_changes() {
    let directory = tempfile::tempdir().unwrap();
    let parent = directory.path().join("parent");
    Repository::init(&parent).unwrap();
    let child_path = parent.join("child");
    let child = Repository::init(&child_path).unwrap();
    std::fs::write(child_path.join("tracked"), b"original\n").unwrap();
    let mut index = child.index().unwrap();
    index.add_path(Path::new("tracked")).unwrap();
    index.write().unwrap();
    let tree = child.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    child.commit(Some("HEAD"), &signature, &signature, "child", &tree, &[]).unwrap();
    drop(tree);
    drop(index);
    drop(child);
    configured(&parent, "child", "child");
    make_fifo(&child_path.join(".gitignore"));
    std::fs::write(child_path.join("untracked"), b"untracked\n").unwrap();
    std::fs::write(child_path.join("tracked"), b"changed tracked content\n").unwrap();
    let inspected =
        git_engine::inspect_submodule(parent.to_str().unwrap(), "child", || Ok(())).unwrap();
    let SubmoduleCheckout::Available { dirty, .. } = inspected.checkout else {
        panic!("expected readable child");
    };
    assert!(matches!(dirty, SubmoduleDirty::Dirty { modified: 1, truncated: true, .. }));
    std::fs::write(child_path.join("tracked"), b"original\n").unwrap();
    let inspected =
        git_engine::inspect_submodule(parent.to_str().unwrap(), "child", || Ok(())).unwrap();
    let SubmoduleCheckout::Available { dirty, .. } = inspected.checkout else {
        panic!("expected readable child");
    };
    assert_eq!(
        dirty,
        SubmoduleDirty::Unknown { reason: SubmoduleDirtyUnknown::UnsupportedIgnoreRules }
    );
}

#[cfg(unix)]
const FIFO_PERMISSIONS: libc::mode_t = 0o600;

#[cfg(unix)]
fn make_fifo(path: &std::path::Path) {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str()))
        .expect("fifo path");
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), FIFO_PERMISSIONS) }, 0);
}

fn linked_worktree_submodule(modules_owner: &str) -> SubmoduleCheckout {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let main = root.join("main");
    let repository = Repository::init(&main).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let tree =
        repository.find_tree(repository.treebuilder(None).unwrap().write().unwrap()).unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "root", &tree, &[]).unwrap();
    let linked = root.join("linked");
    let sibling = root.join("sibling");
    repository.worktree("linked", &linked, None).unwrap();
    repository.worktree("sibling", &sibling, None).unwrap();
    let child_workdir = linked.join("child");
    let child = Repository::init(&child_workdir).unwrap();
    let initial_gitdir = child.path().to_path_buf();
    drop(child);
    let modules = repository.path().join("worktrees").join(modules_owner).join("modules");
    std::fs::create_dir_all(&modules).unwrap();
    let moved = modules.join("child");
    std::fs::rename(&initial_gitdir, &moved).unwrap();
    Repository::open(&moved)
        .unwrap()
        .config()
        .unwrap()
        .set_str("core.worktree", child_workdir.to_str().unwrap())
        .unwrap();
    std::fs::write(child_workdir.join(".git"), format!("gitdir: {}\n", moved.display())).unwrap();
    configured(&linked, "child", "child");
    git_engine::inspect_submodule(linked.to_str().unwrap(), "child", || Ok(())).unwrap().checkout
}

#[test]
fn linked_worktree_submodule_gitdir_under_its_own_git_dir_is_available() {
    assert!(matches!(linked_worktree_submodule("linked"), SubmoduleCheckout::Available { .. }));
}

#[test]
fn linked_worktree_submodule_gitdir_under_another_worktrees_git_dir_is_refused() {
    assert_eq!(
        linked_worktree_submodule("sibling"),
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirEscapesRepository }
    );
}
