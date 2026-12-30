use agents::{VendorSignIn, claude_sign_in, codex_sign_in};
use shared_errors::Result;
use shared_types::account_registry::LoginEmail;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const SERVER_PREAMBLE: &str = "read line\necho '{\"id\":0,\"result\":{}}'\nread line\nread line\necho '{\"method\":\"account/updated\",\"params\":{}}'\n";

struct Fixture {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    profile: PathBuf,
    program: PathBuf,
}

fn fixture(script: &str) -> Fixture {
    let temporary = tempfile::tempdir().expect("profile root");
    let root = temporary.path().canonicalize().expect("canonical root");
    let profile = root.join("account");
    std::fs::create_dir(&profile).expect("profile");
    let program = root.join("program");
    std::fs::write(&program, format!("#!/bin/sh\n{script}")).expect("program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .expect("permissions");
    Fixture { _temporary: temporary, root, profile, program }
}

fn codex(account: &str, status: &str) -> Result<VendorSignIn> {
    let fixture = fixture(&format!(
        "if [ \"$1\" = app-server ]; then\n{SERVER_PREAMBLE}echo '{account}'\nelse\n{status}\nfi\n"
    ));
    codex_sign_in(&fixture.program, &fixture.root, &fixture.profile)
}

#[test]
fn codex_answers_give_the_state_and_the_address() {
    let signed_in = codex(
        r#"{"id":1,"result":{"account":{"type":"chatgpt","email":"a@example.com","planType":"pro"},"requiresOpenaiAuth":true}}"#,
        "exit 2",
    )
    .expect("account");
    assert!(signed_in.signed_in);
    assert!(matches!(signed_in.email, LoginEmail::Known(email) if email == "a@example.com"));
    let signed_out =
        codex(r#"{"id":1,"result":{"account":null,"requiresOpenaiAuth":true}}"#, "exit 2")
            .expect("account");
    assert!(!signed_out.signed_in);
    let state_only = codex("unknown", "exit 0").expect("status");
    assert!(state_only.signed_in);
    assert!(matches!(state_only.email, LoginEmail::Absent));
    let logged_out = codex("unknown", "echo 'Not logged in' >&2; exit 1").expect("status");
    assert!(!logged_out.signed_in);
}

#[test]
fn an_unknown_codex_answer_is_no_state() {
    assert!(codex("unknown", "echo 'Error checking login status' >&2; exit 1").is_err());
}

#[test]
fn claude_answers_give_the_state_and_an_unknown_one_gives_none() {
    let known = fixture(
        "echo '{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"email\":\"a@example.com\"}'\n",
    );
    let sign_in = claude_sign_in(&known.program, &known.root, &known.profile).expect("status");
    assert!(sign_in.signed_in);
    let unknown = fixture("echo 'not json'\nexit 1\n");
    assert!(claude_sign_in(&unknown.program, &unknown.root, &unknown.profile).is_err());
}

#[test]
fn an_account_without_its_folder_is_signed_out() {
    let fixture = fixture("exit 2\n");
    let absent = fixture.root.join("absent");
    for ask in [claude_sign_in, codex_sign_in] {
        assert!(!ask(&fixture.program, &fixture.root, &absent).expect("state").signed_in);
    }
}
