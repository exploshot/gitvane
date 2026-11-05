use agents::{
    CredentialPublication, read_selected_cli_credential,
    replace_selected_cli_credential_with_created_metadata_for_test,
    replace_selected_cli_credential_with_exchange_interleaving_for_test,
    replace_selected_cli_credential_with_interleaving_for_test,
    replace_selected_cli_credential_with_removal_interleaving_for_test,
    replace_selected_cli_credential_with_settlement_metadata_for_test, vendor_auth_probe,
};
use shared_errors::{CredentialSettlementCause, Error};
use shared_types::account_registry::AccountToolKind;
use std::cell::RefCell;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CREDENTIAL_BYTES: &[u8] = b"credential";
const VALID_CREDENTIAL_BYTES: &[u8] = br#"{"session":"present"}"#;
const OVERSIZED_CREDENTIAL_BYTES: usize = 1_048_577;
const ORIGINAL_SESSION: &[u8] = br#"{"session":"original"}"#;
const REFRESHED_SESSION: &[u8] = br#"{"session":"refreshed"}"#;
const COMPETING_REFRESH: &[u8] = br#"{"session":"competing-refresh"}"#;
const LATER_REFRESH: &[u8] = br#"{"session":"later-refresh"}"#;
const HOST_LOGIN: &[u8] = br#"{"session":"host-login"}"#;
const LATER_HOST_LOGIN: &[u8] = br#"{"session":"later-host-login"}"#;
const STAGED_LOGIN_FILE: &str = "auth.json.login";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const TEMPORARY_CREDENTIAL_PREFIX: &str = ".credential-";
const QUARANTINE_DIRECTORY_PREFIX: &str = ".gitvane-quarantine-";
const QUARANTINED_CREDENTIAL_NAME: &str = "credential";
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const UNREADABLE_CREDENTIAL_MODE: u32 = 0o000;
const CONCURRENT_MANAGED_APPEND_BYTES: &[u8] = b" ";
const PUBLICATION_WAIT: Duration = Duration::from_millis(500);

fn profile() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    (root, root_path, profile)
}

fn inspect(tool: AccountToolKind, root: &Path, profile: &Path) -> shared_errors::Result<bool> {
    vendor_auth_probe(tool, root, profile)
}

#[test]
fn codex_json_object_credential_is_signed_in() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
        .expect("credential");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).expect("status"));
    assert!(!inspect(AccountToolKind::ClaudeCode, &root, &profile).expect("other tool status"));
}

#[test]
fn selected_cli_credential_reads_only_its_regular_profile_file() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
        .expect("codex credential");
    assert_eq!(
        read_selected_cli_credential(AccountToolKind::Codex, &root, &profile)
            .expect("selected credential"),
        VALID_CREDENTIAL_BYTES
    );
    assert!(read_selected_cli_credential(AccountToolKind::ClaudeCode, &root, &profile).is_err());
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&profile, &alias).expect("profile alias");
    assert!(read_selected_cli_credential(AccountToolKind::Codex, &root, &alias).is_err());
}

#[test]
fn claude_json_object_credential_is_signed_in() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CLAUDE_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
        .expect("credential");
    assert!(inspect(AccountToolKind::ClaudeCode, &root, &profile).expect("status"));
}

#[test]
fn non_json_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), CREDENTIAL_BYTES).expect("credential");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
}

#[test]
fn json_array_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CLAUDE_CREDENTIAL_FILE), b"[]").expect("credential");
    assert!(inspect(AccountToolKind::ClaudeCode, &root, &profile).is_err());
}

#[test]
fn oversized_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), vec![b' '; OVERSIZED_CREDENTIAL_BYTES])
        .expect("credential");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
}

#[test]
fn missing_credential_is_signed_out() {
    let (_temporary, root, profile) = profile();
    assert!(!inspect(AccountToolKind::Codex, &root, &profile).expect("status"));
    assert!(!inspect(AccountToolKind::ClaudeCode, &root, &profile).expect("status"));
}

#[test]
fn empty_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), b"").expect("credential");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
}

#[test]
fn symlinked_profile_is_unavailable() {
    let (_temporary, root, profile) = profile();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&profile, &alias).expect("alias");
    assert!(inspect(AccountToolKind::Codex, &root, &alias).is_err());
}

