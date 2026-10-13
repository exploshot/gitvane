#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::{Duration, Instant};

use ngg::error::{IpcError, IpcErrorCode};
use ngg::ipc::dispatch::{
    GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory, run_repository_mutation, run_repository_read,
};
use ngg::ipc::{record_repository_scope, revoke_repository_scope, seed_repository_scope};
use shared_types::{
    BranchRef, HistoryEdit, PatchApplyRequest, ResetMode, ResetRequest, WorkspaceSession,
    WorkspaceTab, WorktreeRemoveWithBranchRequest,
};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};

use crate::common;

#[cfg(target_os = "macos")]
const UNMOUNTED_LEGACY_DEVICE: u64 = u64::MAX;

async fn read(repo_path: String, operation: ReadOperation) -> Result<ReadResult, IpcError> {
    run_repository_read(None, repo_path, operation, ReadServices::default(), None).await
}

async fn mutate(
    repo_path: String,
    operation: MutationOperation,
) -> Result<MutationResult, IpcError> {
    run_repository_mutation(None, repo_path, operation, None).await
}

async fn list_branches(repo_path: String) -> Result<Vec<BranchRef>, IpcError> {
    Ok(read(repo_path, ReadOperation::Branches {}).await?.into_branches()?)
}

async fn list_worktrees(repo_path: String) -> Result<(), IpcError> {
    read(repo_path, ReadOperation::Worktrees {}).await?.into_list_worktrees()?;
    Ok(())
}

async fn get_repository_status(repo_path: String) -> Result<(), IpcError> {
    read(repo_path, ReadOperation::Status {}).await?.into_status()?;
    Ok(())
}

async fn list_remotes(repo_path: String) -> Result<(), IpcError> {
    read(repo_path, ReadOperation::Remotes {}).await?.into_list_remotes()?;
    Ok(())
}

async fn reset_branch(repo_path: String, request: ResetRequest) -> Result<(), IpcError> {
    mutate(repo_path, MutationOperation::ResetBranch { request }).await?.into_reset_branch()?;
    Ok(())
}

async fn remove_worktree_with_branch(
    repo_path: String,
    request: WorktreeRemoveWithBranchRequest,
) -> Result<(), IpcError> {
    let operation = MutationOperation::RemoveWorktreeWithBranch { request, force: 0 };
    mutate(repo_path, operation).await?.into_remove_worktree_with_branch()?;
    Ok(())
}

async fn apply_patch(repo_path: String, request: PatchApplyRequest) -> Result<(), IpcError> {
    mutate(repo_path, MutationOperation::ApplyPatch { request }).await?.into_apply_patch()?;
    Ok(())
}

async fn apply_history_edit(repo_path: String, edit: HistoryEdit) -> Result<(), IpcError> {
    let operation = MutationOperation::HistoryEdit { edit };
    mutate(repo_path, operation).await?.into_apply_history_edit()?;
    Ok(())
}

async fn prune_worktrees(repo_path: String) -> Result<(), IpcError> {
    let operation = MutationOperation::PruneWorktrees {};
    mutate(repo_path, operation).await?.into_prune_worktrees()?;
    Ok(())
}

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
    grant_repository_to_scope(identity, path, GrantSource::UserDialog).unwrap();
    text
}

fn opaque_refusal() -> IpcError {
    IpcError::from(shared_errors::Error::RepositoryNotInSession { path: None })
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

#[tokio::test]
async fn an_unenrolled_repository_and_an_absent_ungranted_path_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let present = repository(root.path(), "present");
    let absent = root.path().join("absent");
    assert!(present.join(".git").is_dir());
    assert!(!absent.exists());

    let refused_repository = list_branches(text(&present)).await.unwrap_err();
    let refused_absent = list_branches(text(&absent)).await.unwrap_err();

    assert_eq!(refused_repository, opaque_refusal());
    assert_eq!(refused_absent, opaque_refusal());
}

