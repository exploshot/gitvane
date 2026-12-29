use agents::vendor_sign_in;
use shared_types::account_registry::{AccountToolKind, LoginEmail};
use std::path::{Path, PathBuf};

const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CREDENTIAL_BYTES: &[u8] = b"credential";
const VALID_CREDENTIAL_BYTES: &[u8] = br#"{"session":"present"}"#;
const OVERSIZED_CREDENTIAL_BYTES: usize = 1_048_577;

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
