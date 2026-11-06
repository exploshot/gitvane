use shared_types::{PullPolicy, RepositoryCommandOptions};

const REMOTE_ORIGIN: &str = "origin";

fn identity(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let common = root.join(name);
    std::fs::create_dir(&common).expect("repository identity");
    common
}

#[test]
fn unknown_repository_reads_defaults_until_options_are_saved() {
    let directory = tempfile::tempdir().expect("fixture");
    let first = identity(directory.path(), "first");
    let second = identity(directory.path(), "second");
    let store = store::open_app_sql_store(directory.path()).expect("store");

    let initial = workspace_runtime::repository_command_options::read(&store, &first)
        .expect("default options");
    assert_eq!(initial, RepositoryCommandOptions::default());

    let saved = RepositoryCommandOptions {
        fetch_remote: Some(REMOTE_ORIGIN.to_owned()),
        fetch_prune: true,
        fetch_tags: false,
        pull_policy: PullPolicy::Rebase,
        push_remote: Some(REMOTE_ORIGIN.to_owned()),
    };
    let returned =
        workspace_runtime::repository_command_options::set(&store, &first, saved.clone())
            .expect("save options");
    assert_eq!(returned, saved);
    assert_eq!(
        workspace_runtime::repository_command_options::read(&store, &first).expect("reload"),
        saved
    );
    assert_eq!(
        workspace_runtime::repository_command_options::read(&store, &second)
            .expect("other repository"),
        RepositoryCommandOptions::default()
    );
}

#[cfg(unix)]
#[test]
fn a_non_utf8_repository_identity_is_refused_with_a_validation_error() {
    use std::os::unix::ffi::OsStrExt;

    let directory = tempfile::tempdir().expect("fixture");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let invalid = std::path::Path::new(std::ffi::OsStr::from_bytes(&[0x66, 0x80, 0x67]));
    let error = workspace_runtime::repository_command_options::read(&store, invalid)
        .expect_err("non-UTF-8 identity must fail");
    assert!(matches!(error, shared_errors::Error::Validation { .. }));
}
