use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitvane_core::model_providers::{
    ModelProviderLoginPhase, ModelProviderLoginStatus, noticed_sign_in,
};
use gitvane_core::vm_sign_in::{
    SIGN_IN_MACHINE_LIMIT, SignInNotice, SignInStep, checked_code, delete_old_copies, device_code,
    offered_plans, program_refusal, sign_in_url, started_in_time, status_refusal,
};
use shared_errors::{Error, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
};
use tokio::sync::{oneshot, watch};

fn running() -> ModelProviderLoginStatus {
    ModelProviderLoginStatus {
        account_id: None,
        phase: ModelProviderLoginPhase::Running,
        code: None,
        terminal_command: None,
        terminal_fallback: false,
        sign_in_url: None,
        device_code: None,
        sign_in_step: None,
        plans: Vec::new(),
        page_url: None,
        page_failed: false,
        failure: None,
    }
}

#[test]
fn the_address_of_google_is_handed_to_the_browser() {
    let mut status = running();
    let address = "https://accounts.google.com/o/oauth2/auth?state=1".to_owned();
    let step = SignInNotice::Step(SignInStep::Address);

    assert_eq!(noticed_sign_in(&mut status, step), None);
    assert_eq!(status.sign_in_step, Some(SignInStep::Address));
    assert_eq!(
        noticed_sign_in(&mut status, SignInNotice::Address(address.clone())),
        Some(address.clone())
    );
    assert_eq!(status.sign_in_url, Some(address));
    assert_eq!(status.sign_in_step, None);
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_never_starts_is_refused_with_the_step() {
    let (_cancel, mut asked) = watch::channel(false);
    let started = tokio::time::Instant::now();

    let outcome =
        started_in_time(&mut asked, std::future::pending::<Result<()>>(), |()| async {}).await;

    assert_eq!(started.elapsed(), SIGN_IN_MACHINE_LIMIT);
    assert!(matches!(
        outcome,
        Err(Error::ModelProviderLoginRejected { detail })
            if detail.starts_with("the virtual machine did not start")
    ));
}

#[tokio::test]
async fn cancel_ends_the_start_and_a_late_machine_is_discarded() -> Result<()> {
    let (cancel, mut asked) = watch::channel(false);
    let (release, released) = oneshot::channel::<()>();
    let (discard, discarded) = oneshot::channel::<()>();
    let late = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&late);
    cancel.send(true).map_err(|_| Error::ModelProviderLoginFailed)?;

    let outcome = started_in_time(
        &mut asked,
        async move { released.await.map_err(|_| Error::ModelProviderLoginFailed) },
        move |()| async move {
            seen.store(true, Ordering::SeqCst);
            assert!(discard.send(()).is_ok());
        },
    )
    .await?;

    assert!(outcome.is_none());
    release.send(()).map_err(|()| Error::ModelProviderLoginFailed)?;
    discarded.await.map_err(|_| Error::ModelProviderLoginFailed)?;
    assert!(late.load(Ordering::SeqCst));
    Ok(())
}

#[test]
fn a_code_that_never_came_is_said_in_plain_words() {
    let said = "Error: login timed out after 5m0s waiting for authorization code";
    let refused = program_refusal(
        AccountToolKind::Antigravity,
        "agy login ended with exit code 1",
        said,
        &[],
    );

    assert!(matches!(
        refused,
        Error::ModelProviderLoginRejected { detail }
            if detail == "Google's code did not arrive within 5 minutes"
    ));
}

#[test]
fn only_the_sign_in_page_of_the_vendor_is_opened() {
    let opened = [
        (AccountToolKind::Antigravity, "https://accounts.google.com/o/oauth2/auth?state=1"),
        (AccountToolKind::ClaudeCode, "https://claude.com/cai/oauth/authorize?code=true"),
        (AccountToolKind::ClaudeCode, "https://claude.ai/oauth/authorize?code=true"),
        (AccountToolKind::Codex, "https://auth.openai.com/codex/device"),
    ];
    let refused = [
        (AccountToolKind::Antigravity, "https://accounts.google.com/Logout?continue=1"),
        (AccountToolKind::Antigravity, "https://accounts.google.com/o/oauth2/../../Logout"),
        (AccountToolKind::ClaudeCode, "https://claude.com.example.com/cai/oauth/authorize"),
        (AccountToolKind::ClaudeCode, "https://claude.com:8443/cai/oauth/authorize"),
        (AccountToolKind::ClaudeCode, "https://claude.ai@example.com/oauth/authorize"),
        (AccountToolKind::ClaudeCode, "http://claude.ai/oauth/authorize"),
        (AccountToolKind::Codex, "https://someone@auth.openai.com/codex/device"),
        (AccountToolKind::Codex, "https://auth.openai.com/codex/devices"),
        (AccountToolKind::Codex, "https://claude.ai/oauth/authorize"),
    ];

    for (tool, address) in opened {
        assert_eq!(sign_in_url(tool, &format!("Open {address}\n")).as_deref(), Some(address));
        assert_eq!(sign_in_url(tool, address), None, "{address} may still be incomplete");
    }
    for (tool, address) in refused {
        assert_eq!(sign_in_url(tool, &format!("Open {address}\n")), None, "{address}");
    }
}

