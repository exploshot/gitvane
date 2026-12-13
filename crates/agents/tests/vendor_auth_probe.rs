use agents::{
    CredentialPublication, CredentialPublicationHooks, read_selected_cli_credential,
    replace_selected_cli_credential_with_hooks_for_test,
    replace_selected_cli_credential_with_interleaving_for_test, vendor_sign_in,
};
use shared_errors::{AgentRunError, CredentialSettlementCause, Error};
use shared_types::account_registry::{AccountToolKind, LoginEmail};
use std::cell::{Cell, RefCell};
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
const QUARANTINE_DIRECTORY_PREFIX: &str = ".gitvane-quarantine-";
const PLANTED_SUFFIX: &str = "0123456789abcdef0123456789abcdef";
const NESTED_STAGING_SUFFIX: &str = "fedcba9876543210fedcba9876543210";
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;
const PRIVATE_STAGING_MODE: u32 = 0o700;
const PLANTED_LEFTOVER_POPULATION: usize = 3;
const MINIMUM_WALKED_FILES: usize = 2;
const CONCURRENT_MANAGED_APPEND_BYTES: &[u8] = b" ";
const PUBLICATION_WAIT: Duration = Duration::from_millis(500);
const DESCRIPTOR_TEST: &str =
    "descriptor_exhaustion_during_retirement_leaves_no_temporary_credential";
const DESCRIPTOR_TEST_CHILD: &str = "NGG_2109_DESCRIPTOR_TEST_CHILD";
const DESCRIPTOR_TEST_COMPLETE: &str = "NGG-2109 descriptor exhaustion verified";
const DESCRIPTOR_LIMIT: u64 = 64;
const EMAIL_CLAIMS_SEGMENT: &str = "eyJlbWFpbCI6ImFAYi5jIn0";
const NULL_DEVICE: &str = "/dev/null";

fn profile() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().expect("profile root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let profile = root_path.join("account");
    std::fs::create_dir(&profile).expect("profile");
    (root, root_path, profile)
}

fn inspect(tool: AccountToolKind, root: &Path, profile: &Path) -> shared_errors::Result<bool> {
    vendor_sign_in(tool, root, profile).map(|sign_in| sign_in.signed_in)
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
    assert!(matches!(
        inspect(AccountToolKind::ClaudeCode, &root, &profile),
        Err(Error::AgentRun { reason: AgentRunError::Persistence })
    ));
}