#[test]
fn symlinked_profile_ancestor_is_unavailable() {
    let (_temporary, root, profile) = profile();
    let child = profile.join("child");
    std::fs::create_dir(&child).expect("child");
    std::fs::write(child.join(CODEX_CREDENTIAL_FILE), CREDENTIAL_BYTES).expect("credential");
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&profile, &alias).expect("alias");
    assert!(inspect(AccountToolKind::Codex, &alias, &alias.join("child")).is_err());
}

#[test]
fn symlinked_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    let outside = root.join("outside");
    std::fs::write(&outside, CREDENTIAL_BYTES).expect("outside");
    std::os::unix::fs::symlink(&outside, profile.join(CODEX_CREDENTIAL_FILE))
        .expect("credential link");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
}

#[test]
fn directory_named_like_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::create_dir(profile.join(CODEX_CREDENTIAL_FILE)).expect("credential directory");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
}

#[test]
fn noncanonical_profile_is_unavailable() {
    let (_temporary, root, profile) = profile();
    let middle = root.join("middle");
    std::fs::create_dir(&middle).expect("middle");
    let noncanonical_root = middle.join("..");
    assert!(
        inspect(AccountToolKind::Codex, &noncanonical_root, &noncanonical_root.join("account"))
            .is_err()
    );
    assert!(inspect(AccountToolKind::Codex, &root, &profile.join("child")).is_err());
}

fn profile_entries(profile: &Path) -> Vec<String> {
    let mut entries = std::fs::read_dir(profile)
        .expect("profile entries")
        .map(|entry| entry.expect("entry").file_name().into_string().expect("utf-8 name"))
        .collect::<Vec<_>>();
    entries.sort();
    entries
}

fn publish(
    root: &Path,
    profile: &Path,
    before_publish: impl FnOnce(),
    after_publish: impl FnOnce(),
) -> shared_errors::Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        root,
        profile,
        ORIGINAL_SESSION,
        REFRESHED_SESSION,
        before_publish,
        after_publish,
    )
}

fn refresh(
    root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
) -> shared_errors::Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        root,
        profile,
        expected,
        bytes,
        || {},
        || {},
    )
}

fn original_profile() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let (temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    (temporary, root, profile, path)
}

fn published_profile() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let (temporary, root, profile, path) = original_profile();
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    (temporary, root, profile, path)
}

fn entries_with_prefix(profile: &Path, prefix: &str) -> Vec<String> {
    profile_entries(profile).into_iter().filter(|name| name.starts_with(prefix)).collect()
}

fn temporary_credentials(profile: &Path) -> Vec<String> {
    entries_with_prefix(profile, TEMPORARY_CREDENTIAL_PREFIX)
}

fn quarantines(profile: &Path) -> Vec<String> {
    entries_with_prefix(profile, QUARANTINE_DIRECTORY_PREFIX)
}

fn unreadable_metadata(_: &std::fs::File) -> std::io::Result<std::fs::Metadata> {
    Err(std::io::ErrorKind::PermissionDenied.into())
}

fn effective(root: &Path, profile: &Path) -> Vec<u8> {
    read_selected_cli_credential(AccountToolKind::Codex, root, profile).expect("effective")
}

fn append_concurrent_bytes(path: &Path) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).expect("credential");
    file.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
    file.sync_all().expect("concurrent sync");
}

#[test]
fn uncontended_refresh_is_published_without_changing_vendor_file() {
    let (_temporary, root, profile, path) = original_profile();
    let outcome = publish(&root, &profile, || {}, || {});
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
    assert_eq!(
        std::fs::metadata(profile.join(MANAGED_CREDENTIAL_FILE))
            .expect("managed credential")
            .permissions()
            .mode()
            & 0o777,
        PRIVATE_CREDENTIAL_MODE
    );
    assert_eq!(
        profile_entries(&profile),
        vec![
            MANAGED_CREDENTIAL_FILE.to_owned(),
            MANAGED_CREDENTIAL_LOCK_FILE.to_owned(),
            CODEX_CREDENTIAL_FILE.to_owned(),
        ]
    );
}