#[test]
fn the_device_code_is_read_once_its_line_is_complete() {
    let address = "1. Open this link\n   https://auth.openai.com/codex/device\n";
    let asked = format!("WRONG-CODE\n{address}\n2. Enter this one-time code\n   ABCD-12");

    assert_eq!(device_code(&asked), None);
    assert_eq!(device_code(&format!("{asked}345")), None);
    assert_eq!(device_code(&format!("{asked}345\n")).as_deref(), Some("ABCD-12345"));
    assert_eq!(device_code(&format!("{address}abcd-12345\nAB-12345\n")), None);
}

#[test]
fn a_pasted_code_is_one_short_line_and_codex_takes_none() {
    let accepted = |tool, code: &str| checked_code(tool, code).ok();

    assert_eq!(accepted(AccountToolKind::ClaudeCode, " a#b \n").as_deref(), Some("a#b\n"));
    assert_eq!(accepted(AccountToolKind::ClaudeCode, "a\nb"), None);
    assert_eq!(accepted(AccountToolKind::ClaudeCode, "a b"), None);
    assert!(accepted(AccountToolKind::ClaudeCode, &"a".repeat(1_024)).is_some());
    assert_eq!(accepted(AccountToolKind::ClaudeCode, &"a".repeat(1_025)), None);
    assert_eq!(accepted(AccountToolKind::Codex, "ABCD-12345"), None);
}

#[tokio::test]
async fn earlier_copies_of_a_sign_in_are_deleted_once_and_the_account_is_named() {
    let root = tempfile::tempdir().expect("root");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let profile = AccountProfile {
        id: AccountId::try_from("00000000-0000-0000-0000-000000000001".to_owned()).expect("ID"),
        tool: AccountToolKind::Codex,
        label: "Work".to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: 1,
        updated_at_unix_seconds: 1,
    };
    let profiles = root.path().join("profiles");
    let directory = profiles.join(profile.directory_name());
    std::fs::create_dir_all(directory.join(".gitvane-staging-1")).expect("staging");
    for name in [".gitvane-auth.json", ".gitvane-auth.lock", "auth.json", ".credentials.json"] {
        std::fs::write(directory.join(name), b"fixture").expect("file");
    }
    let (_, revision) = store.load_configured_account_registry_revision().expect("revision");
    store
        .mutate_configured_account_registry(revision, store::AccountRegistryMutation::Add(profile))
        .expect("account");

    let first = delete_old_copies(Arc::clone(&store), profiles.clone()).await.expect("first");
    let second = delete_old_copies(store, profiles).await.expect("second");

    assert_eq!(first, ["Work"]);
    assert!(second.is_empty());
    let mut left: Vec<_> = std::fs::read_dir(&directory)
        .expect("directory")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    left.sort();
    assert_eq!(left, [".credentials.json", "auth.json"]);
}

#[test]
fn a_refused_code_is_said_in_plain_words() {
    let said = "Error: token exchange failed: oauth2: \"invalid_grant\" \"Malformed auth code.\"";
    let refused = program_refusal(
        AccountToolKind::Antigravity,
        "agy login ended with exit code 1",
        said,
        &[],
    );

    assert!(matches!(
        refused,
        Error::ModelProviderLoginRejected { detail } if detail == "Google did not accept the code"
    ));
}

#[test]
fn a_sign_in_missing_on_the_second_machine_is_said_in_plain_words() {
    let said = "Error: not signed in; run 'antigravity login' to sign in\n";

    assert!(matches!(
        status_refusal(AccountToolKind::Antigravity, 1, said, &[]),
        Error::ModelProviderLoginRejected { detail }
            if detail == "Google accepted the code, but the sign-in could not be stored"
    ));
    assert!(matches!(
        status_refusal(AccountToolKind::Antigravity, 1, "Error: could not verify saved credentials\n", &[]),
        Error::ModelProviderLoginRejected { detail }
            if detail.starts_with("Google accepted the code, but the sign-in could not be checked")
    ));
}

#[test]
fn the_offered_plans_are_read_once_the_question_is_complete() {
    let listed = "Select a plan for a@example.com:\r\n  1. free-tier\r\n";
    let question = "  2. \u{1b}[1mg1-pro-tier\u{1b}[0m\r\n  3. x\u{7}y\r\nEnter plan number (1-";

    assert_eq!(offered_plans(listed), None);
    assert_eq!(offered_plans(&format!("{listed}{question}")), None);
    assert_eq!(offered_plans(&format!("{listed}{question}3")), None);
    assert_eq!(
        offered_plans(&format!("{listed}{question}3, or q to cancel): ")),
        Some(vec!["free-tier".to_owned(), "g1-pro-tier".to_owned(), "xy".to_owned()])
    );
}

#[test]
fn a_plan_name_is_cut_and_a_missing_one_stays_empty() {
    let long = "n".repeat(500);
    let asked = format!("  1. {long}\nEnter plan number (1-2, or q to cancel): ");

    let plans = offered_plans(&asked);

    assert_eq!(plans, Some(vec!["n".repeat(160), String::new()]));
    assert_eq!(offered_plans("Enter plan number (1-9999, or q to cancel): "), None);
}

#[test]
fn a_plan_name_loses_returns_and_marks_that_hide_or_reorder_text() {
    let hidden = "\r\u{200b}\u{200e}\u{200f}\u{202a}\u{202e}\u{2066}\u{2069}\u{feff}";
    let asked = format!("  1. free{hidden}-tier\r\n  2. pro\r\nEnter plan number (1-2, or q): ");

    assert_eq!(offered_plans(&asked), Some(vec!["free-tier".to_owned(), "pro".to_owned()]));
}