#[tokio::test]
async fn a_persisted_workspace_session_does_not_authorise_its_repository() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "session");
    let sql_store = store::open_app_sql_store(&data).unwrap();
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
    store::put_workspace_session(&sql_store, &session).unwrap();
    assert_eq!(store::get_workspace_session(&sql_store).unwrap(), Some(session));
    assert!(
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui)
            .unwrap()
            .grants
            .is_empty()
    );

    let seeded = seed_repository_scope(&sql_store).unwrap();
    assert_eq!(seeded.restored, 0);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.mismatched, 0);
    assert_eq!(seeded.unreadable, 0);
    let refused = list_branches(text(&repo)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());

    let identity = repository_identity_from_directory(&repo).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        identity.as_str(),
        &text(&repo),
    )
    .unwrap();
    let seeded = seed_repository_scope(&sql_store).unwrap();
    assert_eq!(seeded.restored, 1);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.mismatched, 0);
    assert_eq!(seeded.unreadable, 0);
    let branches = list_branches(text(&repo)).await.unwrap();
    assert!(!branches.is_empty());
}

#[tokio::test]
async fn a_recorded_linked_worktree_grant_restores_after_scope_restarts() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "linked-parent");
    let linked = root.path().join("linked-checkout");
    let linked_text = text(&linked);
    git(&repo, &["worktree", "add", "-b", "linked", &linked_text]);
    let sql_store = store::open_app_sql_store(&data).unwrap();
    let identity = repository_identity_from_directory(&linked).unwrap();
    let recorded = identity.as_str().to_owned();
    record_repository_scope(&sql_store, identity, &linked).unwrap();
    assert!(remove_repository_grant(&recorded).unwrap());

    let seeded = seed_repository_scope(&sql_store).unwrap();

    assert_eq!(seeded.restored, 1);
    assert_eq!(seeded.mismatched, 0);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.unreadable, 0);
    get_repository_status(linked_text).await.unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_linked_worktree_legacy_grant_rekeys_only_after_explicit_open() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "renumber-parent");
    let linked = root.path().join("renumber-checkout");
    git(&repo, &["worktree", "add", "-b", "renumbered", &text(&linked)]);
    let canonical = linked.canonicalize().unwrap();
    let metadata = canonical.metadata().unwrap();
    let recorded = format!("directory:{}:{}", UNMOUNTED_LEGACY_DEVICE, metadata.ino());
    let live = repository_identity_from_directory(&canonical).unwrap();
    let sql_store = store::open_app_sql_store(&data).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        &recorded,
        &text(&canonical),
    )
    .unwrap();

    let seeded = seed_repository_scope(&sql_store).unwrap();

    assert_eq!(seeded.restored, 0);
    assert_eq!(seeded.mismatched, 1);
    assert_eq!(seeded.unavailable, 0);
    let before =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(before.grants.len(), 1);
    assert_eq!(before.grants[0].identity, recorded);
    assert!(get_repository_status(text(&canonical)).await.is_err());
    workspace_runtime::operational_repository::open_repository(
        &sql_store,
        ngg::ipc::dispatch::repository_scope(),
        &canonical,
    )
    .unwrap();
    let grants =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(grants.grants.len(), 1);
    assert_eq!(grants.grants[0].identity, live.as_str());
    assert_eq!(grants.grants[0].canonical_path, text(&canonical));
    get_repository_status(text(&canonical)).await.unwrap();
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
    let sql_store = store::open_app_sql_store(&data).unwrap();
    let identity = enroll(&repo);
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        &identity,
        &text(&repo),
    )
    .unwrap();
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());

    assert!(
        store::remove_authorized_repository(&sql_store, store::DurableGrantee::Gui, &identity,)
            .unwrap()
    );
    assert!(remove_repository_grant(&identity).unwrap());
    assert!(
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui)
            .unwrap()
            .grants
            .is_empty()
    );

    let refused = list_branches(text(&repo)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    assert!(!remove_repository_grant(&identity).unwrap());
}