#[test]
fn first_managed_publish_does_not_replace_a_competing_refresh() {
    let (_temporary, root, profile, path) = original_profile();
    let outcome = publish(
        &root,
        &profile,
        || {
            let competing = refresh(&root, &profile, ORIGINAL_SESSION, COMPETING_REFRESH);
            assert_eq!(competing.expect("competing publication"), CredentialPublication::Published);
        },
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
    assert_eq!(
        profile_entries(&profile),
        vec![
            MANAGED_CREDENTIAL_FILE.to_owned(),
            MANAGED_CREDENTIAL_LOCK_FILE.to_owned(),
            CODEX_CREDENTIAL_FILE.to_owned(),
        ]
    );
}

#[test]
fn existing_managed_refresh_is_published_without_changing_vendor_file() {
    let (_temporary, root, profile, path) = published_profile();
    let outcome = refresh(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH);
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn existing_managed_publish_restores_a_competing_refresh() {
    let (_temporary, root, profile, path) = published_profile();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            let competing = refresh(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH);
            assert_eq!(competing.expect("competing publication"), CredentialPublication::Published);
        },
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
    assert_eq!(
        profile_entries(&profile),
        vec![
            MANAGED_CREDENTIAL_FILE.to_owned(),
            MANAGED_CREDENTIAL_LOCK_FILE.to_owned(),
            CODEX_CREDENTIAL_FILE.to_owned(),
        ]
    );
}

#[test]
fn competing_managed_refresh_waits_for_active_publication() {
    let (_temporary, root, profile, path) = published_profile();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let root_ref = &root;
        let profile_ref = &profile;
        let first = scope.spawn(move || {
            replace_selected_cli_credential_with_interleaving_for_test(
                AccountToolKind::Codex,
                root_ref,
                profile_ref,
                REFRESHED_SESSION,
                LATER_REFRESH,
                || {},
                || {
                    entered_tx.send(()).expect("publication signal");
                    release_rx.recv().expect("publication release");
                },
            )
        });
        entered_rx.recv().expect("first publication entered");
        let second = scope.spawn(|| {
            let result = replace_selected_cli_credential_with_interleaving_for_test(
                AccountToolKind::Codex,
                &root,
                &profile,
                LATER_REFRESH,
                COMPETING_REFRESH,
                || ready_tx.send(()).expect("competing publication signal"),
                || {},
            );
            done_tx.send(()).expect("competing publication completion");
            result
        });
        ready_rx.recv().expect("competing publication entered");
        let completed_early = done_rx.recv_timeout(PUBLICATION_WAIT).is_ok();
        release_tx.send(()).expect("release first publication");
        assert_eq!(
            first.join().expect("first publication thread").expect("first publication"),
            CredentialPublication::Published
        );
        assert_eq!(
            second.join().expect("competing publication thread").expect("competing publication"),
            CredentialPublication::Published
        );
        assert!(!completed_early);
    });
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn in_place_login_after_last_comparison_keeps_vendor_file() {
    let (_temporary, root, profile, path) = original_profile();
    let outcome = publish(
        &root,
        &profile,
        || std::fs::write(&path, HOST_LOGIN).expect("concurrent login"),
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), HOST_LOGIN);
}

#[test]
fn renamed_login_after_last_comparison_keeps_vendor_file() {
    let (_temporary, root, profile, path) = original_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let outcome = publish(
        &root,
        &profile,
        || {
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, &path).expect("concurrent login");
        },
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), HOST_LOGIN);
}

#[test]
fn host_rename_after_publication_is_not_reported_as_published() {
    let (_temporary, root, profile, path) = original_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let outcome = publish(
        &root,
        &profile,
        || {},
        || {
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, &path).expect("concurrent login");
        },
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), HOST_LOGIN);
}

#[test]
fn login_through_preopened_vendor_descriptor_after_publish_is_not_lost() {
    let (_temporary, root, profile, path) = original_profile();
    let mut host = std::fs::OpenOptions::new().write(true).open(&path).expect("host descriptor");
    let outcome = publish(&root, &profile, || {}, || {});
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    host.set_len(0).expect("truncate through host descriptor");
    host.seek(SeekFrom::Start(0)).expect("reset host descriptor");
    host.write_all(LATER_HOST_LOGIN).expect("host login through descriptor");
    host.sync_all().expect("host login sync");
    assert_eq!(std::fs::read(&path).expect("vendor credential"), LATER_HOST_LOGIN);
    assert_eq!(effective(&root, &profile), LATER_HOST_LOGIN);
}

