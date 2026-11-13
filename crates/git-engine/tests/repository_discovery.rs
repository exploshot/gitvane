use std::path::{Path, PathBuf};

use shared_types::RepositoryUnavailableReason;

const GIT_DIRECTORY_FILE: &str = ".git";
const GIT_DIRECTORY_PREFIX: &str = "gitdir: ";
const HEAD_FILE: &str = "HEAD";

#[cfg(unix)]
struct RestorePermissions {
    path: PathBuf,
    permissions: std::fs::Permissions,
}

#[cfg(unix)]
impl RestorePermissions {
    fn deny(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;

        let permissions = std::fs::metadata(&path).unwrap().permissions();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        Self { path, permissions }
    }
}

#[cfg(unix)]
impl Drop for RestorePermissions {
    fn drop(&mut self) {
        std::fs::set_permissions(&self.path, self.permissions.clone()).unwrap();
    }
}

fn worktree_with_gitdir_target(target: &Path) -> (tempfile::TempDir, PathBuf) {
    let fixture = tempfile::tempdir().unwrap();
    let worktree = fixture.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let gitdir = fixture.path().join(target);
    std::fs::create_dir_all(&gitdir).unwrap();
    std::fs::write(
        worktree.join(GIT_DIRECTORY_FILE),
        format!("{GIT_DIRECTORY_PREFIX}../{}\n", target.display()),
    )
    .unwrap();
    (fixture, gitdir)
}

#[cfg(unix)]
#[test]
fn gitdir_file_reports_permission_denied_for_unreadable_target() {
    let (fixture, gitdir) = worktree_with_gitdir_target(Path::new("admin"));
    std::fs::write(gitdir.join(HEAD_FILE), "ref: refs/heads/main\n").unwrap();
    let _restore = RestorePermissions::deny(gitdir);
    let worktree = fixture.path().join("worktree");

    assert_eq!(
        git_engine::repository_unavailable_reason(&worktree),
        RepositoryUnavailableReason::PermissionDenied
    );
}

#[test]
fn gitdir_file_reports_missing_repository_for_missing_target() {
    let (fixture, gitdir) = worktree_with_gitdir_target(Path::new("missing"));
    std::fs::remove_dir(gitdir).unwrap();
    let worktree = fixture.path().join("worktree");

    assert_eq!(
        git_engine::repository_unavailable_reason(&worktree),
        RepositoryUnavailableReason::Missing
    );
}

#[test]
fn existing_directory_with_invalid_git_metadata_is_typed_unavailable() {
    let fixture = tempfile::tempdir().unwrap();
    let repository_path = fixture.path().join("repository");
    std::fs::create_dir(&repository_path).unwrap();
    std::fs::write(repository_path.join(GIT_DIRECTORY_FILE), "invalid gitdir pointer\n").unwrap();
    let error = git_engine::repository_metadata(repository_path.to_str().unwrap()).unwrap_err();
    assert!(matches!(
        &error,
        shared_errors::Error::RepositoryPathUnavailable { path }
            | shared_errors::Error::RepositoryNotFound { path }
            if path == &repository_path
    ));
    assert!(shared_errors::is_repository_unavailable_code(error.code()));
}

#[test]
fn dangling_worktree_git_file_reports_typed_repository_loss_for_remotes() {
    let (fixture, gitdir) = worktree_with_gitdir_target(Path::new("removed-gitdir"));
    std::fs::remove_dir(gitdir).unwrap();
    let worktree = fixture.path().join("worktree");

    assert!(worktree.join(GIT_DIRECTORY_FILE).is_file());
    let result = git_engine::list_remotes(worktree.to_str().unwrap());
    assert!(matches!(
        result,
        Err(shared_errors::Error::RepositoryNotFound { path }) if path == worktree
    ));
}

