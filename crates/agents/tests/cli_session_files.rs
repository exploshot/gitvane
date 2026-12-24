use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use agents::place_cli_session;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use shared_types::agent_tooling::CliSessionId;

const SESSION: &str = "0f0e0d0c-0000-4000-8000-000000000001";

fn profile(root: &Path, raw: &str, tool: AccountToolKind) -> (AccountProfile, PathBuf) {
    let profile = AccountProfile {
        id: AccountId::try_from(raw.to_owned()).expect("account id"),
        tool,
        label: raw.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    let directory = root.join(profile.directory_name());
    std::fs::create_dir(&directory).expect("profile directory");
    (profile, directory)
}

fn accounts(root: &Path, tool: AccountToolKind) -> ([AccountProfile; 2], [PathBuf; 2]) {
    let (first, source) = profile(root, "00000000-0000-0000-0000-000000000001", tool);
    let (second, target) = profile(root, "00000000-0000-0000-0000-000000000002", tool);
    ([first, second], [source, target])
}

#[test]
fn a_session_file_moves_to_the_account_that_resumes_it() {
    let session = CliSessionId::try_from(SESSION.to_owned()).expect("session id");
    let rollout = format!("sessions/2026/12/23/rollout-2026-12-23T10-11-12-{SESSION}.jsonl");
    for (tool, file) in [
        (AccountToolKind::ClaudeCode, format!("projects/-work-tree/{SESSION}.jsonl")),
        (AccountToolKind::Codex, rollout.clone()),
        (AccountToolKind::Codex, format!("{rollout}.zst")),
    ] {
        let root = tempfile::tempdir().expect("profile root");
        let (accounts, [source, target]) = accounts(root.path(), tool);
        let (from, to) = (source.join(&file), target.join(&file));
        std::fs::create_dir_all(from.parent().expect("parent")).expect("session directory");
        std::fs::write(&from, "session").expect("session file");
        std::fs::set_permissions(&from, std::fs::Permissions::from_mode(0o644)).expect("mode");
        std::fs::write(source.join("auth.json"), "login").expect("login file");
        for _ in 0..2 {
            place_cli_session(root.path(), &accounts, &accounts[1].id, &session).expect("resume");
            assert!(!from.exists());
            assert_eq!(std::fs::read(&to).expect("moved file"), b"session");
        }
        let mode = std::fs::metadata(&to).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(source.join("auth.json").exists() && !target.join("auth.json").exists());
    }
}

#[test]
fn a_linked_session_file_is_refused() {
    let session = CliSessionId::try_from(SESSION.to_owned()).expect("session id");
    let root = tempfile::tempdir().expect("profile root");
    let (accounts, [source, target]) = accounts(root.path(), AccountToolKind::ClaudeCode);
    let outside = root.path().join("outside");
    std::fs::write(&outside, "session").expect("outside file");
    std::fs::create_dir_all(source.join("projects/work")).expect("session directory");
    let link = source.join(format!("projects/work/{SESSION}.jsonl"));
    symlink(&outside, &link).expect("session link");
    assert!(place_cli_session(root.path(), &accounts, &accounts[1].id, &session).is_err());
    assert!(link.is_symlink() && outside.exists() && !target.join("projects").exists());
}
