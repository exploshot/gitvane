use std::path::{Path, PathBuf};
use std::sync::Arc;

use gitvane_core::agent_run_setup::ACCOUNT_DEFAULT_MODEL;
use gitvane_gpui::agent_run_backend::AgentRunBackend;
use gitvane_gpui::copy::MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED;
use gitvane_gpui::model::{
    AccountPreferenceQuestion, AgentStartQuestion, AgentStartQuestionModel, PendingAgentStart,
    RunAccount, account_preference_body, pool_account, review_cost_line,
};
use shared_errors::{AgentRunError, Error};
use shared_types::AgentRunId;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind, KeyAccountUse,
    RunSpendingLimit,
};
use shared_types::automatic_review::AutomaticReviewSettings;
use shared_types::model_pool_history::{ModelPoolBinding, ModelPoolObservability};
use store::AccountRegistryMutation;

const RUN_BYTE: u8 = 9;

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_BYTE; 16])
}

fn repository_path() -> PathBuf {
    PathBuf::from("/repos/started-here")
}

fn pending() -> PendingAgentStart {
    PendingAgentStart::Rerun { path: repository_path(), run_id: run_id() }
}

fn choice_required() -> Error {
    Error::AgentRun { reason: AgentRunError::ChoiceRequired { repository_id: "repo".to_owned() } }
}

const FORK_HEAD_COMMIT: &str = "abc123";

fn fork_required() -> Error {
    Error::AgentRun {
        reason: AgentRunError::ForkConfirmationRequired {
            repository_id: "repo".to_owned(),
            head_commit: FORK_HEAD_COMMIT.to_owned(),
        },
    }
}

#[test]
fn answering_the_question_saves_and_starts_exactly_once() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    assert_eq!(model.take_retry(), Some(pending()));
    assert_eq!(model.question(), None);
    assert_eq!(model.take_retry(), None);
}

#[test]
fn cancel_starts_nothing() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    model.cancel();
    assert_eq!(model.question(), None);
    assert_eq!(model.take_retry(), None);
}

#[test]
fn pending_path_stays_the_refused_starts_path() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    assert_eq!(model.pending_path(), Some(repository_path().as_path()));
    let other = Path::new("/repos/switched-to-while-waiting");
    assert_ne!(model.pending_path(), Some(other));
}

#[test]
fn a_retry_can_still_be_asked_the_next_different_question() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    let retry = model.take_retry().expect("choice answered");
    assert!(model.offer(retry, &fork_required()));
    assert_eq!(
        model.question(),
        Some(&AgentStartQuestion::Fork { head_commit: FORK_HEAD_COMMIT.to_owned() })
    );
}

#[test]
fn the_same_question_never_loops_after_it_was_just_answered() {
    let mut model = AgentStartQuestionModel::default();
    assert!(model.offer(pending(), &choice_required()));
    let retry = model.take_retry().expect("choice answered");
    assert!(!model.offer(retry.clone(), &choice_required()));
    assert_eq!(model.question(), None);
    assert!(model.offer(retry, &choice_required()));
}

const SUBSCRIPTION_ACCOUNT_ID: &str = "00000000-0000-0000-0000-0000000000a1";
const KEY_ACCOUNT_ID: &str = "00000000-0000-0000-0000-0000000000a2";
const ACCOUNT_TIMESTAMP: i64 = 1;

fn account_id(value: &str) -> AccountId {
    AccountId::try_from(value.to_owned()).expect("valid account id")
}

fn profile(id: AccountId, credential: AccountCredentialReference) -> AccountProfile {
    AccountProfile {
        id,
        tool: AccountToolKind::ClaudeCode,
        label: "account".to_owned(),
        credential,
        enabled: true,
        concurrency_cap: 1,
        key_account_use: KeyAccountUse::Unasked,
        run_limit: None,
        created_at_unix_seconds: ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: ACCOUNT_TIMESTAMP,
    }
}

