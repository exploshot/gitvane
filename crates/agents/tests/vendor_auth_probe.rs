use agents::{
    CredentialPublication, CredentialPublicationHooks, read_selected_cli_credential,
    replace_selected_cli_credential_with_cleanup_for_test,
    replace_selected_cli_credential_with_interleaving_for_test, vendor_auth_probe,
};
use shared_types::account_registry::AccountToolKind;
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
const OVERSIZED_MANAGED_CREDENTIAL_BYTES: u64 = 4 * 1_048_576 + 1_025;
const ORIGINAL_SESSION: &[u8] = br#"{"session":"original"}"#;
const REFRESHED_SESSION: &[u8] = br#"{"session":"refreshed"}"#;
const COMPETING_REFRESH: &[u8] = br#"{"session":"competing-refresh"}"#;
const LATER_REFRESH: &[u8] = br#"{"session":"later-refresh"}"#;
const HOST_LOGIN: &[u8] = br#"{"session":"host-login"}"#;
const LATER_HOST_LOGIN: &[u8] = br#"{"session":"later-host-login"}"#;
const STAGED_LOGIN_FILE: &str = "auth.json.login";
const MANAGED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const MANAGED_CREDENTIAL_LOCK_FILE: &str = ".gitvane-auth.lock";
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const ALTERED_CREDENTIAL_MODE: u32 = 0o400;
const PUBLICATION_WAIT: Duration = Duration::from_millis(500);
const SETTLEMENT_DIRECTORY_PREFIX: &str = ".credential-settlement-";
const TEMPORARY_CREDENTIAL_PREFIX: &str = ".credential-";
const SETTLED_CREDENTIAL_PREFIX: &str = ".settled-";
const RESCUE_CREDENTIAL_PREFIX: &str = ".rescue-";
const PRESERVED_LOGIN_PREFIX: &str = ".host-login-";
const SETTLEMENT_INSPECTION_MODE: u32 = 0o700;
const PRIVATE_SETTLEMENT_MODE: u32 = 0o300;
const BLOCKED_WRITE_MODE: u32 = 0o500;
const PERMISSION_BITS: u32 = 0o777;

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

fn settlement_entries(profile: &Path) -> Vec<String> {
    profile_entries(profile)
        .into_iter()
        .filter(|entry| entry.starts_with(SETTLEMENT_DIRECTORY_PREFIX))
        .collect()
}

fn preserved_entries(profile: &Path) -> Vec<String> {
    profile_entries(profile)
        .into_iter()
        .filter(|entry| entry.starts_with(PRESERVED_LOGIN_PREFIX))
        .collect()
}

fn temporary_entries(profile: &Path) -> Vec<PathBuf> {
    settlement_members(profile, TEMPORARY_CREDENTIAL_PREFIX)
}

fn settled_entries(profile: &Path) -> Vec<PathBuf> {
    settlement_members(profile, SETTLED_CREDENTIAL_PREFIX)
}

fn settlement_members(profile: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    for settlement in settlement_entries(profile) {
        let directory = profile.join(&settlement);
        let permissions = std::fs::metadata(&directory).expect("settlement metadata").permissions();
        std::fs::set_permissions(
            &directory,
            std::fs::Permissions::from_mode(SETTLEMENT_INSPECTION_MODE),
        )
        .expect("inspect settlement");
        for entry in profile_entries(&directory) {
            if entry.starts_with(prefix) {
                entries.push(PathBuf::from(&settlement).join(entry));
            }
        }
        std::fs::set_permissions(&directory, permissions).expect("restore settlement");
    }
    entries
}

fn publish_with_cleanup(
    root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_cleanup: impl FnOnce(),
) -> shared_errors::Result<CredentialPublication> {
    replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        root,
        profile,
        expected,
        bytes,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {},
            before_cleanup,
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    )
}

fn publish_with_unlink(
    root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_unlink: impl FnOnce(),
) -> shared_errors::Result<CredentialPublication> {
    replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        root,
        profile,
        expected,
        bytes,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {},
            before_cleanup: || {},
            before_settlement: |_: &Path| {},
            before_unlink,
            after_unlink: || {},
        },
    )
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

fn effective(root: &Path, profile: &Path) -> Vec<u8> {
    read_selected_cli_credential(AccountToolKind::Codex, root, profile).expect("effective")
}