#[test]
fn removed_credential_before_publish_is_not_recreated() {
    let (_temporary, root, profile, path) = original_profile();
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
    let outcome =
        publish(&root, &profile, || std::fs::remove_file(&path).expect("concurrent logout"), || {});
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(
        profile_entries(&profile),
        vec![MANAGED_CREDENTIAL_FILE.to_owned(), MANAGED_CREDENTIAL_LOCK_FILE.to_owned()]
    );
}

#[test]
fn concurrent_writes_preserved_publication_leaves_no_temporary_credential() {
    let (_temporary, root, profile, _path) = published_profile();
    let mut displaced_bytes =
        std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("displaced credential");
    displaced_bytes.extend_from_slice(CONCURRENT_MANAGED_APPEND_BYTES);
    let mut pending_population = 0;
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            let pending = temporary_credentials(&profile);
            pending_population = pending.len();
            assert_eq!(pending_population, 1);
            let mut displaced = std::fs::OpenOptions::new()
                .append(true)
                .open(profile.join(&pending[0]))
                .expect("displaced managed credential");
            displaced.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
            displaced.sync_all().expect("concurrent sync");
        },
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert!(pending_population >= 1);
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(
        std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("managed"),
        displaced_bytes
    );
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
}

#[test]
fn failed_reverse_exchange_retires_displaced_credential() {
    for changed_displaced in [false, true] {
        let (_temporary, root, profile, _path) = published_profile();
        let mut pending_population = 0;
        let outcome = replace_selected_cli_credential_with_exchange_interleaving_for_test(
            AccountToolKind::Codex,
            &root,
            &profile,
            REFRESHED_SESSION,
            LATER_REFRESH,
            || {
                let pending = temporary_credentials(&profile);
                pending_population = pending.len();
                assert_eq!(pending_population, 1);
                if changed_displaced {
                    append_concurrent_bytes(&profile.join(&pending[0]));
                }
                std::fs::remove_file(profile.join(MANAGED_CREDENTIAL_FILE))
                    .expect("remove published record");
            },
        );
        assert!(pending_population >= 1);
        assert!(matches!(outcome, Err(Error::AgentRun { .. })));
        assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
        assert_eq!(quarantines(&profile), Vec::<String>::new());
        assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
    }
}