#[test]
fn nested_array_fields_are_unreadable_email() {
    let (_temporary, root, profile) = profile();
    std::fs::write(
        profile.join(CODEX_CREDENTIAL_FILE),
        format!(r#"{{"tokens":["x.{EMAIL_CLAIMS_SEGMENT}.y"]}}"#),
    )
    .expect("codex credential");
    let codex = vendor_sign_in(AccountToolKind::Codex, &root, &profile).expect("codex status");
    assert!(matches!(codex.email, LoginEmail::Unreadable));
    std::fs::write(profile.join(CLAUDE_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES)
        .expect("claude credential");
    std::fs::write(profile.join(".claude.json"), br#"{"oauthAccount":["a@b.c"]}"#)
        .expect("account file");
    let claude =
        vendor_sign_in(AccountToolKind::ClaudeCode, &root, &profile).expect("claude status");
    assert!(matches!(claude.email, LoginEmail::Unreadable));
}

#[test]
fn corrupt_scalars_are_unavailable() {
    let (_temporary, root, profile) = profile();
    for corrupt in [&br#"{"a":"\ud800"}"#[..], &br#"{"a":1e400}"#[..]] {
        std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), corrupt).expect("credential");
        assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
    }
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

fn temporary_credential_files(profile: &Path) -> Vec<PathBuf> {
    let mut pending = vec![profile.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory).expect("temporary directory") {
            let entry = entry.expect("temporary entry");
            let name = entry.file_name().into_string().expect("temporary name");
            let kind = entry.file_type().expect("temporary kind");
            if kind.is_dir()
                && (name.starts_with(STAGING_DIRECTORY_PREFIX)
                    || name.starts_with(QUARANTINE_DIRECTORY_PREFIX))
            {
                pending.push(entry.path());
            } else if kind.is_file()
                && (name == STAGED_CREDENTIAL_NAME || name.starts_with(LEGACY_TEMPORARY_PREFIX))
            {
                files.push(entry.path());
            }
        }
    }
    files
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
    rename_over(profile, &profile.join(name), bytes)
}

fn rename_over(profile: &Path, target: &Path, bytes: &[u8]) -> u64 {
    let staged = profile.join(STAGED_LOGIN_FILE);
    write_private(&staged, bytes);
    std::fs::rename(&staged, target).expect("replacement");
    std::fs::metadata(target).expect("replacement metadata").ino()
}

fn append_concurrently(path: &Path) {
    let mut writer =
        std::fs::OpenOptions::new().append(true).open(path).expect("concurrent writer");
    writer.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
    writer.sync_all().expect("concurrent sync");
}

fn staged_entry(profile: &Path) -> PathBuf {
    let staging = staging_directories(profile);
    assert_eq!(staging.len(), 1);
    profile.join(&staging[0]).join(STAGED_CREDENTIAL_NAME)
}

fn record_marker(bytes: &[u8]) -> String {
    format!("[{}]", bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
}

fn contains_record_of(path: &Path, bytes: &[u8]) -> bool {
    String::from_utf8_lossy(&std::fs::read(path).expect("walked bytes"))
        .contains(&record_marker(bytes))
}

fn stray_copies(profile: &Path, bytes: &[u8]) -> (usize, Vec<PathBuf>) {
    let managed = profile.join(MANAGED_CREDENTIAL_FILE);
    let mut pending = vec![profile.to_path_buf()];
    let mut walked = 0;
    let mut offenders = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("walked directory") {
            let path = entry.expect("walked entry").path();
            if std::fs::symlink_metadata(&path).expect("walked metadata").is_dir() {
                pending.push(path);
                continue;
            }
            walked += 1;
            if path != managed && contains_record_of(&path, bytes) {
                offenders.push(path);
            }
        }
    }
    (walked, offenders)
}

fn assert_no_stray_copies(profile: &Path, bytes: &[u8]) {
    let (walked, offenders) = stray_copies(profile, bytes);
    assert!(walked >= MINIMUM_WALKED_FILES);
    assert_eq!(offenders, Vec::<PathBuf>::new());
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

fn private_directory(path: &Path) -> &Path {
    std::fs::create_dir(path).expect("planted directory");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(PRIVATE_STAGING_MODE))
        .expect("planted directory mode");
    path
}

fn staged_leftover(profile: &Path) -> PathBuf {
    let directory = profile.join(format!("{STAGING_DIRECTORY_PREFIX}{PLANTED_SUFFIX}"));
    private_directory(&directory).join(STAGED_CREDENTIAL_NAME)
}

fn quarantined_leftover(profile: &Path) -> PathBuf {
    let staging = profile.join(format!("{STAGING_DIRECTORY_PREFIX}{NESTED_STAGING_SUFFIX}"));
    let quarantine =
        private_directory(&staging).join(format!("{QUARANTINE_DIRECTORY_PREFIX}{PLANTED_SUFFIX}"));
    private_directory(&quarantine).join(STAGED_CREDENTIAL_NAME)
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
    let credential_population = Cell::new(0);
    let outcome = replace_selected_cli_credential_with_hooks_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        CredentialPublicationHooks {
            before_publish: || {},
            before_exchange: || {},
            after_publish: || {
                writer.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
                writer.sync_all().expect("concurrent sync");
            },
            before_removal: || {
                let files = temporary_credential_files(&profile);
                assert_eq!(files.len(), 1);
                assert!(contains_record_of(&files[0], LATER_REFRESH));
                credential_population.set(files.len());
            },
        },
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(credential_population.get(), 1);
    assert_eq!(temporary_credential_files(&profile).len(), 0);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(profile_entries(&profile), base_entries());
    assert_eq!(std::fs::read(&managed).expect("managed"), displaced_bytes);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
}

#[test]
fn descriptor_exhaustion_during_retirement_leaves_no_temporary_credential() {
    if std::env::var_os(DESCRIPTOR_TEST_CHILD).is_none() {
        let test_name = match module_path!().split_once("::") {
            Some((_, module)) => format!("{module}::{DESCRIPTOR_TEST}"),
            None => DESCRIPTOR_TEST.to_owned(),
        };
        let child = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", &test_name, "--nocapture", "--test-threads=1"])
            .env(DESCRIPTOR_TEST_CHILD, DESCRIPTOR_TEST)
            .output()
            .expect("descriptor exhaustion child");
        assert!(child.status.success(), "{child:?}");
        assert!(
            String::from_utf8(child.stdout)
                .expect("child output")
                .contains(DESCRIPTOR_TEST_COMPLETE)
        );
        return;
    }
    let (_temporary, root, profile, path) = published_profile();
    let managed = profile.join(MANAGED_CREDENTIAL_FILE);
    let mut displaced_bytes = std::fs::read(&managed).expect("displaced credential");
    displaced_bytes.extend_from_slice(CONCURRENT_MANAGED_APPEND_BYTES);
    let mut writer =
        std::fs::OpenOptions::new().append(true).open(&managed).expect("preopened writer");
    let original_limit = rustix::process::getrlimit(rustix::process::Resource::Nofile);
    let descriptors = RefCell::new(Vec::new());
    let credential_population = Cell::new(0);
    let outcome = replace_selected_cli_credential_with_hooks_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        CredentialPublicationHooks {
            before_publish: || {},
            before_exchange: || {},
            after_publish: || {
                writer.write_all(CONCURRENT_MANAGED_APPEND_BYTES).expect("concurrent write");
                writer.sync_all().expect("concurrent sync");
            },
            before_removal: || {
                let files = temporary_credential_files(&profile);
                assert_eq!(files.len(), 1);
                assert!(contains_record_of(&files[0], LATER_REFRESH));
                credential_population.set(files.len());
                rustix::process::setrlimit(
                    rustix::process::Resource::Nofile,
                    rustix::process::Rlimit {
                        current: Some(
                            original_limit
                                .current
                                .unwrap_or(DESCRIPTOR_LIMIT)
                                .min(DESCRIPTOR_LIMIT),
                        ),
                        maximum: original_limit.maximum,
                    },
                )
                .expect("limit child descriptors");
                loop {
                    match std::fs::File::open(NULL_DEVICE) {
                        Ok(file) => descriptors.borrow_mut().push(file),
                        Err(error) => {
                            assert_eq!(error.raw_os_error(), Some(libc::EMFILE));
                            break;
                        }
                    }
                }
            },
        },
    );
    rustix::process::setrlimit(rustix::process::Resource::Nofile, original_limit)
        .expect("restore child descriptor limit");
    assert!(!descriptors.borrow().is_empty());
    descriptors.borrow_mut().clear();
    assert_eq!(credential_population.get(), 1);
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentWritesPreserved);
    assert_eq!(temporary_credential_files(&profile).len(), 0);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(profile_entries(&profile), base_entries());
    assert_eq!(std::fs::read(&managed).expect("managed"), displaced_bytes);
    assert_eq!(std::fs::read(&path).expect("host login"), ORIGINAL_SESSION);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    println!("{DESCRIPTOR_TEST_COMPLETE}");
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
    DisplacedAndPublishedModified,
    DisplacedModifiedPublishedRemoved,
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
    const ALL: [Self; 8] = [
        Self::ManagedReplacedBeforeExchange,
        Self::ManagedCreatedBeforeFirstPublish,
        Self::ManagedRemovedBeforeExchange,
        Self::PublishedRecordReplaced,
        Self::HostLoginAfterPublish,
        Self::DisplacedRemovedAfterPublish,
        Self::DisplacedAndPublishedModified,
        Self::DisplacedModifiedPublishedRemoved,
    ];

    fn moment(self) -> Moment {
        match self {
            Self::ManagedReplacedBeforeExchange
            | Self::ManagedCreatedBeforeFirstPublish
            | Self::ManagedRemovedBeforeExchange => Moment::BeforeExchange,
            Self::PublishedRecordReplaced
            | Self::HostLoginAfterPublish
            | Self::DisplacedRemovedAfterPublish
            | Self::DisplacedAndPublishedModified
            | Self::DisplacedModifiedPublishedRemoved => Moment::AfterPublish,
        }
    }

    fn expected(self) -> Settled {
        match self {
            Self::ManagedReplacedBeforeExchange
            | Self::ManagedCreatedBeforeFirstPublish
            | Self::PublishedRecordReplaced
            | Self::DisplacedAndPublishedModified
            | Self::DisplacedModifiedPublishedRemoved => {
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
                std::fs::remove_file(staged_entry(profile)).expect("remove displaced record");
            }
            Self::DisplacedAndPublishedModified => {
                append_concurrently(&staged_entry(profile));
                append_concurrently(&managed);
            }
            Self::DisplacedModifiedPublishedRemoved => {
                append_concurrently(&staged_entry(profile));
                std::fs::remove_file(&managed).expect("remove published record");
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
        assert_no_stray_copies(&profile, bytes);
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
    write_private(&quarantined_leftover(&profile), &record);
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
    let layouts: [fn(&Path) -> PathBuf; 3] =
        [legacy_leftover, staged_leftover, quarantined_leftover];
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

fn assert_preserved_at(outcome: shared_errors::Result<CredentialPublication>, expected: &Path) {
    assert!(matches!(
        outcome,
        Err(Error::CredentialPublicationPreserved {
            ref path,
            cause: CredentialSettlementCause::Replaced,
        }) if path == expected
    ));
}

#[test]
fn foreign_record_over_published_path_is_reconciled_by_next_refresh() {
    let (_temporary, root, profile, _path) = published_profile();
    let record = std::fs::read(profile.join(MANAGED_CREDENTIAL_FILE)).expect("managed record");
    let interference = Cell::new(None);
    let outcome = replace_selected_cli_credential_with_hooks_for_test(
        AccountToolKind::Codex,
        &root,
        &profile,
        REFRESHED_SESSION,
        LATER_REFRESH,
        CredentialPublicationHooks {
            before_publish: || {},
            before_exchange: || {},
            after_publish: || {
                let staged = staged_entry(&profile);
                append_concurrently(&staged);
                let inode = replace_by_rename(&profile, MANAGED_CREDENTIAL_FILE, &record);
                interference.set(Some((staged, inode)));
            },
            before_removal: || {},
        },
    );
    let (staged, inode) = interference.take().expect("interference ran");
    assert_preserved_at(outcome, &staged);
    assert_eq!(std::fs::metadata(&staged).expect("foreign record").ino(), inode);
    assert_eq!(std::fs::read(&staged).expect("foreign record bytes"), record);
    assert_no_stray_copies(&profile, LATER_REFRESH);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    let next = refresh(&root, &profile, REFRESHED_SESSION, LATER_REFRESH);
    assert_eq!(next.expect("reconciled publication"), CredentialPublication::Published);
    assert_eq!(owned_temporaries(&profile), Vec::<String>::new());
    assert_eq!(profile_entries(&profile), base_entries());
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn host_file_renamed_over_staged_entry_before_removal_survives() {
    let (_temporary, root, profile, _path) = published_profile();
    let ran = Cell::new(false);
    let replacement = Cell::new(None);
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
                if !ran.replace(true) {
                    let staged = staged_entry(&profile);
                    let inode = rename_over(&profile, &staged, HOST_LOGIN);
                    replacement.set(Some((staged, inode)));
                }
            },
        },
    );
    let (staged, inode) = replacement.take().expect("replacement ran");
    assert_preserved_at(outcome, &staged);
    assert_eq!(std::fs::metadata(&staged).expect("host file").ino(), inode);
    assert_eq!(std::fs::read(&staged).expect("host file bytes"), HOST_LOGIN);
    assert!(contains_record_of(&profile.join(MANAGED_CREDENTIAL_FILE), LATER_REFRESH));
    assert_no_stray_copies(&profile, LATER_REFRESH);
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
    let again = refresh(&root, &profile, LATER_REFRESH, COMPETING_REFRESH);
    assert_preserved_at(again, &staged);
    assert_eq!(std::fs::metadata(&staged).expect("host file").ino(), inode);
    assert_eq!(std::fs::read(&staged).expect("host file bytes"), HOST_LOGIN);
    assert_eq!(effective(&root, &profile), LATER_REFRESH);
}

#[test]
fn rustix_constants_match_the_platform_libc() {
    assert_eq!(rustix::io::Errno::EXIST.raw_os_error(), libc::EEXIST);
    assert_eq!(rustix::io::Errno::NOENT.raw_os_error(), libc::ENOENT);
    #[cfg(target_os = "macos")]
    assert_eq!(
        (rustix::fs::RenameFlags::EXCHANGE.bits(), rustix::fs::RenameFlags::NOREPLACE.bits()),
        (libc::RENAME_SWAP, libc::RENAME_EXCL)
    );
    #[cfg(target_os = "linux")]
    assert_eq!(
        (rustix::fs::RenameFlags::EXCHANGE.bits(), rustix::fs::RenameFlags::NOREPLACE.bits()),
        (libc::RENAME_EXCHANGE, libc::RENAME_NOREPLACE)
    );
}

fn sign_in_email(tool: AccountToolKind, root: &Path, profile: &Path) -> LoginEmail {
    let sign_in = vendor_sign_in(tool, root, profile).expect("sign in");
    assert!(sign_in.signed_in);
    sign_in.email
}

fn encode_claims(claims: serde_json::Value) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, claims.to_string())
}