#[test]
fn uncontended_refresh_is_published_without_changing_vendor_file() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    let host_descriptor = std::cell::RefCell::new(None::<std::fs::File>);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish(
        &root,
        &profile,
        || {
            let pending = temporary_entries(&profile);
            assert_eq!(pending.len(), 1);
            let host = std::fs::OpenOptions::new()
                .write(true)
                .open(profile.join(&pending[0]))
                .expect("host descriptor");
            *host_descriptor.borrow_mut() = Some(host);
            let competing = replace_selected_cli_credential_with_interleaving_for_test(
                AccountToolKind::Codex,
                &root,
                &profile,
                ORIGINAL_SESSION,
                COMPETING_REFRESH,
                || {},
                || {},
            );
            assert_eq!(competing.expect("competing publication"), CredentialPublication::Published);
            let mut host = host_descriptor.borrow_mut();
            let host = host.as_mut().expect("host descriptor");
            host.set_len(0).expect("truncate retained credential");
            host.seek(SeekFrom::Start(0)).expect("reset host descriptor");
            host.write_all(HOST_LOGIN).expect("host login through descriptor");
            host.sync_all().expect("host login sync");
        },
        || {},
    );
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
    let preserved = preserved_entries(&profile);
    assert_eq!(preserved.len(), 1);
    assert_eq!(retained, profile.join(&preserved[0]));
    assert_eq!(std::fs::read(profile.join(&preserved[0])).expect("preserved login"), HOST_LOGIN);
    assert_eq!(
        profile_entries(&profile),
        vec![
            MANAGED_CREDENTIAL_FILE.to_owned(),
            MANAGED_CREDENTIAL_LOCK_FILE.to_owned(),
            preserved[0].clone(),
            CODEX_CREDENTIAL_FILE.to_owned(),
        ]
    );
}

#[test]
fn existing_managed_refresh_is_published_without_changing_vendor_file() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        COMPETING_REFRESH,
        || {},
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn existing_managed_publish_restores_a_competing_refresh() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    let staged_count = std::cell::Cell::new(0);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {
            staged_count.set(temporary_entries(&profile).len());
            assert!(staged_count.get() >= 1);
            let competing = replace_selected_cli_credential_with_interleaving_for_test(
                AccountToolKind::Codex,
                &root,
                &profile,
                REFRESHED_SESSION,
                COMPETING_REFRESH,
                || {},
                || {},
            );
            assert_eq!(competing.expect("competing publication"), CredentialPublication::Published);
        },
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert!(staged_count.get() >= 1);
    assert_eq!(temporary_entries(&profile).len(), 0);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
    let preserved = preserved_entries(&profile);
    assert_eq!(preserved.len(), 0);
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    let staged = profile.join(STAGED_LOGIN_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    let staged = profile.join(STAGED_LOGIN_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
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
fn repeated_managed_publication_removes_private_temporary_files() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let staged_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let settlements = settlement_entries(&profile);
            assert_eq!(settlements.len(), 1);
            let mode = std::fs::metadata(profile.join(&settlements[0]))
                .expect("settlement metadata")
                .permissions()
                .mode();
            assert_eq!(mode & PERMISSION_BITS, PRIVATE_SETTLEMENT_MODE);
            staged_count.set(temporary_entries(&profile).len());
            assert_eq!(staged_count.get(), 1);
        });
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert!(staged_count.get() >= 1);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), ORIGINAL_SESSION);
    assert!(settlement_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
    assert_eq!(preserved_entries(&profile).len(), 0);
    assert_eq!(profile_entries(&profile).len(), 3);
}

#[test]
fn host_login_during_managed_cleanup_survives() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let staged_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            staged_count.set(temporary_entries(&profile).len());
            assert!(staged_count.get() >= 1);
            std::fs::write(&vendor, HOST_LOGIN).expect("concurrent host login");
        });
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert!(staged_count.get() >= 1);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), HOST_LOGIN);
    assert_eq!(preserved_entries(&profile).len(), 0);
    assert_eq!(profile_entries(&profile).len(), 3);
    assert!(settlement_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
}

