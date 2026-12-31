use std::time::Instant;

use gitvane_core::antigravity::AntigravityAvailability;
use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderLoginPhase,
    ModelProviderLoginStatus, ModelProviderSnapshot, SignInPlace,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::{
    ManagedCommand, ModelLogin, SignInAction, SignInPhase, SignInPrompt, model_provider_rows,
};
use shared_types::account_registry::{AccountToolKind, KeyAccountUse, LoginEmail};

const PAGE: &str = "https://claude.com/cai/oauth/authorize";

const ACCOUNT: &str = "account";

fn snapshot(accounts: Vec<ModelProviderAccount>) -> ModelProviderSnapshot {
    ModelProviderSnapshot {
        revision: String::new(),
        accounts,
        available_capacity: 0,
        cooling_capacity: 0,
        claude_available: Some(true),
        codex_available: Some(true),
        antigravity: AntigravityAvailability::Ready,
        antigravity_terms_confirmed: true,
    }
}

fn account() -> ModelProviderAccount {
    ModelProviderAccount {
        id: ACCOUNT.to_owned(),
        tool: AccountToolKind::ClaudeCode,
        label: "Claude Code".to_owned(),
        lane: ModelProviderLane::Subscription,
        enabled: true,
        concurrency_cap: 1,
        model_families: Vec::new(),
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::SignedOut,
        on_this_computer: Some(ModelProviderAvailability::SignedOut),
        vm_sign_ins: Some(0),
        vm_sign_ins_in_use: 0,
        login_command: None,
        login_email: LoginEmail::Absent,
        automatic_use: false,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        service_url: None,
        model: None,
        key_check: None,
        key_refusal: None,
    }
}

fn waiting() -> ModelLogin {
    ModelLogin {
        account_id: ACCOUNT.to_owned(),
        tool: AccountToolKind::ClaudeCode,
        new_account: true,
        place: SignInPlace::VirtualMachine { another: false },
        terminal_fallback: false,
        sign_in_url: None,
        sign_in_step: None,
        page_url: Some(PAGE.to_owned()),
    }
}

#[test]
fn a_waiting_sign_in_offers_the_page_once_the_address_is_known() {
    let rows = model_provider_rows(&snapshot(Vec::new()), &[waiting()]).expect("rows");
    let offered = rows
        .iter()
        .flat_map(|row| &row.actions)
        .filter(|action| action.label == copy::MODEL_ACTION_OPEN_SIGN_IN.as_str())
        .map(|action| &action.command)
        .collect::<Vec<_>>();
    assert_eq!(offered, [&ManagedCommand::OpenLink(PAGE.to_owned())]);
}

#[test]
fn only_a_new_sign_in_keeps_its_account_off_the_list() {
    for (new_account, listed) in [(true, false), (false, true)] {
        let login = ModelLogin { new_account, ..waiting() };
        let rows = model_provider_rows(&snapshot(vec![account()]), &[login]).expect("rows");
        assert_eq!(rows.iter().any(|row| row.id == ACCOUNT), listed);
    }
}

const ADDRESS: &str = "https://accounts.google.com/o/oauth2/auth?state=1";

fn login_status(address: Option<&str>) -> ModelProviderLoginStatus {
    ModelProviderLoginStatus {
        account_id: Some(ACCOUNT.to_owned()),
        phase: ModelProviderLoginPhase::Running,
        code: None,
        device_code: None,
        terminal_command: None,
        terminal_fallback: false,
        sign_in_url: address.map(str::to_owned),
        sign_in_step: None,
        plans: Vec::new(),
        page_url: None,
        page_failed: false,
        failure: None,
    }
}

fn connect() -> ManagedCommand {
    ManagedCommand::ConnectModel(AccountToolKind::Antigravity)
}

fn asked(now: Instant) -> SignInPrompt {
    let mut prompt = SignInPrompt::default();
    prompt.follow(&connect(), &login_status(Some(ADDRESS)), now);
    prompt
}

#[test]
fn the_window_sends_one_code_and_locks_while_it_is_checked() {
    let now = Instant::now();
    let mut prompt = SignInPrompt::default();
    prompt.follow(&connect(), &login_status(None), now);
    assert!(prompt.view(now).is_none());

    prompt.follow(&connect(), &login_status(Some(ADDRESS)), now);
    assert_eq!(prompt.view(now).map(|view| view.minutes_left), Some(5));
    prompt.act(SignInAction::Edit(" first ".to_owned().into()));
    assert_eq!(
        prompt.act(SignInAction::Send),
        Some(ManagedCommand::SubmitModelCode {
            account: ACCOUNT.to_owned(),
            code: "first".to_owned().into()
        })
    );
    prompt.follow(&connect(), &login_status(Some(ADDRESS)), now);
    prompt.act(SignInAction::Edit("second".to_owned().into()));
    assert_eq!(prompt.act(SignInAction::Send), None);
    assert_eq!(
        prompt.view(now).map(|view| (view.code, view.phase)),
        Some(("", SignInPhase::Checking))
    );
    prompt.finish(ACCOUNT, false);
    assert!(prompt.view(now).is_none());
}

