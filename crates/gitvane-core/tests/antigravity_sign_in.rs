use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitvane_core::antigravity::{
    SIGN_IN_MACHINE_LIMIT, SignInNotice, SignInStep, offered_plans, program_refusal, sign_in_url,
    started_in_time, status_refusal,
};
use gitvane_core::model_providers::{
    ModelProviderLoginPhase, ModelProviderLoginStatus, noticed_sign_in,
};
use shared_errors::{Error, Result};
use tokio::sync::{oneshot, watch};

fn running() -> ModelProviderLoginStatus {
    ModelProviderLoginStatus {
        account_id: None,
        phase: ModelProviderLoginPhase::Running,
        code: None,
        terminal_command: None,
        terminal_fallback: false,
        sign_in_url: None,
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
    let refused = program_refusal("agy login ended with exit code 1", said, &[]);

    assert!(matches!(
        refused,
        Error::ModelProviderLoginRejected { detail }
            if detail == "Google's code did not arrive within 5 minutes"
    ));
}

#[test]
fn only_the_sign_in_address_of_google_is_opened() {
    let printed = |path: &str| sign_in_url(&format!("https://accounts.google.com{path}\n"));

    assert!(printed("/o/oauth2/auth?state=1").is_some());
    assert_eq!(printed("/Logout?continue=1"), None);
    assert_eq!(printed("/o/oauth2/../../Logout"), None);
}

#[test]
fn a_refused_code_is_said_in_plain_words() {
    let said = "Error: token exchange failed: oauth2: \"invalid_grant\" \"Malformed auth code.\"";
    let refused = program_refusal("agy login ended with exit code 1", said, &[]);

    assert!(matches!(
        refused,
        Error::ModelProviderLoginRejected { detail } if detail == "Google did not accept the code"
    ));
}

#[test]
fn a_sign_in_missing_on_the_second_machine_is_said_in_plain_words() {
    let said = "Error: not signed in; run 'antigravity login' to sign in\n";

    assert!(matches!(
        status_refusal(1, said, &[]),
        Error::ModelProviderLoginRejected { detail }
            if detail == "Google accepted the code, but the sign-in could not be stored"
    ));
    assert!(matches!(
        status_refusal(1, "Error: could not verify saved credentials\n", &[]),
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
