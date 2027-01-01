use engine_shared::explain_missing_repository;
use shared_errors::{Error, ForeignRepositoryKind};

#[test]
fn a_lore_workspace_is_named_instead_of_reported_as_missing() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().canonicalize().unwrap().join("workspace");
    let inside = workspace.join("content");
    std::fs::create_dir_all(&inside).unwrap();
    for control in [".lore", ".urc"] {
        std::fs::create_dir(workspace.join(control)).unwrap();

        let missing = Error::RepositoryNotFound { path: inside.clone() };
        let error = explain_missing_repository(missing);

        assert!(
            matches!(
                &error,
                Error::UnsupportedRepository {
                    path,
                    kind: ForeignRepositoryKind::Lore,
                } if path == &workspace
            ),
            "{error:?}"
        );
        std::fs::remove_dir(workspace.join(control)).unwrap();
    }
    let missing = Error::RepositoryNotFound { path: inside };
    assert!(matches!(explain_missing_repository(missing), Error::RepositoryNotFound { .. }));
}

#[test]
fn a_jujutsu_folder_without_git_is_named_instead_of_reported_as_missing() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace = fixture.path().canonicalize().unwrap();
    std::fs::create_dir(workspace.join(".jj")).unwrap();

    let missing = Error::RepositoryNotFound { path: workspace.clone() };

    assert!(matches!(
        explain_missing_repository(missing),
        Error::UnsupportedRepository { path, kind: ForeignRepositoryKind::Jujutsu }
            if path == workspace
    ));
}