#[tokio::test]
async fn failed_durable_revocation_keeps_the_active_grant_until_retry() {
    const EXPECTED_GRANTS: usize = 1;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "failed-revocation");
    let sql_store = store::open_app_sql_store(&data).unwrap();
    let identity = enroll(&repo);
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        &identity,
        &text(&repo),
    )
    .unwrap();
    let connection = rusqlite::Connection::open(store::sql_database_path(&data)).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_grant_delete BEFORE DELETE ON durable_authorized_repositories \
             BEGIN SELECT RAISE(ABORT, 'induced grant deletion failure'); END;",
        )
        .unwrap();

    assert!(revoke_repository_scope(&sql_store, &identity).is_err());
    assert!(
        ngg::ipc::dispatch::granted_repository_identities().unwrap().contains(&identity),
        "a failed durable deletion must leave the active grant in place"
    );
    let recorded =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(recorded.grants.len(), EXPECTED_GRANTS);
    assert_eq!(recorded.grants[0].identity, identity);
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());

    connection.execute_batch("DROP TRIGGER fail_grant_delete;").unwrap();
    drop(sql_store);
    let reopened = store::open_app_sql_store(&data).unwrap();
    assert_eq!(seed_repository_scope(&reopened).unwrap().restored, EXPECTED_GRANTS);
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());
    assert!(revoke_repository_scope(&reopened, &identity).unwrap());
    assert_eq!(list_branches(text(&repo)).await.unwrap_err(), opaque_refusal());
}

#[cfg(unix)]
#[tokio::test]
async fn a_grant_cannot_persist_between_revocation_deletion_and_scope_removal() {
    const OBSERVATION_WINDOW: Duration = Duration::from_secs(2);
    const POLL_INTERVAL: Duration = Duration::from_millis(10);
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "interleaved-revocation");
    let sql_store = Arc::new(store::open_app_sql_store(&data).unwrap());
    let identity = repository_identity_from_directory(&repo).unwrap();
    let identity_text = identity.as_str().to_owned();
    record_repository_scope(sql_store.as_ref(), identity.clone(), &repo).unwrap();
    let parent: OwnedFd = std::fs::File::open(root.path()).unwrap().into();
    let guard = ngg::ipc::dispatch::repository_scope()
        .guard_clone_destination(&root.path().join("unrelated-destination"), &parent)
        .unwrap();

    let revoke_store = Arc::clone(&sql_store);
    let revoke_identity = identity_text.clone();
    let revoker = std::thread::spawn(move || {
        revoke_repository_scope(revoke_store.as_ref(), &revoke_identity)
    });
    let deletion_deadline = Instant::now() + OBSERVATION_WINDOW;
    let deleted = loop {
        let grants =
            store::load_authorized_repositories(sql_store.as_ref(), store::DurableGrantee::Gui)
                .unwrap();
        if grants.grants.is_empty() {
            break true;
        }
        if Instant::now() >= deletion_deadline {
            break false;
        }
        std::thread::sleep(POLL_INTERVAL);
    };
    assert!(deleted, "revocation must delete the durable row before scope removal");

    let grant_store = Arc::clone(&sql_store);
    let grant_repo = repo.clone();
    let (started, receiver) = std::sync::mpsc::channel();
    let opener = std::thread::spawn(move || {
        started.send(()).unwrap();
        record_repository_scope(grant_store.as_ref(), identity, &grant_repo)
    });
    receiver.recv_timeout(OBSERVATION_WINDOW).unwrap();
    let observation_deadline = Instant::now() + OBSERVATION_WINDOW;
    let reappeared = loop {
        let grants =
            store::load_authorized_repositories(sql_store.as_ref(), store::DurableGrantee::Gui)
                .unwrap();
        if !grants.grants.is_empty() {
            break true;
        }
        if Instant::now() >= observation_deadline {
            break false;
        }
        std::thread::sleep(POLL_INTERVAL);
    };
    drop(guard);
    assert!(revoker.join().unwrap().unwrap());
    opener.join().unwrap().unwrap();
    assert!(!reappeared, "a new grant must wait until revocation has cleared the in-memory scope");
    assert!(revoke_repository_scope(sql_store.as_ref(), &identity_text).unwrap());
}

