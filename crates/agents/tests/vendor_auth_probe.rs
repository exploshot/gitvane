use agents::{
    CredentialInterleaving, CredentialPublication, read_selected_cli_credential,
    replace_selected_cli_credential_with_interleaving_for_test, vendor_auth_probe,
};
use shared_types::account_registry::AccountToolKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CREDENTIAL_BYTES: &[u8] = b"credential";
const VALID_CREDENTIAL_BYTES: &[u8] = br#"{"session":"present"}"#;
const OVERSIZED_CREDENTIAL_BYTES: usize = 1_048_577;
const ORIGINAL_SESSION: &[u8] = br#"{"session":"original"}"#;
const REFRESHED_SESSION: &[u8] = br#"{"session":"refreshed"}"#;
const HOST_LOGIN: &[u8] = br#"{"session":"host-login"}"#;
const LATER_HOST_LOGIN: &[u8] = br#"{"session":"later-host-login"}"#;
const STAGED_LOGIN_FILE: &str = "auth.json.login";
const TEMPORARY_CREDENTIAL_PREFIX: &str = ".credential-";
const PRESERVED_LOGIN_PREFIX: &str = ".host-login-";
const SETTLEMENT_DIRECTORY_PREFIX: &str = ".credential-settlement-";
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

fn publish(
    root: &Path,
    profile: &Path,
    before_publish: impl FnOnce(),
    before_restore: impl FnOnce(),
    before_settle: impl FnOnce(),
) -> shared_errors::Result<CredentialPublication> {
    publish_with_cleanup(root, profile, before_publish, before_restore, before_settle, || {})
}

fn publish_with_cleanup(
    root: &Path,
    profile: &Path,
    before_publish: impl FnOnce(),
    before_restore: impl FnOnce(),
    before_settle: impl FnOnce(),
    before_cleanup: impl FnOnce(),
) -> shared_errors::Result<CredentialPublication> {
    replace_selected_cli_credential_with_interleaving_for_test(
        AccountToolKind::Codex,
        root,
        profile,
        ORIGINAL_SESSION,
        REFRESHED_SESSION,
        CredentialInterleaving { before_publish, before_restore, before_settle, before_cleanup },
    )
}

fn effective(root: &Path, profile: &Path) -> Vec<u8> {
    read_selected_cli_credential(AccountToolKind::Codex, root, profile).expect("effective")
}

#[test]
fn uncontended_refresh_is_published_without_leftovers() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish(&root, &profile, || {}, || {}, || {});
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
}

#[test]
fn host_login_during_private_cleanup_survives() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish_with_cleanup(
        &root,
        &profile,
        || {},
        || {},
        || {},
        || std::fs::write(&path, HOST_LOGIN).expect("concurrent host login"),
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::Published);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
}

#[test]
fn in_place_login_between_compare_and_publish_is_restored() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish(
        &root,
        &profile,
        || std::fs::write(&path, HOST_LOGIN).expect("concurrent login"),
        || {},
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
}

#[test]
fn renamed_login_between_compare_and_publish_is_restored() {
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
        || {},
    );
    assert_eq!(outcome.expect("publication"), CredentialPublication::ConcurrentLoginRestored);
    assert_eq!(effective(&root, &profile), HOST_LOGIN);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
}

fn preserved_entries(profile: &Path) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    for name in profile_entries(profile) {
        let directory = profile.join(&name);
        if name.starts_with(SETTLEMENT_DIRECTORY_PREFIX) {
            let permissions =
                std::fs::metadata(&directory).expect("settlement metadata").permissions();
            std::fs::set_permissions(
                &directory,
                std::fs::Permissions::from_mode(SETTLEMENT_INSPECTION_MODE),
            )
            .expect("inspect settlement");
            for entry in profile_entries(&directory) {
                entries.push(PathBuf::from(&name).join(entry));
            }
            std::fs::set_permissions(&directory, permissions).expect("restore settlement");
        } else {
            entries.push(PathBuf::from(name));
        }
    }
    entries
        .into_iter()
        .filter(|entry| {
            entry.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                name.strip_prefix(TEMPORARY_CREDENTIAL_PREFIX).is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            })
        })
        .collect()
}

fn settlement_entries(profile: &Path) -> Vec<String> {
    profile_entries(profile)
        .into_iter()
        .filter(|entry| entry.starts_with(SETTLEMENT_DIRECTORY_PREFIX))
        .collect()
}