#[test]
fn replaced_displaced_credential_is_preserved_without_temporary_file() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let pending = temporary_entries(&profile);
            assert_eq!(pending.len(), 1);
            let staged = profile.join(STAGED_LOGIN_FILE);
            std::fs::write(&staged, HOST_LOGIN).expect("staged host login");
            std::fs::rename(&staged, profile.join(&pending[0]))
                .expect("replace displaced credential");
        });
    let preserved = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert_eq!(std::fs::read(&preserved).expect("preserved login"), HOST_LOGIN);
    assert!(
        preserved
            .file_name()
            .expect("preserved name")
            .to_str()
            .expect("utf-8 name")
            .starts_with(PRESERVED_LOGIN_PREFIX)
    );
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), ORIGINAL_SESSION);
    assert!(settlement_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
    assert_eq!(profile_entries(&profile).len(), 4);
}

#[test]
fn host_write_through_preopened_displaced_descriptor_survives_cleanup() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let mut host = std::fs::OpenOptions::new()
        .write(true)
        .open(profile.join(MANAGED_CREDENTIAL_FILE))
        .expect("host descriptor");
    let staged_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            staged_count.set(temporary_entries(&profile).len());
            host.set_len(0).expect("truncate displaced credential");
            host.seek(SeekFrom::Start(0)).expect("reset host descriptor");
            host.write_all(HOST_LOGIN).expect("host login through descriptor");
            host.sync_all().expect("host login sync");
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    let preserved = preserved_entries(&profile);
    assert_eq!(preserved.len(), 1);
    assert_eq!(retained, profile.join(&preserved[0]));
    assert_eq!(std::fs::read(profile.join(&preserved[0])).expect("preserved login"), HOST_LOGIN);
    assert!(staged_count.get() >= 1);
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn host_write_between_cleanup_verification_and_unlink_is_preserved() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let mut host = std::fs::OpenOptions::new()
        .write(true)
        .open(profile.join(MANAGED_CREDENTIAL_FILE))
        .expect("host descriptor");
    let settled_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_unlink(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            settled_count.set(settled_entries(&profile).len());
            host.set_len(0).expect("truncate displaced credential");
            host.seek(SeekFrom::Start(0)).expect("reset host descriptor");
            host.write_all(HOST_LOGIN).expect("host login through descriptor");
            host.sync_all().expect("host login sync");
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(settled_count.get() >= 1);
    let preserved = preserved_entries(&profile);
    assert_eq!(preserved.len(), 1);
    assert_eq!(retained, profile.join(&preserved[0]));
    assert_eq!(std::fs::read(&retained).expect("preserved login"), HOST_LOGIN);
    assert!(settled_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn host_replacement_between_cleanup_verification_and_unlink_is_preserved() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let settled_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_unlink(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let settled = settled_entries(&profile);
            settled_count.set(settled.len());
            assert_eq!(settled_count.get(), 1);
            let staged = profile.join(STAGED_LOGIN_FILE);
            std::fs::write(&staged, HOST_LOGIN).expect("staged login");
            std::fs::rename(&staged, profile.join(&settled[0])).expect("replace settled path");
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(settled_count.get() >= 1);
    assert_eq!(std::fs::read(&retained).expect("preserved login"), HOST_LOGIN);
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
}

#[test]
fn oversized_host_write_before_cleanup_removal_is_preserved() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let host = std::fs::OpenOptions::new()
        .write(true)
        .open(profile.join(MANAGED_CREDENTIAL_FILE))
        .expect("host descriptor");
    let settled_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_unlink(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            settled_count.set(settled_entries(&profile).len());
            assert_eq!(settled_count.get(), 1);
            host.set_len(OVERSIZED_MANAGED_CREDENTIAL_BYTES).expect("oversized host write");
            host.sync_all().expect("host sync");
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(settled_count.get() >= 1);
    assert_eq!(
        std::fs::metadata(&retained).expect("preserved login").len(),
        OVERSIZED_MANAGED_CREDENTIAL_BYTES
    );
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
}

#[test]
fn failed_write_with_settlement_collision_reconciles_temporary_name() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    let staged_count = std::cell::Cell::new(0);
    let collision = std::cell::RefCell::new(None::<PathBuf>);
    let outcome = replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        ORIGINAL_SESSION,
        REFRESHED_SESSION,
        CredentialPublicationHooks {
            before_write: |path: &Path| {
                let staged = temporary_entries(&profile);
                staged_count.set(staged.len());
                assert_eq!(staged_count.get(), 1);
                std::fs::write(profile.join(&staged[0]), HOST_LOGIN).expect("host login");
                std::fs::write(path, LATER_HOST_LOGIN).expect("settlement collision");
                *collision.borrow_mut() = Some(path.to_path_buf());
                Err(std::io::Error::from(std::io::ErrorKind::Other))
            },
            before_publish: || {},
            after_publish: || {},
            before_cleanup: || {},
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    );
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(staged_count.get() >= 1);
    assert_eq!(std::fs::read(&retained).expect("preserved login"), HOST_LOGIN);
    assert_eq!(
        std::fs::read(collision.into_inner().expect("collision path")).expect("collision login"),
        LATER_HOST_LOGIN
    );
    assert!(temporary_entries(&profile).is_empty());
    assert_eq!(settlement_entries(&profile).len(), 1);
    assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
}

#[test]
fn failed_settlement_rename_reconciles_own_temporary_file() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let staged_count = std::cell::Cell::new(0);
    let collision = std::cell::RefCell::new(None::<PathBuf>);
    let outcome = replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        COMPETING_REFRESH,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {},
            before_cleanup: || {
                staged_count.set(temporary_entries(&profile).len());
                assert_eq!(staged_count.get(), 1);
            },
            before_settlement: |path: &Path| {
                std::fs::write(path, HOST_LOGIN).expect("settlement collision");
                *collision.borrow_mut() = Some(path.to_path_buf());
            },
            before_unlink: || {},
            after_unlink: || {},
        },
    );
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(staged_count.get() >= 1);
    assert_eq!(
        std::fs::read(collision.into_inner().expect("collision path")).expect("login"),
        HOST_LOGIN
    );
    assert_eq!(settlement_entries(&profile).len(), 1);
    assert!(temporary_entries(&profile).is_empty());
    assert!(retained.exists());
}

