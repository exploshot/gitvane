use agents::{
    CredentialPublication, lock_codex_credential, read_selected_cli_credential, vendor_sign_in,
};
use shared_errors::{CredentialSettlementCause, Error};
use shared_types::account_registry::{AccountToolKind, LoginEmail};
use std::future::Future;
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
const PUBLICATION_WAIT: Duration = Duration::from_millis(500);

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
fn non_json_credential_is_unavailable() {
    let (_temporary, root, profile) = profile();
    std::fs::write(profile.join(CODEX_CREDENTIAL_FILE), CREDENTIAL_BYTES).expect("credential");
    assert!(inspect(AccountToolKind::Codex, &root, &profile).is_err());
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

fn publish(root: &Path, profile: &Path) -> shared_errors::Result<CredentialPublication> {
    refresh(root, profile, ORIGINAL_SESSION, REFRESHED_SESSION)
}

fn refresh(
    root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
) -> shared_errors::Result<CredentialPublication> {
    tokio::runtime::Builder::new_current_thread().enable_time().build().expect("runtime").block_on(
        async {
            lock_codex_credential(root, profile, PUBLICATION_WAIT)
                .await?
                .publish_if_unchanged(expected, bytes)
        },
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
        publish(&root, &profile).expect("first publication"),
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
    let outcome = publish(&root, &profile);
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
fn competing_managed_refresh_waits_for_active_publication() {
    let (_temporary, root, profile, path) = published_profile();
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_time().build().expect("runtime");
    let first = runtime
        .block_on(lock_codex_credential(&root, &profile, PUBLICATION_WAIT))
        .expect("first publication lock");
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::scope(|scope| {
        let second = scope.spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                let waiting = lock_codex_credential(&root, &profile, PUBLICATION_WAIT * 4);
                tokio::pin!(waiting);
                std::future::poll_fn(|context| match waiting.as_mut().poll(context) {
                    std::task::Poll::Pending => {
                        ready_tx.send(()).expect("contending publication signal");
                        std::task::Poll::Ready(())
                    }
                    std::task::Poll::Ready(_) => panic!("publication lock was not held"),
                })
                .await;
                let lock = waiting.await.expect("second publication lock");
                done_tx.send(()).expect("second lock acquired");
                lock.publish_if_unchanged(LATER_REFRESH, COMPETING_REFRESH)
            })
        });
        ready_rx.recv_timeout(PUBLICATION_WAIT).expect("contending lock was polled");
        assert!(done_rx.recv_timeout(PUBLICATION_WAIT).is_err());
        assert_eq!(
            first
                .publish_if_unchanged(REFRESHED_SESSION, LATER_REFRESH)
                .expect("first publication"),
            CredentialPublication::Published
        );
        drop(first);
        assert_eq!(
            second.join().expect("second thread").expect("second publication"),
            CredentialPublication::Published
        );
    });
    assert_eq!(effective(&root, &profile), COMPETING_REFRESH);
    assert_eq!(std::fs::read(&path).expect("vendor credential"), ORIGINAL_SESSION);
}

#[test]
fn login_through_preopened_vendor_descriptor_after_publish_is_not_lost() {
    let (_temporary, root, profile, path) = original_profile();
    let mut host = std::fs::OpenOptions::new().write(true).open(&path).expect("host descriptor");
    let outcome = publish(&root, &profile);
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
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_time().build().expect("runtime");
    let lock = runtime
        .block_on(lock_codex_credential(&root, &profile, PUBLICATION_WAIT))
        .expect("publication lock");
    std::fs::remove_file(&path).expect("logout");
    assert!(lock.publish_if_unchanged(ORIGINAL_SESSION, REFRESHED_SESSION).is_err());
    assert_eq!(profile_entries(&profile), vec![MANAGED_CREDENTIAL_LOCK_FILE.to_owned()]);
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