#[tokio::test]
async fn a_recorded_identity_that_no_longer_matches_its_path_is_not_restored() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let recorded = repository(root.path(), "mismatch-recorded");
    let occupant = repository(root.path(), "mismatch-occupant");
    let sql_store = store::open_app_sql_store(&data).unwrap();

    let stale_identity = repository_identity_from_directory(&recorded).unwrap();
    let occupant_identity = repository_identity_from_directory(&occupant).unwrap();
    assert_ne!(stale_identity.as_str(), occupant_identity.as_str());
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        stale_identity.as_str(),
        &text(&occupant),
    )
    .unwrap();
    let stored =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(stored.grants.len(), 1, "the fixture must record exactly one stale grant");
    assert!(stored.recoveries.is_empty());

    let seeded = seed_repository_scope(&sql_store).unwrap();
    assert_eq!(seeded.mismatched, 1);
    assert_eq!(seeded.restored, 0);
    assert_eq!(seeded.unavailable, 0);
    assert_eq!(seeded.unreadable, 0);

    let refused = list_branches(text(&occupant)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    let retained =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(retained.grants.len(), 1);
    assert_eq!(retained.grants[0].identity, stale_identity.as_str());
    let listed = ngg::ipc::repository_grant_list(&sql_store).unwrap();
    assert_eq!(listed.grants.len(), 1);
    assert!(!listed.grants[0].active);
    assert!(listed.grants[0].identity_changed);
}

#[tokio::test]
async fn revoking_a_mismatched_grant_reports_no_success_and_leaves_nothing_reachable() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let recorded = repository(root.path(), "revoke-mismatch-recorded");
    let occupant = repository(root.path(), "revoke-mismatch-occupant");
    let sql_store = store::open_app_sql_store(&data).unwrap();

    let stale_identity = repository_identity_from_directory(&recorded).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        stale_identity.as_str(),
        &text(&occupant),
    )
    .unwrap();
    assert_eq!(
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui)
            .unwrap()
            .grants
            .len(),
        1
    );
    seed_repository_scope(&sql_store).unwrap();

    assert!(
        !revoke_repository_scope(&sql_store, stale_identity.as_str()).unwrap(),
        "a grant that was never restored must not report a successful revocation"
    );
    let refused = list_branches(text(&occupant)).await.unwrap_err();
    assert_eq!(refused, opaque_refusal());
    let retained =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(retained.grants.len(), 1);
    assert_eq!(retained.grants[0].identity, stale_identity.as_str());
}

#[tokio::test]
async fn a_corrupt_grant_row_does_not_stop_the_remaining_grants_from_seeding() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let repo = repository(root.path(), "seed-recovery");
    let sql_store = store::open_app_sql_store(&data).unwrap();

    let identity = repository_identity_from_directory(&repo).unwrap();
    store::record_authorized_repository(
        &sql_store,
        store::DurableGrantee::Gui,
        identity.as_str(),
        &text(&repo),
    )
    .unwrap();
    rusqlite::Connection::open(data.join("state.sqlite3"))
        .unwrap()
        .execute(
            "INSERT INTO durable_authorized_repositories (grantee, record_key, payload) \
             VALUES (?1, ?2, ?3)",
            ("gui", "directory:404:404", vec![1_u8, b' ']),
        )
        .unwrap();

    let load = store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(load.grants.len(), 1, "the fixture must hold one decodable grant");
    assert_eq!(load.recoveries.len(), 1, "the fixture must hold one undecodable grant");

    let seeded = seed_repository_scope(&sql_store).unwrap();
    assert_eq!(seeded.restored, 1);
    assert_eq!(seeded.unreadable, 1);
    assert_eq!(seeded.mismatched, 0);
    let visible = ngg::ipc::repository_grant_list(&sql_store).unwrap();
    assert_eq!(visible.grants.len(), load.grants.len());
    assert_eq!(visible.unreadable_count, load.recoveries.len());
    assert!(visible.grants[0].active);
    let preserved =
        store::load_authorized_repositories(&sql_store, store::DurableGrantee::Gui).unwrap();
    assert_eq!(preserved.recoveries.len(), load.recoveries.len());
    assert_eq!(preserved.grants.len(), load.grants.len());
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());
}

