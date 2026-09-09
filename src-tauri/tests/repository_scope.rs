use std::path::Path;
use std::process::Command;

use ngg::error::IpcError;
use ngg::ipc::dispatch::{
    grant_repository_identity, remove_repository_grant, repository_identity_from_directory,
    GrantSource,
};
use ngg::ipc::{list_branches, revoke_repository_scope, seed_repository_scope};
use shared_types::{WorkspaceSession, WorkspaceTab};

const TAB_SURFACE: &str = "history";

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

fn repository(root: &Path, name: &str) -> std::path::PathBuf {
    let path = root.join(name);
    std::fs::create_dir(&path).unwrap();
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.email", "scope@example.test"]);
    git(&path, &["config", "user.name", "Scope"]);
    git(&path, &["commit", "--allow-empty", "-m", "root"]);
    path
}

fn enroll(path: &Path) -> String {
    let identity = repository_identity_from_directory(path).unwrap();
    let text = identity.as_str().to_owned();
    grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    text
}

fn opaque_refusal() -> IpcError {
    IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None })
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_unenrolled_repository_and_an_absent_path_are_refused_identically() {
    let root = tempfile::tempdir().unwrap();
    let present = repository(root.path(), "present");
    let absent = root.path().join("absent");
    assert!(present.join(".git").is_dir());
    assert!(!absent.exists());

    let refused_repository = list_branches(text(&present)).await.unwrap_err();
    let refused_absent = list_branches(text(&absent)).await.unwrap_err();

    assert_eq!(refused_repository, refused_absent);
    assert_eq!(refused_repository, opaque_refusal());
    assert_eq!(refused_repository.message, refused_absent.message);
}

#[tokio::test]
async fn a_persisted_workspace_session_does_not_authorise_its_repository() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "session");
    let store = store::open_app_store(&data).unwrap();
    let session = WorkspaceSession {
        tabs: vec![WorkspaceTab {
            id: "tab-1".to_owned(),
            title: "session".to_owned(),
            repository_path: Some(text(&repo)),
            review: None,
            surface: TAB_SURFACE.to_owned(),
        }],
        active_tab_id: Some("tab-1".to_owned()),
    };
    store::put_workspace_session(&store, &session).unwrap();
    assert_eq!(store::get_workspace_session(&store).unwrap(), Some(session));
    assert!(store::load_authorized_repositories(&store).unwrap().grants.is_empty());

    let seeded = seed_repository_scope(&store).unwrap();
    assert_eq!(seeded.restored, 0);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.mismatched, 0);
    assert_eq!(seeded.unreadable, 0);
    let refused = list_branches(text(&repo)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());

    let identity = repository_identity_from_directory(&repo).unwrap();
    store::record_authorized_repository(&store, identity.as_str(), &text(&repo)).unwrap();
    let seeded = seed_repository_scope(&store).unwrap();
    assert_eq!(seeded.restored, 1);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.mismatched, 0);
    assert_eq!(seeded.unreadable, 0);
    let branches = list_branches(text(&repo)).await.unwrap();
    assert!(!branches.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_and_a_trailing_slash_reach_the_same_grant() {
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "aliased");
    let other = repository(root.path(), "other");
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&repo, &alias).unwrap();
    enroll(&repo);

    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());
    assert!(!list_branches(format!("{}/", text(&repo))).await.unwrap().is_empty());
    assert!(!list_branches(text(&alias)).await.unwrap().is_empty());
    let refused = list_branches(text(&other)).await.unwrap_err();

    assert_eq!(refused, opaque_refusal());
}

#[tokio::test]
async fn revoking_a_grant_refuses_the_next_call() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "revoked");
    let store = store::open_app_store(&data).unwrap();
    let identity = enroll(&repo);
    store::record_authorized_repository(&store, &identity, &text(&repo)).unwrap();
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());

    assert!(store::remove_authorized_repository(&store, &identity).unwrap());
    assert!(remove_repository_grant(&identity).unwrap());
    assert!(store::load_authorized_repositories(&store).unwrap().grants.is_empty());

    let refused = list_branches(text(&repo)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    assert!(!remove_repository_grant(&identity).unwrap());
}

#[tokio::test]
async fn a_recorded_identity_that_no_longer_matches_its_path_is_not_restored() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let recorded = repository(root.path(), "mismatch-recorded");
    let occupant = repository(root.path(), "mismatch-occupant");
    let store = store::open_app_store(&data).unwrap();

    let stale_identity = repository_identity_from_directory(&recorded).unwrap();
    let occupant_identity = repository_identity_from_directory(&occupant).unwrap();
    assert_ne!(stale_identity.as_str(), occupant_identity.as_str());
    store::record_authorized_repository(&store, stale_identity.as_str(), &text(&occupant)).unwrap();
    let stored = store::load_authorized_repositories(&store).unwrap();
    assert_eq!(stored.grants.len(), 1, "the fixture must record exactly one stale grant");
    assert!(stored.recoveries.is_empty());

    let seeded = seed_repository_scope(&store).unwrap();
    assert_eq!(seeded.mismatched, 1);
    assert_eq!(seeded.restored, 0);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.unreadable, 0);

    let refused = list_branches(text(&occupant)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    assert!(store::load_authorized_repositories(&store).unwrap().grants.is_empty());
}

#[tokio::test]
async fn revoking_a_mismatched_grant_reports_no_success_and_leaves_nothing_reachable() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let recorded = repository(root.path(), "revoke-mismatch-recorded");
    let occupant = repository(root.path(), "revoke-mismatch-occupant");
    let store = store::open_app_store(&data).unwrap();

    let stale_identity = repository_identity_from_directory(&recorded).unwrap();
    store::record_authorized_repository(&store, stale_identity.as_str(), &text(&occupant)).unwrap();
    assert_eq!(store::load_authorized_repositories(&store).unwrap().grants.len(), 1);
    seed_repository_scope(&store).unwrap();

    assert!(
        !revoke_repository_scope(&store, stale_identity.as_str()).unwrap(),
        "a grant that was never restored must not report a successful revocation"
    );
    let refused = list_branches(text(&occupant)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    assert!(store::load_authorized_repositories(&store).unwrap().grants.is_empty());
}

#[tokio::test]
async fn a_corrupt_grant_row_does_not_stop_the_remaining_grants_from_seeding() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "seed-recovery");
    let store = store::open_app_store(&data).unwrap();

    let identity = repository_identity_from_directory(&repo).unwrap();
    store::record_authorized_repository(&store, identity.as_str(), &text(&repo)).unwrap();
    let write = store.begin_write().unwrap();
    {
        let mut table = write.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap();
        table.insert("directory:404:404", b"\x01 not a grant".as_slice()).unwrap();
    }
    write.commit().unwrap();

    let load = store::load_authorized_repositories(&store).unwrap();
    assert_eq!(load.grants.len(), 1, "the fixture must hold one decodable grant");
    assert_eq!(load.recoveries.len(), 1, "the fixture must hold one undecodable grant");

    let seeded = seed_repository_scope(&store).unwrap();
    assert_eq!(seeded.restored, 1);
    assert_eq!(seeded.unreadable, 1);
    assert_eq!(seeded.mismatched, 0);
    let visible = ngg::ipc::repository_grant_list(&store).unwrap();
    assert_eq!(visible.grants.len(), load.grants.len());
    assert_eq!(visible.unreadable_count, load.recoveries.len());
    assert!(visible.grants[0].active);
    let preserved = store::load_authorized_repositories(&store).unwrap();
    assert_eq!(preserved.recoveries.len(), load.recoveries.len());
    assert_eq!(preserved.grants.len(), load.grants.len());
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());
}