#[test]
fn missing_quarantine_retires_displaced_credential() {
    let (_temporary, root, profile, _path) = published_profile();
    let mut pending_population = 0;
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            pending_population = temporary_credentials(&profile).len();
            assert_eq!(pending_population, 1);
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            std::fs::remove_dir(profile.join(&quarantine[0])).expect("remove quarantine");
        },
    );
    assert!(pending_population >= 1);
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn missing_quarantine_preserves_replaced_displaced_path() {
    let (_temporary, root, profile, _path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace displaced file");
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            std::fs::remove_dir(profile.join(&quarantine[0])).expect("remove quarantine");
        },
    );
    assert_eq!(replaced.len(), 1);
    let path = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            path: ref surviving,
            cause: CredentialSettlementCause::Replaced,
        }) if *surviving == path
    ));
    assert_eq!(std::fs::read(&path).expect("host login"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn missing_quarantine_removes_changed_displaced_credential_with_typed_error() {
    let (_temporary, root, profile, path) = published_profile();
    let mut pending_population = 0;
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            let pending = temporary_credentials(&profile);
            pending_population = pending.len();
            assert_eq!(pending_population, 1);
            append_concurrent_bytes(&profile.join(&pending[0]));
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            std::fs::remove_dir(profile.join(&quarantine[0])).expect("remove quarantine");
        },
    );
    assert!(pending_population >= 1);
    assert!(matches!(outcome, Err(Error::AgentRun { .. })));
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
    assert_eq!(std::fs::read(path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn unmoved_owned_temporary_is_removed_after_competing_refresh() {
    for occupied_quarantine in [false, true] {
        for unreadable_pending in [false, true] {
            let (_temporary, root, profile, path) = published_profile();
            let mut pending_population = 0;
            let mut occupied = None;
            let outcome = replace_selected_cli_credential_with_interleaving_for_test(
                AccountToolKind::Codex,
                &root,
                &profile,
                REFRESHED_SESSION,
                LATER_REFRESH,
                || {
                    let pending = temporary_credentials(&profile);
                    pending_population = pending.len();
                    assert_eq!(pending_population, 1);
                    let pending = profile.join(&pending[0]);
                    if unreadable_pending {
                        std::fs::set_permissions(
                            &pending,
                            std::fs::Permissions::from_mode(UNREADABLE_CREDENTIAL_MODE),
                        )
                        .expect("unreadable pending credential");
                    } else {
                        append_concurrent_bytes(&pending);
                    }
                    assert_eq!(
                        refresh(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH)
                            .expect("competing publication"),
                        CredentialPublication::Published
                    );
                    let quarantine = quarantines(&profile);
                    assert_eq!(quarantine.len(), 1);
                    let quarantine = profile.join(&quarantine[0]);
                    if occupied_quarantine {
                        let obstruction = quarantine.join(QUARANTINED_CREDENTIAL_NAME);
                        std::fs::write(&obstruction, HOST_LOGIN).expect("occupy quarantine");
                        occupied = Some(obstruction);
                    } else {
                        std::fs::remove_dir(&quarantine).expect("remove quarantine");
                    }
                },
                || {},
            );
            assert!(pending_population >= 1);
            assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
            if let Some(occupied) = occupied {
                assert!(matches!(outcome, Err(Error::AgentRun { .. })));
                assert_eq!(std::fs::read(&occupied).expect("host login"), HOST_LOGIN);
                std::fs::remove_file(&occupied).expect("remove test obstruction");
                std::fs::remove_dir(occupied.parent().expect("quarantine"))
                    .expect("remove test quarantine");
            } else {
                assert_eq!(
                    outcome.expect("publication"),
                    CredentialPublication::ConcurrentWritesPreserved
                );
            }
            assert_eq!(quarantines(&profile), Vec::<String>::new());
            assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
            assert_eq!(std::fs::read(path).expect("vendor credential"), ORIGINAL_SESSION);
        }
    }
}

#[test]
fn unmoved_retirement_preserves_replaced_pending_inode() {
    let (_temporary, root, profile, path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace pending file");
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            std::fs::remove_dir(profile.join(&quarantine[0])).expect("remove quarantine");
        },
        || {},
    );
    assert_eq!(replaced.len(), 1);
    let surviving = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if *path == surviving
    ));
    assert_eq!(std::fs::read(surviving).expect("host login"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(std::fs::read(path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn occupied_quarantine_retires_displaced_credential() {
    let (_temporary, root, profile, _path) = published_profile();
    let mut pending_population = 0;
    let mut occupied = None;
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            pending_population = temporary_credentials(&profile).len();
            assert_eq!(pending_population, 1);
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            let path = profile.join(&quarantine[0]).join(QUARANTINED_CREDENTIAL_NAME);
            std::fs::write(&path, HOST_LOGIN).expect("occupy quarantine");
            occupied = Some(path);
        },
    );
    assert!(pending_population >= 1);
    assert!(matches!(outcome, Err(Error::AgentRun { .. })));
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    let occupied = occupied.expect("occupied path");
    assert_eq!(std::fs::read(&occupied).expect("host login"), HOST_LOGIN);
    std::fs::remove_file(&occupied).expect("remove test obstruction");
    std::fs::remove_dir(occupied.parent().expect("quarantine path"))
        .expect("remove test quarantine");
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn in_place_temporary_change_is_removed_after_competing_refresh() {
    let (_temporary, root, profile, _path) = published_profile();
    let mut changed = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            changed = temporary_credentials(&profile);
            assert_eq!(changed.len(), 1);
            std::fs::write(profile.join(&changed[0]), HOST_LOGIN).expect("in-place change");
            assert_eq!(
                refresh(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH)
                    .expect("competing publication"),
                CredentialPublication::Published
            );
        },
        || {},
    );
    assert_eq!(changed.len(), 1);
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert!(!profile.join(&changed[0]).exists());
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn in_place_pending_change_is_removed_not_published() {
    let (_temporary, root, profile, _path) = original_profile();
    let mut pending_population = 0;
    let mut changed = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        ORIGINAL_SESSION,
        LATER_REFRESH,
        || {
            changed = temporary_credentials(&profile);
            pending_population = changed.len();
            assert_eq!(pending_population, 1);
            std::fs::write(profile.join(&changed[0]), HOST_LOGIN).expect("in-place change");
        },
        || {},
    );
    assert!(matches!(outcome, Err(Error::AgentRun { .. })));
    assert_eq!(pending_population, 1);
    assert!(!profile.join(&changed[0]).exists());
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
}

#[test]
fn unmoved_retirement_keeps_a_path_replaced_after_verification() {
    let (_temporary, root, profile, _path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let replaced = RefCell::new(Vec::new());
    let outcome = replace_selected_cli_credential_with_removal_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            let quarantine = quarantines(&profile);
            assert_eq!(quarantine.len(), 1);
            std::fs::remove_dir(profile.join(&quarantine[0])).expect("remove quarantine");
        },
        || {
            let pending = temporary_credentials(&profile);
            assert_eq!(pending.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&pending[0])).expect("replace verified path");
            replaced.borrow_mut().extend(pending);
        },
    );
    let replaced = replaced.into_inner();
    assert_eq!(replaced.len(), 1);
    let path = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            path: ref surviving,
            cause: CredentialSettlementCause::Replaced,
        }) if *surviving == path
    ));
    assert_eq!(std::fs::read(&path).expect("host login"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn replaced_pending_path_is_not_published_over_existing_managed_credential() {
    let (_temporary, root, profile, _path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace pending file");
        },
        || {},
    );
    assert_eq!(replaced.len(), 1);
    let restored = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if *path == restored
    ));
    assert_eq!(std::fs::read(&restored).expect("host login"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
}

#[test]
fn replaced_pending_path_is_not_published_without_existing_managed_credential() {
    let (_temporary, root, profile, _path) = original_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        ORIGINAL_SESSION,
        LATER_REFRESH,
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace pending file");
        },
        || {},
    );
    assert_eq!(replaced.len(), 1);
    let restored = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if *path == restored
    ));
    assert_eq!(std::fs::read(&restored).expect("host login"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
}

#[test]
fn unreadable_created_metadata_removes_the_temporary_file() {
    for changed_displaced in [false, true] {
        let (_temporary, root, profile, _path) = published_profile();
        let mut pending_population = 0;
        let outcome = replace_selected_cli_credential_with_created_metadata_for_test(
            AccountToolKind::Codex,
            &root,
            &profile,
            REFRESHED_SESSION,
            LATER_REFRESH,
            unreadable_metadata,
            || {
                let pending = temporary_credentials(&profile);
                pending_population = pending.len();
                assert_eq!(pending_population, 1);
                if changed_displaced {
                    std::fs::write(profile.join(&pending[0]), HOST_LOGIN).expect("in-place change");
                }
            },
        );
        assert!(matches!(outcome, Err(Error::AgentRun { .. })));
        assert!(pending_population >= 1);
        assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
        assert_eq!(quarantines(&profile), Vec::<String>::new());
        assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    }
}

#[test]
fn unreadable_created_metadata_preserves_replaced_temporary_file() {
    let (_temporary, root, profile, path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_created_metadata_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        unreadable_metadata,
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, b"").expect("empty host login file");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace pending file");
        },
    );
    assert_eq!(replaced.len(), 1);
    let surviving = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if *path == surviving
    ));
    assert_eq!(std::fs::read(surviving).expect("empty host login file"), Vec::<u8>::new());
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(std::fs::read(path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn replaced_temporary_credential_is_restored_not_deleted() {
    let (_temporary, root, profile, _path) = published_profile();
    let staged = profile.join(STAGED_LOGIN_FILE);
    let mut replaced = Vec::new();
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            replaced = temporary_credentials(&profile);
            assert_eq!(replaced.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&replaced[0])).expect("replace pending file");
            assert_eq!(
                refresh(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH)
                    .expect("competing publication"),
                CredentialPublication::Published
            );
        },
        || {},
    );
    assert_eq!(replaced.len(), 1);
    let restored = profile.join(&replaced[0]);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if *path == restored
    ));
    assert_eq!(std::fs::read(&restored).expect("restored file"), HOST_LOGIN);
    assert_eq!(temporary_credentials(&profile), replaced);
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn unverifiable_displacement_rolls_back_the_publication() {
    let (_temporary, root, profile, _path) = published_profile();
    let displaced =
        std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("managed credential");
    let mut pending_population = 0;
    let outcome = replace_selected_cli_credential_with_settlement_metadata_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        unreadable_metadata,
        || {
            pending_population = temporary_credentials(&profile).len();
            assert_eq!(pending_population, 1);
            assert_eq!(quarantines(&profile).len(), 1);
        },
    );
    let restored = profile.join(MANAGED_CREDENTIAL_FILE);
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Unverifiable,
        }) if *path == restored
    ));
    assert_eq!(std::fs::read(&restored).expect("restored file"), displaced);
    assert!(pending_population >= 1);
    assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
    assert_eq!(quarantines(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
}

#[test]
fn changed_published_record_removes_displaced_file_with_a_typed_error() {
    for changed_displaced in [false, true] {
        let (_temporary, root, profile, _path) = published_profile();
        let mut pending_population = 0;
        let outcome = replace_selected_cli_credential_with_settlement_metadata_for_test(
            AccountToolKind::Codex,
            &root,
            &profile,
            REFRESHED_SESSION,
            LATER_REFRESH,
            unreadable_metadata,
            || {
                let pending = temporary_credentials(&profile);
                pending_population = pending.len();
                assert_eq!(pending_population, 1);
                assert_eq!(quarantines(&profile).len(), 1);
                if changed_displaced {
                    append_concurrent_bytes(&profile.join(&pending[0]));
                }
                let mut published = std::fs::OpenOptions::new()
                    .append(true)
                    .open(profile.join(MANAGED_CREDENTIAL_FILE))
                    .expect("published credential");
                published
                    .write_all(CONCURRENT_MANAGED_APPEND_BYTES)
                    .expect("changed published credential");
                published.sync_all().expect("sync changed credential");
            },
        );
        let managed = profile.join(MANAGED_CREDENTIAL_FILE);
        assert!(matches!(
            outcome,
            Err(Error::CredentialPublicationPreserved {
                ref path,
                cause: CredentialSettlementCause::Replaced,
            }) if *path == managed
        ));
        assert!(pending_population >= 1);
        assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
        assert_eq!(quarantines(&profile), Vec::<String>::new());
        assert_eq!(effective(&root, &profile), LATER_REFRESH);
    }
}

#[test]
fn unreadable_published_record_removes_displaced_file_with_a_typed_error() {
    for changed_displaced in [false, true] {
        let (_temporary, root, profile, _path) = published_profile();
        let managed = profile.join(MANAGED_CREDENTIAL_FILE);
        let mut pending_population = 0;
        let outcome = replace_selected_cli_credential_with_settlement_metadata_for_test(
            AccountToolKind::Codex,
            &root,
            &profile,
            REFRESHED_SESSION,
            LATER_REFRESH,
            unreadable_metadata,
            || {
                let pending = temporary_credentials(&profile);
                pending_population = pending.len();
                assert_eq!(pending_population, 1);
                assert_eq!(quarantines(&profile).len(), 1);
                if changed_displaced {
                    append_concurrent_bytes(&profile.join(&pending[0]));
                }
                std::fs::set_permissions(
                    &managed,
                    std::fs::Permissions::from_mode(UNREADABLE_CREDENTIAL_MODE),
                )
                .expect("unreadable published credential");
            },
        );
        assert!(matches!(
            outcome,
            Err(Error::CredentialPublicationPreserved {
                ref path,
                cause: CredentialSettlementCause::Unverifiable,
            }) if *path == managed
        ));
        assert!(pending_population >= 1);
        assert_eq!(temporary_credentials(&profile), Vec::<String>::new());
        assert_eq!(quarantines(&profile), Vec::<String>::new());
        assert_eq!(
            std::fs::metadata(&managed).expect("published metadata").permissions().mode() & 0o777,
            UNREADABLE_CREDENTIAL_MODE
        );
    }
}