#[test]
fn oversized_host_write_after_first_unlink_keeps_full_inode() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let host = std::fs::OpenOptions::new()
        .write(true)
        .open(profile.join(MANAGED_CREDENTIAL_FILE))
        .expect("host descriptor");
    let backup_count = std::cell::Cell::new(0);
    let outcome = replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        COMPETING_REFRESH,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {},
            before_cleanup: || {},
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {
                backup_count.set(settlement_members(&profile, RESCUE_CREDENTIAL_PREFIX).len());
                assert_eq!(backup_count.get(), 1);
                host.set_len(OVERSIZED_MANAGED_CREDENTIAL_BYTES).expect("oversized host write");
                host.sync_all().expect("host sync");
            },
        },
    );
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(backup_count.get() >= 1);
    assert_eq!(
        std::fs::metadata(&retained).expect("preserved login").len(),
        OVERSIZED_MANAGED_CREDENTIAL_BYTES
    );
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
}

#[test]
fn host_link_added_between_cleanup_verification_and_unlink_survives() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let displaced = std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("displaced record");
    let host_link = profile.join(STAGED_LOGIN_FILE);
    let settled_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_unlink(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let settled = settled_entries(&profile);
            settled_count.set(settled.len());
            std::fs::hard_link(profile.join(&settled[0]), &host_link).expect("host link");
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert!(settled_count.get() >= 1);
    assert_eq!(std::fs::read(&host_link).expect("host link"), displaced);
    let preserved = preserved_entries(&profile);
    assert_eq!(preserved.len(), 1);
    assert_eq!(retained, profile.join(&preserved[0]));
    assert_eq!(std::fs::read(&retained).expect("preserved record"), displaced);
    assert!(settled_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn unchanged_displaced_record_is_unlinked_after_verification() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let settled_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_unlink(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            settled_count.set(settled_entries(&profile).len());
        });
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert!(settled_count.get() >= 1);
    assert!(settled_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(preserved_entries(&profile).len(), 0);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn failed_host_login_rename_reconciles_temporary_name() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let collision = std::cell::RefCell::new(None::<PathBuf>);
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let pending = temporary_entries(&profile);
            assert_eq!(pending.len(), 1);
            let name =
                pending[0].file_name().expect("temporary name").to_str().expect("utf-8 name");
            let suffix = name.strip_prefix(TEMPORARY_CREDENTIAL_PREFIX).expect("temporary suffix");
            let path = profile.join(format!("{PRESERVED_LOGIN_PREFIX}{suffix}"));
            std::fs::write(&path, LATER_HOST_LOGIN).expect("preservation collision");
            std::fs::write(profile.join(&pending[0]), HOST_LOGIN).expect("displaced host login");
            *collision.borrow_mut() = Some(path);
        });
    let retained = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert_eq!(std::fs::read(&retained).expect("retained login"), HOST_LOGIN);
    assert!(
        retained
            .file_name()
            .expect("retained name")
            .to_str()
            .expect("utf-8 name")
            .starts_with(SETTLED_CREDENTIAL_PREFIX)
    );
    assert_eq!(
        std::fs::read(collision.into_inner().expect("collision path")).expect("collision login"),
        LATER_HOST_LOGIN
    );
    assert!(temporary_entries(&profile).is_empty());
    assert_eq!(settlement_entries(&profile).len(), 1);
}