#[test]
fn replacement_after_publication_is_preserved_without_deleting_the_host_login() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    let staged = profile.join(STAGED_LOGIN_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish(
        &root,
        &profile,
        || {},
        || {},
        || {
            let pending = preserved_entries(&profile);
            assert_eq!(pending.len(), 1);
            std::fs::write(&staged, HOST_LOGIN).expect("host login");
            std::fs::rename(&staged, profile.join(&pending[0])).expect("replace pending");
        },
    );
    let preserved = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert_eq!(std::fs::read(&preserved).expect("preserved login"), HOST_LOGIN);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(profile_entries(&profile).len(), 2);
    assert!(preserved_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
}

#[test]
fn cleanup_failure_names_the_credential_left_in_settlement() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish_with_cleanup(
        &root,
        &profile,
        || {},
        || {},
        || {},
        || {
            let settlements = settlement_entries(&profile);
            assert_eq!(settlements.len(), 1);
            let directory = profile.join(&settlements[0]);
            std::fs::set_permissions(
                &directory,
                std::fs::Permissions::from_mode(BLOCKED_WRITE_MODE),
            )
            .expect("block cleanup");
        },
    );
    let preserved = match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path }) => path,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(
        preserved
            .file_name()
            .expect("file name")
            .to_str()
            .expect("utf-8 name")
            .starts_with(TEMPORARY_CREDENTIAL_PREFIX)
    );
    assert_eq!(std::fs::read(&preserved).expect("preserved credential"), ORIGINAL_SESSION);
    assert_eq!(effective(&root, &profile), REFRESHED_SESSION);
    assert_eq!(profile_entries(&profile).len(), 2);
    std::fs::set_permissions(
        preserved.parent().expect("settlement directory"),
        std::fs::Permissions::from_mode(SETTLEMENT_INSPECTION_MODE),
    )
    .expect("restore settlement permissions");
    assert_eq!(preserved_entries(&profile).len(), 1);
    assert_eq!(settlement_entries(&profile).len(), 1);
}

#[test]
fn settlement_creation_failure_does_not_stage_credential() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(BLOCKED_WRITE_MODE))
        .expect("block settlement creation");
    let outcome = publish(&root, &profile, || {}, || {}, || {});
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(SETTLEMENT_INSPECTION_MODE))
        .expect("restore profile permissions");
    assert!(outcome.is_err());
    assert_eq!(effective(&root, &profile), ORIGINAL_SESSION);
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
    assert!(preserved_entries(&profile).is_empty());
    assert!(settlement_entries(&profile).is_empty());
}

#[test]
fn login_during_restore_keeps_both_host_logins_without_temporary_files() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let preserved_before_settle = std::cell::RefCell::new(Vec::new());
    let outcome = publish(
        &root,
        &profile,
        || std::fs::write(&path, HOST_LOGIN).expect("concurrent login"),
        || std::fs::write(&path, LATER_HOST_LOGIN).expect("later concurrent login"),
        || {
            let settlements = settlement_entries(&profile);
            assert_eq!(settlements.len(), 1);
            let mode = std::fs::metadata(profile.join(&settlements[0]))
                .expect("settlement metadata")
                .permissions()
                .mode();
            assert_eq!(mode & PERMISSION_BITS, PRIVATE_SETTLEMENT_MODE);
            assert_eq!(profile_entries(&profile).len(), 2);
            let preserved = preserved_entries(&profile);
            let bytes = preserved
                .iter()
                .map(|entry| std::fs::read(profile.join(entry)).expect("preserved bytes"))
                .collect::<Vec<_>>();
            *preserved_before_settle.borrow_mut() = bytes;
        },
    );
    let preserved_path = match outcome.expect("publication") {
        CredentialPublication::ConcurrentWritesPreserved { path } => path,
        other => panic!("unexpected publication: {other:?}"),
    };
    assert_eq!(preserved_before_settle.borrow().len(), 1);
    assert_eq!(*preserved_before_settle.borrow(), vec![HOST_LOGIN.to_vec()]);
    assert_eq!(std::fs::read(&preserved_path).expect("earlier host login"), HOST_LOGIN);
    assert_eq!(preserved_path.parent(), Some(profile.as_path()));
    assert!(
        preserved_path
            .file_name()
            .expect("preserved file name")
            .to_str()
            .expect("utf-8 preserved file name")
            .starts_with(PRESERVED_LOGIN_PREFIX)
    );
    assert_eq!(effective(&root, &profile), LATER_HOST_LOGIN);
    assert!(preserved_entries(&profile).is_empty());
    assert_eq!(profile_entries(&profile).len(), 2);
}

#[test]
fn removed_credential_before_publish_is_not_recreated() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    assert_eq!(profile_entries(&profile), vec![CODEX_CREDENTIAL_FILE.to_owned()]);
    let outcome = publish(
        &root,
        &profile,
        || std::fs::remove_file(&path).expect("concurrent logout"),
        || {},
        || {},
    );
    assert!(outcome.is_err());
    assert!(profile_entries(&profile).is_empty());
}

#[test]
fn restore_failure_keeps_the_host_login_and_names_its_path() {
    let (_temporary, root, profile) = profile();
    let path = profile.join(CODEX_CREDENTIAL_FILE);
    std::fs::write(&path, ORIGINAL_SESSION).expect("original credential");
    let outcome = publish(
        &root,
        &profile,
        || std::fs::write(&path, HOST_LOGIN).expect("concurrent login"),
        || {
            assert_eq!(preserved_entries(&profile).len(), 1);
            std::fs::remove_file(&path).expect("concurrent logout");
        },
        || {},
    );
    match outcome {
        Err(shared_errors::Error::CredentialPublicationPreserved { path: named }) => {
            assert_eq!(named.parent(), Some(profile.as_path()));
            assert!(
                named
                    .file_name()
                    .expect("preserved file name")
                    .to_str()
                    .expect("utf-8 preserved file name")
                    .starts_with(PRESERVED_LOGIN_PREFIX)
            );
            assert_eq!(std::fs::read(&named).expect("preserved bytes"), HOST_LOGIN);
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
    assert!(preserved_entries(&profile).is_empty());
    assert_eq!(profile_entries(&profile).len(), 1);
}
