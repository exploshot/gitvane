use agents::{
    CredentialPublication, CredentialPublicationHooks, read_selected_cli_credential,
    replace_selected_cli_credential_with_hooks_for_test,
    replace_selected_cli_credential_with_interleaving_for_test, vendor_auth_probe,
};
use shared_errors::{CredentialSettlementCause, Error};
use shared_types::account_registry::AccountToolKind;
use std::cell::Cell;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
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
const LEGACY_TEMPORARY_PREFIX: &str = ".credential-";
const STAGING_DIRECTORY_PREFIX: &str = ".gitvane-staging-";
const STAGED_CREDENTIAL_NAME: &str = "credential";
const PLANTED_SUFFIX: &str = "0123456789abcdef0123456789abcdef";
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const PRIVATE_STAGING_MODE: u32 = 0o700;
const PLANTED_LEFTOVER_POPULATION: usize = 2;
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

fn staging_directories(profile: &Path) -> Vec<String> {
    entries_with_prefix(profile, STAGING_DIRECTORY_PREFIX)
}

fn owned_temporaries(profile: &Path) -> Vec<String> {
    let mut owned = staging_directories(profile);
    owned.extend(entries_with_prefix(profile, LEGACY_TEMPORARY_PREFIX));
    owned
}

fn write_private(path: &Path, bytes: &[u8]) {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_CREDENTIAL_MODE)
        .open(path)
        .expect("private file");
    file.write_all(bytes).expect("private write");
    file.sync_all().expect("private sync");
}

fn replace_by_rename(profile: &Path, name: &str, bytes: &[u8]) -> u64 {
    let staged = profile.join(STAGED_LOGIN_FILE);
    write_private(&staged, bytes);
    std::fs::rename(&staged, profile.join(name)).expect("replacement");
    std::fs::metadata(profile.join(name)).expect("replacement metadata").ino()
}

fn base_entries() -> Vec<String> {
    vec![
        MANAGED_CREDENTIAL_FILE.to_owned(),
        MANAGED_CREDENTIAL_LOCK_FILE.to_owned(),
        CODEX_CREDENTIAL_FILE.to_owned(),
    ]
}

fn legacy_leftover(profile: &Path) -> PathBuf {
    profile.join(format!("{LEGACY_TEMPORARY_PREFIX}{PLANTED_SUFFIX}"))
}

fn staged_leftover(profile: &Path) -> PathBuf {
    let directory = profile.join(format!("{STAGING_DIRECTORY_PREFIX}{PLANTED_SUFFIX}"));
    std::fs::create_dir(&directory).expect("planted staging directory");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(PRIVATE_STAGING_MODE))
        .expect("planted staging mode");
    directory.join(STAGED_CREDENTIAL_NAME)
}

fn effective(root: &Path, profile: &Path) -> Vec<u8> {
    read_selected_cli_credential(AccountToolKind::Codex, root, profile).expect("effective")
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
    let managed = profile.join(MANAGED_CREDENTIAL_FILE);
    let mut displaced_bytes = std::fs::read(&managed).expect("displaced credential");
    displaced_bytes.extend_from_slice(CONCURRENT_MANAGED_APPEND_BYTES);
    let mut writer =
        std::fs::OpenOptions::new().append(true).open(&managed).expect("preopened writer");
    let mut staging_population = 0;
    let outcome = replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        || {},
        || {
            staging_population = staging_directories(&profile).len();
            writer.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
            writer.sync_all().expect("concurrent sync");
        },
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(staging_population, 1);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(profile_entries(&profile), base_entries());
    assert_eq!(std::fs::read(&managed).expect("managed"), displaced_bytes);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
}