#[test]
fn git_dir_without_work_tree_discovers_the_invocation_directory() {
    const ISOLATED: &str = "GITVANE_REPOSITORY_DISCOVERY_ISOLATED";
    if std::env::var_os(ISOLATED).is_none() {
        let before_git_dir = std::env::var_os("GIT_DIR");
        let before_work_tree = std::env::var_os("GIT_WORK_TREE");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "repository_discovery::git_dir_without_work_tree_discovers_the_invocation_directory",
                "--nocapture",
            ])
            .env(ISOLATED, "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_DISCOVERY_ACROSS_FILESYSTEM")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
        assert_eq!(std::env::var_os("GIT_DIR"), before_git_dir);
        assert_eq!(std::env::var_os("GIT_WORK_TREE"), before_work_tree);
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let repository_path = fixture.path().join("repository");
    let repository = git2::Repository::init(&repository_path).unwrap();
    let invocation = fixture.path().join("invocation");
    std::fs::create_dir(&invocation).unwrap();
    unsafe { std::env::set_var("GIT_DIR", repository.path()) };
    unsafe { std::env::remove_var("GIT_WORK_TREE") };
    let discovered = git_engine::discover_repository_root(&invocation, true).unwrap();
    assert_eq!(discovered, invocation.canonicalize().unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;

        unsafe {
            std::env::set_var(
                "GIT_DISCOVERY_ACROSS_FILESYSTEM",
                std::ffi::OsString::from_vec(vec![0xff]),
            )
        };
        assert!(matches!(
            git_engine::discover_repository_root(&invocation, false),
            Err(shared_errors::Error::Validation { reason })
                if reason == "GIT_DISCOVERY_ACROSS_FILESYSTEM must contain UTF-8"
        ));
    }
}

#[test]
fn git_dir_discovery_does_not_pollute_the_shared_test_process() {
    let before_git_dir = std::env::var_os("GIT_DIR");
    let before_work_tree = std::env::var_os("GIT_WORK_TREE");
    git_dir_without_work_tree_discovers_the_invocation_directory();
    assert_eq!(std::env::var_os("GIT_DIR"), before_git_dir);
    assert_eq!(std::env::var_os("GIT_WORK_TREE"), before_work_tree);
}

#[test]
fn bare_repository_discovers_its_git_directory() {
    let fixture = tempfile::tempdir().unwrap();
    let path = fixture.path().join("bare.git");
    git2::Repository::init_bare(&path).unwrap();
    let discovered = git_engine::discover_repository_root(&path, false).unwrap();
    assert_eq!(discovered, path.canonicalize().unwrap());
}

#[cfg(unix)]
#[test]
fn missing_bound_worktree_reports_typed_unavailable_path() {
    let fixture = tempfile::tempdir().unwrap();
    let worktree = fixture.path().join("worktree");
    let moved = fixture.path().join("moved");
    git2::Repository::init(&worktree).unwrap();
    let metadata = git_engine::repository_metadata(worktree.to_str().unwrap()).unwrap();
    std::fs::rename(&worktree, &moved).unwrap();

    let error = git_engine::with_repository_binding(&worktree, &metadata, || Ok(()))
        .expect_err("missing bound worktree must be unavailable");
    assert!(
        matches!(error, shared_errors::Error::RepositoryPathUnavailable { path } if path == worktree)
    );
}

#[cfg(unix)]
#[test]
fn unreadable_git_file_is_permission_denied_not_missing() {
    let fixture = tempfile::tempdir().unwrap();
    let worktree = fixture.path().join("worktree");
    std::fs::create_dir(&worktree).unwrap();
    let git_file = worktree.join(GIT_DIRECTORY_FILE);
    std::fs::write(&git_file, format!("{GIT_DIRECTORY_PREFIX}../admin\n")).unwrap();
    let reported_file = worktree.canonicalize().unwrap().join(GIT_DIRECTORY_FILE);
    let _restore = RestorePermissions::deny(git_file.clone());
    let read_error = std::fs::read_to_string(&git_file).unwrap_err();
    assert_eq!(read_error.kind(), std::io::ErrorKind::PermissionDenied);

    let error = git_engine::repository_metadata(worktree.to_str().unwrap()).unwrap_err();

    assert!(
        matches!(
            &error,
            shared_errors::Error::PreviewSourceUnavailable {
                path,
                reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
            } if path == &reported_file
        ),
        "{error:?}"
    );
    assert!(shared_errors::is_repository_unavailable_code(error.code()));
}