const MAIN_BRANCH: &str = "main";
const ABSENT_OID: &str = "0000000000000000000000000000000000000000";
const EMPTY_PATCH: &str = "";
const COMMAND_BINDING_PREFIX: &str = "async ";

type Refusal = std::pin::Pin<Box<dyn std::future::Future<Output = Option<IpcError>> + Send>>;
type ScopedCall = fn(String) -> Refusal;

fn destructive_calls() -> Vec<(&'static str, ScopedCall)> {
    vec![
        ("reset_branch", |repo| {
            Box::pin(async move {
                reset_branch(
                    repo,
                    ResetRequest {
                        branch_name: MAIN_BRANCH.to_owned(),
                        target_oid: ABSENT_OID.to_owned(),
                        target_expression: None,
                        mode: ResetMode::Hard,
                    },
                )
                .await
                .err()
            })
        }),
        ("remove_worktree_with_branch", |repo| {
            Box::pin(async move {
                remove_worktree_with_branch(
                    repo.clone(),
                    WorktreeRemoveWithBranchRequest {
                        worktree_path: repo,
                        branch_name: MAIN_BRANCH.to_owned(),
                    },
                )
                .await
                .err()
            })
        }),
        ("apply_patch", |repo| {
            Box::pin(async move {
                apply_patch(repo, PatchApplyRequest { patch_text: EMPTY_PATCH.to_owned() })
                    .await
                    .err()
            })
        }),
        ("apply_history_edit", |repo| {
            Box::pin(async move {
                apply_history_edit(repo, HistoryEdit::Drop { commit_oid: ABSENT_OID.to_owned() })
                    .await
                    .err()
            })
        }),
        ("prune_worktrees", |repo| Box::pin(async move { prune_worktrees(repo).await.err() })),
    ]
}

fn read_calls() -> Vec<(&'static str, ScopedCall)> {
    vec![
        ("list_branches", |repo| Box::pin(async move { list_branches(repo).await.err() })),
        ("list_worktrees", |repo| Box::pin(async move { list_worktrees(repo).await.err() })),
        ("get_repository_status", |repo| {
            Box::pin(async move { get_repository_status(repo).await.err() })
        }),
        ("list_remotes", |repo| Box::pin(async move { list_remotes(repo).await.err() })),
    ]
}

fn scoped_calls() -> Vec<(&'static str, ScopedCall)> {
    let mut calls = destructive_calls();
    calls.extend(read_calls());
    calls
}

fn camel(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut upper = false;
    for character in name.chars() {
        if character == '_' {
            upper = true;
        } else if upper {
            out.extend(character.to_uppercase());
            upper = false;
        } else {
            out.push(character);
        }
    }
    out
}

async fn assert_refused(candidate: &str, reason: &str) {
    for (name, call) in scoped_calls() {
        let refused = call(candidate.to_owned())
            .await
            .unwrap_or_else(|| panic!("`{name}` accepted {reason} `{candidate}`"));
        assert_eq!(
            refused,
            opaque_refusal(),
            "`{name}` must refuse {reason} `{candidate}` with the opaque grant refusal"
        );
    }
}

#[test]
fn every_scope_tested_command_is_a_registered_ipc_command() {
    let exported =
        ngg::specta_builder().export_str(ngg::specta_typescript_config()).unwrap_or_else(|error| {
            panic!("specta export of the registered IPC surface failed: {error}")
        });
    let bindings = exported.matches(COMMAND_BINDING_PREFIX).count();
    let calls = scoped_calls();

    assert!(
        bindings >= calls.len(),
        "the registered IPC surface exports {bindings} bindings but this file drives {} commands; \
         the population under test cannot exceed the surface it is drawn from",
        calls.len()
    );
    for (name, _) in &calls {
        assert!(
            exported.contains(&format!("{COMMAND_BINDING_PREFIX}{}(", camel(name))),
            "`{name}` is driven by the repository-scope tests but is no longer a registered IPC \
             command; a renamed or deleted command must fail this file, not silently stop being \
             covered"
        );
    }
}