#[test]
fn paths_replaced_before_removal_survive() {
    let (_temporary, root, profile, path) = published_profile();
    let managed = profile.join(MANAGED_CREDENTIAL_FILE);
    let record = std::fs::read(&managed).expect("managed record");
    let replaced = Cell::new(None);
    let staging_population = Cell::new(0);
    let outcome = replace_selected_cli_credential_with_hooks_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        CredentialPublicationHooks {
            before_publish: || {},
            before_exchange: || {},
            after_publish: || {},
            before_removal: || {
                if replaced.get().is_none() {
                    staging_population.set(staging_directories(&profile).len());
                    replaced.set(Some((
                        replace_by_rename(&profile, MANAGED_CREDENTIAL_FILE, &record),
                        replace_by_rename(&profile, CODEX_CREDENTIAL_FILE, LATER_HOST_LOGIN),
                    )));
                }
            },
        },
    );
    let (managed_inode, login_inode) = replaced.get().expect("replacement ran");
    assert_eq!(staging_population.get(), 1);
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(std::fs::metadata(&managed).expect("managed").ino(), managed_inode);
    assert_eq!(std::fs::read(&managed).expect("managed bytes"), record);
    assert_eq!(std::fs::metadata(&path).expect("login").ino(), login_inode);
    assert_eq!(std::fs::read(&path).expect("login bytes"), LATER_HOST_LOGIN);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(effective(&root, &profile), LATER_HOST_LOGIN);
}

#[derive(Clone, Copy, Debug)]
enum Interference {
    ManagedReplacedBeforeExchange,
    ManagedCreatedBeforeFirstPublish,
    ManagedRemovedBeforeExchange,
    PublishedRecordReplaced,
    HostLoginAfterPublish,
    DisplacedRemovedAfterPublish,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Moment {
    BeforeExchange,
    AfterPublish,
}

#[derive(Debug, PartialEq)]
enum Settled {
    Outcome(CredentialPublication),
    Unavailable,
    Preserved(CredentialSettlementCause),
    Other(String),
}

impl Interference {
    const ALL: [Self; 6] = [
        Self::ManagedReplacedBeforeExchange,
        Self::ManagedCreatedBeforeFirstPublish,
        Self::ManagedRemovedBeforeExchange,
        Self::PublishedRecordReplaced,
        Self::HostLoginAfterPublish,
        Self::DisplacedRemovedAfterPublish,
    ];

    fn moment(self) -> Moment {
        match self {
            Self::ManagedReplacedBeforeExchange
            | Self::ManagedCreatedBeforeFirstPublish
            | Self::ManagedRemovedBeforeExchange => Moment::BeforeExchange,
            Self::PublishedRecordReplaced
            | Self::HostLoginAfterPublish
            | Self::DisplacedRemovedAfterPublish => Moment::AfterPublish,
        }
    }

    fn expected(self) -> Settled {
        match self {
            Self::ManagedReplacedBeforeExchange
            | Self::ManagedCreatedBeforeFirstPublish
            | Self::PublishedRecordReplaced => {
                Settled::Outcome(CredentialPublication::ConcurrentWritesPreserved)
            }
            Self::ManagedRemovedBeforeExchange => Settled::Unavailable,
            Self::HostLoginAfterPublish => {
                Settled::Outcome(CredentialPublication::ConcurrentLoginRestored)
            }
            Self::DisplacedRemovedAfterPublish => {
                Settled::Preserved(CredentialSettlementCause::Unverifiable)
            }
        }
    }