#[test]
fn post_exchange_concurrent_writes_preserved_removes_temporary_name() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let staged_count = std::cell::Cell::new(0);
    let outcome = replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        COMPETING_REFRESH,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {},
            after_publish: || {
                let mut managed = std::fs::OpenOptions::new()
                    .append(true)
                    .open(profile.join(MANAGED_CREDENTIAL_FILE))
                    .expect("published credential");
                managed.write_all(b"\n").expect("concurrent managed write");
                managed.sync_all().expect("concurrent managed sync");
            },
            before_cleanup: || {
                staged_count.set(temporary_entries(&profile).len());
                assert!(staged_count.get() >= 1);
            },
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert!(staged_count.get() >= 1);
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(preserved_entries(&profile).len(), 0);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
}

#[test]
fn private_cleanup_restores_directory_permissions_and_reconciles_credential() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(
        publish(&root, &profile, || {}, || {}).expect("first publication"),
        CredentialPublication::Published
    );
    let staged_count = std::cell::Cell::new(0);
    let outcome =
        publish_with_cleanup(&root, &profile, REFRESHED_SESSION, COMPETING_REFRESH, || {
            let settlements = settlement_entries(&profile);
            assert_eq!(settlements.len(), 1);
            let directory = profile.join(&settlements[0]);
            let pending = temporary_entries(&profile);
            assert_eq!(pending.len(), 1);
            staged_count.set(pending.len());
            std::fs::set_permissions(
                profile.join(&pending[0]),
                std::fs::Permissions::from_mode(ALTERED_CREDENTIAL_MODE),
            )
            .expect("change displaced credential mode");
            std::fs::set_permissions(
                &directory,
                std::fs::Permissions::from_mode(BLOCKED_WRITE_MODE),
            )
            .expect("block cleanup");
        });
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert!(staged_count.get() >= 1);
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), ORIGINAL_SESSION);
    assert!(temporary_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
    assert_eq!(preserved_entries(&profile).len(), 0);
}

#[test]
fn failed_settlement_creation_does_not_stage_a_credential() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(BLOCKED_WRITE_MODE))
        .expect("block settlement creation");
    let outcome = publish(&root, &profile, || {}, || {});
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(SETTLEMENT_INSPECTION_MODE))
        .expect("restore profile permissions");
    assert!(outcome.is_err());
    assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
}

#[test]
fn replaced_first_publication_temporary_file_is_preserved() {
    let (_temporary, root, profile) = profile();
    let vendor = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&vendor, ORIGINAL_SESSION).expect("original credential");
    let pending = std::cell::RefCell::new(None::<PathBuf>);
    let outcome = replace_selected_cli_credential_with_cleanup_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        ORIGINAL_SESSION,
        REFRESHED_SESSION,
        CredentialPublicationHooks {
            before_write: |_: &Path| Ok(()),
            before_publish: || {
                let entries = temporary_entries(&profile);
                assert_eq!(entries.len(), 1);
                *pending.borrow_mut() = Some(entries[0].clone());
            },
            after_publish: || {},
            before_cleanup: || {
                let relative = pending.borrow().clone().expect("pending path");
                assert!(!profile.join(&relative).exists());
                std::fs::write(profile.join(relative), HOST_LOGIN)
                    .expect("replace temporary credential");
            },
            before_settlement: |_: &Path| {},
            before_unlink: || {},
            after_unlink: || {},
        },
    );
    let preserved = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert_eq!(std::fs::read(&preserved).expect("preserved login"), HOST_LOGIN);
    assert!(
        preserved
            .file_name()
            .expect("preserved name")
            .to_str()
            .expect("utf-8 name")
            .starts_with(PRESERVED_LOGIN_PREFIX)
    );
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(std::fs::read(&vendor).expect("vendor credential"), ORIGINAL_SESSION);
    assert_eq!(profile_entries(&profile).len(), 4);
    assert!(settlement_entries(&profile).is_empty());
    assert!(temporary_entries(&profile).is_empty());
}
