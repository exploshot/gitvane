use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use providers::password_manager::{OnePassword, PasswordManager, SecretItem, VaultTarget};
use shared_errors::{Error, PasswordManagerError, Result};
use team_docs::Zeroizing;
use test_support::FakeOp;

const SECRET: &str = "gvrec1-\"never\\shown";
const SECRET_START: &str = "gvrec1";
const TOKEN: &str = "service-token";
const REFUSALS: [(&str, PasswordManagerError); 8] = [
    ("authorization prompt dismissed, please try again", PasswordManagerError::Declined),
    ("authorization timeout", PasswordManagerError::Locked),
    ("You are not currently signed in. Please run `op signin`", PasswordManagerError::Locked),
    ("account is not signed in", PasswordManagerError::Locked),
    ("You aren't authorized to access this resource.", PasswordManagerError::NoVaultAccess),
    ("User does not have permission to perform this action", PasswordManagerError::NoVaultAccess),
    ("connecting to desktop app: cannot connect", PasswordManagerError::AppUnavailable),
    ("something nobody has seen before", PasswordManagerError::Failed),
];

fn manager(op: &FakeOp) -> OnePassword {
    let variables = [
        ("PATH", std::env::var_os("PATH").expect("PATH")),
        ("OP_CONFIG_DIR", OsString::from("/op-config")),
        ("OP_SERVICE_ACCOUNT_TOKEN", OsString::from(TOKEN)),
        ("OP_CONNECT_TOKEN", OsString::from(TOKEN)),
        ("OP_SESSION_ACCOUNT1", OsString::from(TOKEN)),
    ];
    OnePassword::new(op.program(), variables.map(|(name, value)| (OsString::from(name), value)))
}

fn save(op: &FakeOp, cancelled: &AtomicBool) -> Result<()> {
    let item = SecretItem {
        title: "Recovery code".to_owned(),
        username: "space".to_owned(),
        secret: Zeroizing::new(SECRET.to_owned()),
        notes: "note".to_owned(),
        tags: vec!["GitVane".to_owned()],
    };
    let target = VaultTarget { account: "ACCOUNT1".to_owned(), vault: "vault1".to_owned() };
    manager(op).save(&item, &target, cancelled)
}

fn reason(error: Error) -> PasswordManagerError {
    match error {
        Error::PasswordManager { reason } => reason,
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn the_secret_reaches_1password_only_on_standard_input() {
    let op = FakeOp::default();
    save(&op, &AtomicBool::new(false)).expect("saved");

    let sent: serde_json::Value = serde_json::from_str(&op.recorded("input")).expect("template");
    assert_eq!(sent["title"], "Recovery code");
    assert_eq!(sent["tags"], serde_json::json!(["GitVane"]));
    let fields = sent["fields"].as_array().expect("fields");
    let field = |purpose: &str| {
        fields.iter().find(|field| field["purpose"] == purpose).expect("field")["value"].clone()
    };
    assert_eq!(field("PASSWORD"), SECRET);
    assert_eq!(field("USERNAME"), "space");
    assert_eq!(
        op.recorded("arguments"),
        "item create - --vault=vault1 --account=ACCOUNT1 --format=json\n"
    );
    let environment = op.recorded("environment");
    assert!(environment.contains("OP_CONFIG_DIR"));
    assert!(environment.contains("OP_BIOMETRIC_UNLOCK_ENABLED"));
    assert!(!environment.contains(SECRET_START) && !environment.contains(TOKEN));
}

#[test]
fn every_refusal_has_its_reason_and_never_repeats_the_secret() {
    let op = FakeOp::default();
    for (line, expected) in REFUSALS {
        op.write("saved.refusal", line);
        let error = save(&op, &AtomicBool::new(false)).expect_err(line);
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(SECRET_START) && !text.contains(line), "{text}");
        }
        assert_eq!(reason(error), expected, "{line}");
        assert!(op.recorded("input").contains(SECRET_START));
    }
}

#[test]
fn an_old_program_and_a_missing_integration_are_told_apart() {
    let op = FakeOp::default();
    let accounts = || manager(&op).accounts(&AtomicBool::new(false));
    let known = accounts().expect("accounts");
    assert_eq!(known.iter().map(|account| account.id.as_str()).collect::<Vec<_>>(), ["ACCOUNT1"]);
    op.write("accounts", "[]");
    assert_eq!(accounts().err().map(reason), Some(PasswordManagerError::AppUnavailable));
    op.write("version", "2.22.1");
    assert_eq!(accounts().err().map(reason), Some(PasswordManagerError::TooOld));
}

#[test]
fn cancelling_ends_a_program_that_waits_for_approval() {
    let op = FakeOp::default();
    op.write("saved.hang", "");
    let cancelled = AtomicBool::new(false);
    let outcome = std::thread::scope(|scope| {
        let saving = scope.spawn(|| save(&op, &cancelled));
        while !op.has("input") && !saving.is_finished() {
            std::thread::sleep(Duration::from_millis(5));
        }
        cancelled.store(true, Ordering::Release);
        saving.join().expect("worker")
    });
    assert!(matches!(outcome, Err(Error::JobCancelled { .. })), "{outcome:?}");
}