    fn apply(self, profile: &Path) {
        let managed = profile.join(MANAGED_CREDENTIAL_FILE);
        match self {
            Self::ManagedReplacedBeforeExchange | Self::PublishedRecordReplaced => {
                let record = std::fs::read(&managed).expect("managed record");
                replace_by_rename(profile, MANAGED_CREDENTIAL_FILE, &record);
            }
            Self::ManagedCreatedBeforeFirstPublish => {
                replace_by_rename(profile, MANAGED_CREDENTIAL_FILE, HOST_LOGIN);
            }
            Self::ManagedRemovedBeforeExchange => {
                std::fs::remove_file(&managed).expect("remove managed record");
            }
            Self::HostLoginAfterPublish => {
                replace_by_rename(profile, CODEX_CREDENTIAL_FILE, HOST_LOGIN);
            }
            Self::DisplacedRemovedAfterPublish => {
                let staging = staging_directories(profile);
                assert_eq!(staging.len(), 1);
                std::fs::remove_file(profile.join(&staging[0]).join(STAGED_CREDENTIAL_NAME))
                    .expect("remove displaced record");
            }
        }
    }
}

fn settled(outcome: shared_errors::Result<CredentialPublication>) -> Settled {
    match outcome {
        Ok(publication) => Settled::Outcome(publication),
        Err(Error::AgentRun { .. }) => Settled::Unavailable,
        Err(Error::CredentialPublicationPreserved { cause, .. }) => Settled::Preserved(cause),
        Err(other) => Settled::Other(other.to_string()),
    }
}

fn interfere(kind: Interference, moment: Moment, profile: &Path, observed: &Cell<usize>) {
    if kind.moment() == moment {
        let staging = staging_directories(profile).len();
        assert_eq!(staging, 1);
        observed.set(observed.get() + staging);
        kind.apply(profile);
    }
}

#[test]
fn every_failure_kind_leaves_no_owned_temporary() {
    let observed = Cell::new(0);
    for kind in Interference::ALL {
        let (_temporary, root, profile, _path) = match kind {
            Interference::ManagedCreatedBeforeFirstPublish => original_profile(),
            _ => published_profile(),
        };
        let (expected, bytes) = match kind {
            Interference::ManagedCreatedBeforeFirstPublish => (ORIGINAL_SESSION, REFRESHED_SESSION),
            _ => (REFRESHED_SESSION, LATER_REFRESH),
        };
        let outcome = replace_selected_cli_credential_with_hooks_for_test(
            AccountToolKind::Codex,
            &root,
            &profile,
            expected,
            bytes,
            CredentialPublicationHooks {
                before_publish: || {},
                before_exchange: || interfere(kind, Moment::BeforeExchange, &profile, &observed),
                after_publish: || interfere(kind, Moment::AfterPublish, &profile, &observed),
                before_removal: || {},
            },
        );
        assert_eq!(settled(outcome), kind.expected(), "{kind:?}");
        assert_eq!(owned_temporaries(&profile), Vec::<String>::new(), "{kind:?}");
    }
    assert_eq!(observed.get(), Interference::ALL.len());
    assert!(observed.get() >= 1);
}

#[test]
fn owned_leftovers_are_reconciled_before_publication() {
    let (_temporary, root, profile, _path) = published_profile();
    let record = std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("managed record");
    write_private(&legacy_leftover(&profile), &record);
    write_private(&staged_leftover(&profile), &record);
    let population = owned_temporaries(&profile).len();
    assert_eq!(population, PLANTED_LEFTOVER_POPULATION);
    let outcome = refresh(&root, &profile, REFRESHED_SESSION, LATER_REFRESH);
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(profile_entries(&profile), base_entries());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn foreign_leftovers_are_preserved_with_a_typed_error() {
    let layouts: [fn(&Path) -> PathBuf; 2] = [legacy_leftover, staged_leftover];
    let mut population = 0;
    for layout in layouts {
        let (_temporary, root, profile, _path) = published_profile();
        let foreign = layout(&profile);
        write_private(&foreign, HOST_LOGIN);
        let foreign_inode = std::fs::metadata(&foreign).expect("foreign").ino();
        let owned_before = owned_temporaries(&profile);
        population += owned_before.len();
        let outcome = refresh(&root, &profile, REFRESHED_SESSION, LATER_REFRESH);
        assert!(matches!(
            outcome,
            Err(Error::CredentialPublicationPreserved {
                ref path,
                cause: CredentialSettlementCause::Replaced,
            }) if *path == foreign
        ));
        assert_eq!(std::fs::read(&foreign).expect("foreign bytes"), HOST_LOGIN);
        assert_eq!(std::fs::metadata(&foreign).expect("foreign").ino(), foreign_inode);
        assert_eq!(owned_temporaries(&profile), owned_before);
        assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    }
    assert_eq!(population, layouts.len());
}