fn seed(store: &store::SqlStore, account: AccountProfile) {
    let (_, revision) = store.load_configured_account_registry_revision().expect("revision");
    store
        .mutate_configured_account_registry(revision, AccountRegistryMutation::Add(account))
        .expect("account added");
}

#[tokio::test]
async fn answering_the_account_preference_question_moves_only_the_chosen_account() {
    let directory = tempfile::tempdir().expect("scratch directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("sql store"));
    let subscription_id = account_id(SUBSCRIPTION_ACCOUNT_ID);
    let key_account_id = account_id(KEY_ACCOUNT_ID);
    seed(&store, profile(subscription_id.clone(), AccountCredentialReference::SubscriptionProfile));
    seed(
        &store,
        profile(
            key_account_id.clone(),
            AccountCredentialReference::ApiKey { handle: "keychain:test-key-account".to_owned() },
        ),
    );

    let backend = AgentRunBackend::new(tokio::runtime::Handle::current(), Arc::clone(&store), None);
    let question = backend
        .account_preference_question()
        .await
        .expect("question loaded")
        .expect("a question is asked");
    let asked: Vec<AccountId> =
        question.key_accounts.into_iter().map(|account| account.id).collect();
    assert_eq!(asked, vec![key_account_id.clone()]);
    assert!(question.has_subscription);

    backend.set_account_preference(asked, KeyAccountUse::First).await.expect("preference saved");

    let registry = store.load_configured_account_registry().expect("registry reloaded");
    let accounts = registry.accounts();
    let chosen = accounts.iter().find(|account| account.id == key_account_id).expect("key account");
    assert_eq!(chosen.key_account_use, KeyAccountUse::First);
    let subscription = accounts
        .iter()
        .find(|account| account.id == subscription_id)
        .expect("subscription account");
    assert_eq!(subscription.key_account_use, KeyAccountUse::Unasked);

    assert_eq!(
        backend.account_preference_question().await.expect("question loaded again"),
        None,
        "answering the question once must not ask again for the same account"
    );
}

#[test]
fn the_key_question_and_the_review_setting_name_the_amounts() {
    let account = RunAccount {
        id: account_id(KEY_ACCOUNT_ID),
        name: "Work key".to_owned(),
        plain_name: "Work key".to_owned(),
        limit: Some(RunSpendingLimit::UsdCents(250)),
        automatic: true,
        person_only: false,
    };
    let body = account_preference_body(&AccountPreferenceQuestion {
        key_accounts: vec![account.clone()],
        has_subscription: false,
    });
    assert!(body.contains("Work key: at most $2.50 per run."), "{body}");
    assert!(body.contains("no total limit over several runs"), "{body}");
    let settings = AutomaticReviewSettings { daily_limit: 7, ..AutomaticReviewSettings::off() };
    let line = review_cost_line(&settings, &[account]);
    assert!(line.starts_with("At most 14 agent runs a day"), "{line}");
    assert!(line.ends_with("Work key: at most $2.50 per run."), "{line}");
}

#[test]
fn the_run_header_names_the_program_once_and_no_unchosen_model() {
    let id = account_id(KEY_ACCOUNT_ID);
    let profile = AccountProfile {
        tool: AccountToolKind::Antigravity,
        label: "Antigravity".to_owned(),
        ..profile(id.clone(), AccountCredentialReference::SubscriptionProfile)
    };
    let account = RunAccount::of(&profile, Some(MODEL_ANTIGRAVITY_DOWNLOAD_REQUIRED.as_str()))
        .expect("run account");
    let binding = ModelPoolBinding {
        run_id: run_id(),
        account_id: id,
        generation: 1,
        lane: None,
        vendor: None,
        model: Some(ACCOUNT_DEFAULT_MODEL.to_owned()),
        version: None,
        taken_at_ms: None,
        released_at_ms: None,
        limit_signal: None,
        limit_outcome: None,
    };
    let pool = ModelPoolObservability::Available {
        bindings: vec![binding],
        accounts: Vec::new(),
        capacity: Vec::new(),
    };
    assert_eq!(pool_account(&pool, &[account]).as_deref(), Some("Antigravity"));
}