#[test]
fn closing_cancels_and_an_ended_sign_in_restarts() {
    let now = Instant::now();
    let mut open = asked(now);
    assert_eq!(
        open.act(SignInAction::Close),
        Some(ManagedCommand::CancelModelLogin(ACCOUNT.to_owned()))
    );

    let mut ended = asked(now);
    ended.finish(ACCOUNT, true);
    assert_eq!(ended.view(now).map(|view| view.phase), Some(SignInPhase::Ended));
    assert_eq!(ended.act(SignInAction::Restart), Some(connect()));
    assert!(ended.view(now).is_none());
}

#[test]
fn another_sign_in_neither_ends_nor_replaces_the_window() {
    let now = Instant::now();
    let mut prompt = asked(now);
    prompt.act(SignInAction::Edit("typed".to_owned().into()));
    let other = ModelProviderLoginStatus {
        account_id: Some("other".to_owned()),
        ..login_status(Some("https://accounts.google.com/o/oauth2/auth?state=2"))
    };

    prompt.follow(&connect(), &other, now);
    prompt.finish("other", true);
    prompt.finish("other", false);

    let view = prompt.view(now).expect("window");
    assert_eq!((view.code, view.phase), ("typed", SignInPhase::Waiting));
}

#[test]
fn a_cancelled_window_stays_closed_while_the_sign_in_stops() {
    let now = Instant::now();
    let mut prompt = asked(now);
    assert!(prompt.act(SignInAction::Close).is_some());

    prompt.follow(&connect(), &login_status(Some(ADDRESS)), now);

    assert!(prompt.view(now).is_none());
}

#[test]
fn a_refused_code_stays_in_the_field_and_is_not_printed() {
    let now = Instant::now();
    let mut prompt = asked(now);
    prompt.act(SignInAction::Edit("two words".to_owned().into()));

    let command = prompt.act(SignInAction::Send).expect("the core reports it");

    assert!(!format!("{command:?} {prompt:?}").contains("two words"));
    assert_eq!(
        prompt.view(now).map(|view| (view.code, view.phase)),
        Some(("two words", SignInPhase::Waiting))
    );
}

#[test]
fn several_plans_are_offered_and_the_picked_number_is_sent() {
    let now = Instant::now();
    let mut prompt = asked(now);
    prompt.act(SignInAction::Edit("code".to_owned().into()));
    assert!(prompt.act(SignInAction::Send).is_some());
    let offered = ModelProviderLoginStatus {
        plans: vec!["free-tier".to_owned(), "g1-pro-tier".to_owned()],
        ..login_status(Some(ADDRESS))
    };
    prompt.follow(&connect(), &offered, now);
    assert_eq!(prompt.view(now).map(|view| view.phase), Some(SignInPhase::Choosing));
    assert_eq!(prompt.act(SignInAction::Send), None);

    prompt.act(SignInAction::Pick(2));
    prompt.act(SignInAction::Pick(1));

    assert_eq!(
        prompt.act(SignInAction::Send),
        Some(ManagedCommand::SubmitModelCode {
            account: ACCOUNT.to_owned(),
            code: "2".to_owned().into()
        })
    );
    prompt.follow(&connect(), &offered, now);
    assert_eq!(prompt.view(now).map(|view| view.phase), Some(SignInPhase::Checking));
}

#[test]
fn the_window_checks_a_code_against_the_tool_that_asked() {
    let long = "c".repeat(2_000);
    for (tool, phase) in [
        (AccountToolKind::ClaudeCode, SignInPhase::Waiting),
        (AccountToolKind::Antigravity, SignInPhase::Checking),
    ] {
        let now = Instant::now();
        let mut prompt = SignInPrompt::default();
        prompt.follow(&ManagedCommand::ConnectModel(tool), &login_status(Some(ADDRESS)), now);
        prompt.act(SignInAction::Edit(long.clone().into()));

        assert!(prompt.act(SignInAction::Send).is_some());
        assert_eq!(prompt.view(now).map(|view| view.phase), Some(phase));
    }
}
