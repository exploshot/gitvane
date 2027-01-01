use std::path::PathBuf;

const GIT_DIRECTORY_FILE: &str = ".git";
const GIT_DIRECTORY_PREFIX: &str = "gitdir: ";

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

#[test]
fn existing_directory_with_invalid_git_metadata_is_typed_unavailable() {
    let fixture = tempfile::tempdir().unwrap();
    let repository_path = fixture.path().join("repository");
    std::fs::create_dir(&repository_path).unwrap();
    std::fs::write(repository_path.join(GIT_DIRECTORY_FILE), "invalid gitdir pointer\n").unwrap();
    let error = engine_git::repository_metadata(repository_path.to_str().unwrap()).unwrap_err();
    assert!(matches!(
        &error,
        shared_errors::Error::RepositoryPathUnavailable { path }
            | shared_errors::Error::RepositoryNotFound { path }
            if path == &repository_path
    ));
    assert!(shared_errors::is_repository_unavailable_code(error.code()));
}

#[test]
fn git_dir_without_work_tree_discovers_the_invocation_directory() {
    const ISOLATED: &str = "GITVANE_REPOSITORY_DISCOVERY_ISOLATED";
    if std::env::var_os(ISOLATED).is_none() {
        let before_git_dir = std::env::var_os("GIT_DIR");
        let before_work_tree = std::env::var_os("GIT_WORK_TREE");
        let output = test_support::test_process(&test_support::this_test())
            .arg("--nocapture")
            .env(ISOLATED, "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_DISCOVERY_ACROSS_FILESYSTEM")
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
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
    let discovered = engine_git::discover_repository_root(&invocation, true).unwrap();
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
            engine_git::discover_repository_root(&invocation, false),
            Err(shared_errors::Error::Validation { reason })
                if reason == "GIT_DISCOVERY_ACROSS_FILESYSTEM must contain UTF-8"
        ));
    }
}

#[cfg(unix)]
#[test]
fn missing_bound_worktree_reports_typed_unavailable_path() {
    let fixture = tempfile::tempdir().unwrap();
    let worktree = fixture.path().join("worktree");
    let moved = fixture.path().join("moved");
    git2::Repository::init(&worktree).unwrap();
    let metadata = engine_git::repository_metadata(worktree.to_str().unwrap()).unwrap();
    std::fs::rename(&worktree, &moved).unwrap();

    let error = engine_git::with_repository_binding(&worktree, &metadata, || Ok(()))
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

    let error = engine_git::repository_metadata(worktree.to_str().unwrap()).unwrap_err();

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

#[test]
fn a_lore_workspace_is_named_instead_of_reported_as_missing() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().canonicalize().unwrap().join("workspace");
    let inside = workspace.join("content");
    std::fs::create_dir_all(&inside).unwrap();
    for control in [".lore", ".urc"] {
        std::fs::create_dir(workspace.join(control)).unwrap();

        let missing = shared_errors::Error::RepositoryNotFound { path: inside.clone() };
        let error = engine_git::explain_missing_repository(missing);

        assert!(
            matches!(
                &error,
                shared_errors::Error::UnsupportedRepository {
                    path,
                    kind: shared_errors::ForeignRepositoryKind::Lore,
                } if path == &workspace
            ),
            "{error:?}"
        );
        std::fs::remove_dir(workspace.join(control)).unwrap();
    }
    let missing = shared_errors::Error::RepositoryNotFound { path: inside };
    assert!(matches!(
        engine_git::explain_missing_repository(missing),
        shared_errors::Error::RepositoryNotFound { .. }
    ));
}