#[tokio::test]
async fn an_enrolled_repository_passes_the_grant_check_on_every_scoped_command() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "enrolled-surface");
    enroll(&repo);

    for (name, call) in read_calls() {
        assert!(
            call(text(&repo)).await.is_none(),
            "`{name}` must succeed against an enrolled repository"
        );
    }
    for (name, call) in destructive_calls() {
        if let Some(error) = call(text(&repo)).await {
            assert_ne!(
                error,
                opaque_refusal(),
                "`{name}` reached an enrolled repository yet still reported the grant refusal"
            );
        }
    }
}

#[tokio::test]
async fn a_repository_outside_the_enrolled_set_is_refused_by_every_scoped_command() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let enrolled = repository(root.path(), "inside");
    let outside = repository(root.path(), "outside");
    enroll(&enrolled);
    assert!(!list_branches(text(&enrolled)).await.unwrap().is_empty());
    assert!(outside.join(".git").is_dir(), "the fixture must be a real repository");

    assert_refused(&text(&outside), "an unenrolled repository").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_pointing_outside_the_enrolled_set_cannot_smuggle_a_path_in() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let enrolled = repository(root.path(), "smuggle-inside");
    let outside = repository(root.path(), "smuggle-outside");
    let alias = root.path().join("smuggle-alias");
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    enroll(&enrolled);
    assert_eq!(alias.canonicalize().unwrap(), outside.canonicalize().unwrap());

    assert_refused(&text(&alias), "a symlink to an unenrolled repository").await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_dangling_symlink_is_refused_rather_than_resolved_to_an_ancestor() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let enrolled = repository(root.path(), "dangling-inside");
    enroll(&enrolled);
    let dangling = enrolled.join("dangling-alias");
    std::os::unix::fs::symlink(enrolled.join("no-such-target"), &dangling).unwrap();
    assert!(dangling.symlink_metadata().is_ok(), "the fixture must be a live symlink");
    assert!(!dangling.exists(), "the fixture symlink must dangle");

    let calls = scoped_calls();
    assert!(!calls.is_empty());
    for (name, call) in calls {
        let error = call(text(&dangling)).await.expect("dangling path must fail");
        assert_eq!(error, opaque_refusal(), "{name}");
    }
}

#[tokio::test]
async fn a_relative_path_cannot_reach_an_enrolled_repository() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "relative-inside");
    enroll(&repo);
    let working = std::env::current_dir().unwrap();
    assert!(
        !repo.starts_with(&working),
        "the fixture must sit outside {} for a relative path to be a real escape attempt",
        working.display()
    );

    for candidate in [".", "relative-inside", "./relative-inside"] {
        assert_refused(candidate, "a relative path").await;
    }
}

#[tokio::test]
async fn a_parent_segment_is_refused_by_the_endpoint_parser_before_any_grant_lookup() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "parent-inside");
    enroll(&repo);
    let traversal = format!("{}/../{}", text(&repo), "parent-inside");

    for candidate in ["..", "../parent-inside", traversal.as_str()] {
        for (name, call) in scoped_calls() {
            let refused = call(candidate.to_owned())
                .await
                .unwrap_or_else(|| panic!("`{name}` accepted the parent segment `{candidate}`"));
            assert_eq!(
                refused.code,
                IpcErrorCode::RepositoryUriInvalid,
                "`{name}` must refuse `{candidate}` at the endpoint parser, before any grant lookup"
            );
        }
    }
}

#[tokio::test]
async fn a_regular_file_and_a_subdirectory_of_an_enrolled_repository_are_refused() {
    common::initialize_desktop_workers();
    let root = tempfile::tempdir().unwrap();
    let repo = repository(root.path(), "granularity");
    enroll(&repo);
    let file = repo.join("tracked.txt");
    std::fs::write(&file, "contents\n").unwrap();
    let child = repo.join("nested");
    std::fs::create_dir(&child).unwrap();
    assert!(!list_branches(text(&repo)).await.unwrap().is_empty());

    assert_refused(&text(&file), "a regular file").await;
    assert_refused(&text(&child), "a subdirectory of an enrolled repository").await;
}
