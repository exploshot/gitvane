use std::path::Path;

use git2::{Repository, Signature};
use shared_types::{SubmoduleCheckout, SubmoduleRefusal};

fn configured(parent: &Path, name: &str, path: &str) {
    std::fs::write(parent.join(".gitmodules"), format!(
        "[SuBmOdUlE \"{name}\"]\n\tpath = \"{path}\"\n\turl = https://user:secret@example.invalid/repo?token=secret#secret\n"
    )).unwrap();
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