fn codex_credential(claims: &str) -> String {
    serde_json::json!({ "tokens": { "id_token": format!("header.{claims}.signature") } })
        .to_string()
}

#[test]
fn signed_in_account_email_is_typed_and_never_changes_sign_in() {
    const LOGIN_EMAIL: &str = "person@example.com";
    const OVERSIZED_EMAIL_BYTES: usize = 300;
    const ESCAPE_EMAIL: &str = "person@exam\u{1b}[31mple.com";
    const BIDI_EMAIL: &str = "person@exam\u{202e}ple.com";
    let (_directory, root, profile) = profile();
    let codex_file = profile.join(CODEX_CREDENTIAL_FILE);
    let claude_file = profile.join(".claude.json");
    std::fs::write(
        &codex_file,
        codex_credential(&encode_claims(serde_json::json!({ "email": LOGIN_EMAIL }))),
    )
    .expect("codex");
    std::fs::write(
        &claude_file,
        serde_json::json!({ "oauthAccount": { "emailAddress": LOGIN_EMAIL } }).to_string(),
    )
    .expect("claude");
    std::fs::write(profile.join(CLAUDE_CREDENTIAL_FILE), VALID_CREDENTIAL_BYTES).expect("session");
    for tool in [AccountToolKind::Codex, AccountToolKind::ClaudeCode] {
        assert_eq!(sign_in_email(tool, &root, &profile), LoginEmail::Known(LOGIN_EMAIL.to_owned()));
    }
    let oversized = format!("{}@example.com", "a".repeat(OVERSIZED_EMAIL_BYTES));
    for rejected in [oversized.as_str(), ESCAPE_EMAIL, BIDI_EMAIL, "no-at-sign", "two@@example.com"]
    {
        std::fs::write(
            &codex_file,
            codex_credential(&encode_claims(serde_json::json!({ "email": rejected }))),
        )
        .expect("codex");
        std::fs::write(
            &claude_file,
            serde_json::json!({ "oauthAccount": { "emailAddress": rejected } }).to_string(),
        )
        .expect("claude");
        for tool in [AccountToolKind::Codex, AccountToolKind::ClaudeCode] {
            assert_eq!(sign_in_email(tool, &root, &profile), LoginEmail::Unreadable);
        }
    }
    std::fs::write(&codex_file, codex_credential("not-base64!")).expect("codex");
    std::fs::write(&claude_file, vec![b' '; OVERSIZED_CREDENTIAL_BYTES]).expect("claude");
    for tool in [AccountToolKind::Codex, AccountToolKind::ClaudeCode] {
        assert_eq!(sign_in_email(tool, &root, &profile), LoginEmail::Unreadable);
    }
    std::fs::remove_file(&claude_file).expect("remove");
    assert_eq!(sign_in_email(AccountToolKind::ClaudeCode, &root, &profile), LoginEmail::Absent);
}
