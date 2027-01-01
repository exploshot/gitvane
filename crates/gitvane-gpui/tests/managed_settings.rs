use providers::transport::SpendCaller;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::provider_accounts::{SavedAccount, SavedAccountUnavailable, SavedAccounts};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::remote_consent::DeploymentConsentService;
use gitvane_core::remote_reopen::{
    RemoteSession, RemoteSessionConnector, SessionFuture, SessionRemoteReopener,
};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    ACCOUNT_CANCEL_ID, ACCOUNT_CONNECT_SELECTOR, ACCOUNT_OPEN_ID, ACCOUNT_SIGN_IN_SELECTOR,
    account_tab_id, managed_row_selector,
};
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    AccountAction, AccountField, AccountForm, AccountRequest, FeedbackField, FeedbackForm,
    IntegrationKind, Listing, ManagedCommand, ManagedDetail, ManagedPage, ManagedRow, ManagedState,
    RepositoryData, RepositoryTarget, SettingsDestination, about_rows, git_account_rows,
    repository_engine_rows, token_expiry_warning,
};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::views::SettingsView;
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::{CredentialStoreUnavailableReason, RemoteConnectError};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderTokenKind,
};
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::settings_schema::SETTING_DESCRIPTORS;
use shared_types::{RemoteEntry, StoreIdentity, SubmoduleListing, SubtreeListing};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::DashboardSession;

use crate::click_support::click;
use crate::support::bounds;

const SETTLE_ATTEMPTS: usize = 200;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);
const SEEDED_LOGIN: &str = "seeded-login";
const SECRET_WORDS: [&str; 4] = ["token", "secret", "password", "credential"];
const REJECTED_ACCOUNT: &str = "not a valid account id";
const KEY_ESCAPE: &str = "escape";
const ORIGIN: &str = "origin";
const MAIN: &str = "main";
const REPOSITORY_INFO_ROWS: usize = 3;
const PUSH_OUTCOME_IDS: [&str; 4] = [
    "engine-update-pushed",
    "engine-update-local",
    "engine-update-advertised",
    "engine-update-remote-oid",
];
const FETCH_AND_PUSH: usize = 2;
const GIT_IDENTITY: [&str; 4] =
    ["-c", "user.name=settings-test", "-c", "user.email=settings-test@example.test"];

struct NoConnector;

impl RemoteSessionConnector for NoConnector {
    fn connect(&self, _intent: RemoteConnectIntent) -> SessionFuture<'_, Arc<dyn RemoteSession>> {
        Box::pin(async { Err(RemoteConnectError::Cancelled) })
    }
}

struct Fixture {
    directory: tempfile::TempDir,
    tokio: Runtime,
    session: Arc<DashboardSession>,
    view: Entity<SettingsView>,
    messages: Entity<MessageCentre>,
    jobs: Entity<BackgroundJobs>,
}

fn mount(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    let store = Arc::new(store::open_app_sql_store(&data_dir).expect("store"));
    let cache = Arc::new(store::open_gui_cache_store(&data_dir).expect("cache"));
    let tokio = Runtime::new().expect("tokio runtime");
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
    let consent = Arc::new(DeploymentConsentService::new(
        Arc::clone(&store),
        Vec::new(),
        None,
        store::DurableGrantee::Gui,
    ));
    let remote = Arc::new(RemoteRuntime::with_reopener(
        tokio.handle().clone(),
        consent,
        Arc::new(SessionRemoteReopener::new(Arc::new(NoConnector))),
        Arc::new(|_| Box::pin(async { Err(shared_errors::Error::RemoteSessionUnavailable) })),
        None,
    ));
    let session = crate::support::open_session(&tokio, Arc::clone(&store));
    let engine =
        RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session)).with_remote(remote);
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data_dir,
    )
    .with_engine(engine)
    .with_cache(cache)
    .with_gitvane_account();
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        let jobs = jobs.clone();
        move |_, cx| {
            let mut view = SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx);
            view.attach_managed(backend, cx);
            view
        }
    });
    (Fixture { directory, tokio, session, view, messages, jobs }, window_cx)
}

fn settle(cx: &mut VisualTestContext, done: impl Fn(&mut VisualTestContext) -> bool) -> bool {
    cx.executor().allow_parking();
    for _ in 0..SETTLE_ATTEMPTS {
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        std::thread::sleep(SETTLE_PAUSE);
    }
    false
}

fn summaries(fixture: &Fixture, cx: &mut VisualTestContext) -> Vec<String> {
    fixture.messages.read_with(cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
    })
}

fn loaded_rows(fixture: &Fixture, cx: &mut VisualTestContext) -> Option<usize> {
    fixture.view.read_with(cx, |view, _| match view.managed_state() {
        Some(ManagedState::Loaded(rows)) => Some(rows.len()),
        _ => None,
    })
}

#[gpui::test]
fn rejected_account_mutation_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = ManagedCommand::SetModelEnabled {
        account: REJECTED_ACCOUNT.to_owned(),
        enabled: true,
        revision: String::new(),
    };
    fixture.view.update(window_cx, |view, cx| view.run_managed(command, cx));
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::MANAGED_MUTATION_FAILED.to_owned()]);
}

fn about_identity_rows() -> Vec<ManagedRow> {
    let identity = StoreIdentity {
        file_name: "cache.redb".to_owned(),
        schema_version: 14,
        commit_graph_cache_rows: 1,
        worktree_view_state_rows: 2,
        app_settings_rows: 3,
        workspace_session_rows: 4,
    };
    about_rows(
        copy::APPLICATION_NAME.as_str(),
        "1.0.0",
        Path::new("data"),
        Path::new("settings.toml"),
        &identity,
    )
}

fn provider_account(id: &str) -> ProviderAccount {
    ProviderAccount {
        connection_id: id.to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: id.to_owned(),
        login: SEEDED_LOGIN.to_owned(),
        api_origin: "https://api.example.test".to_owned(),
        web_origin: "https://example.test".to_owned(),
        server_version: None,
    }
}

fn unavailable_account(
    reason: Option<CredentialStoreUnavailableReason>,
) -> SavedAccountUnavailable {
    SavedAccountUnavailable {
        connection_id: "three".to_owned(),
        detail: LOCKED_DETAIL.to_owned(),
        credential_store_reason: reason,
    }
}

fn seeded_accounts() -> SavedAccounts {
    let account = provider_account;
    SavedAccounts {
        accounts: vec![
            SavedAccount {
                account: account("one"),
                compatibility: None,
                token_kind: ProviderTokenKind::PersonalAccess,
            },
            SavedAccount {
                account: account("two"),
                compatibility: None,
                token_kind: ProviderTokenKind::OAuth,
            },
        ],
        unavailable: vec![unavailable_account(None)],
    }
}

fn exposed_text(row: &ManagedRow) -> String {
    let detail = match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::COMMON_NOT_SET.to_owned(),
    };
    let actions: Vec<String> =
        row.actions.iter().map(|action| format!("{} {:?}", action.label, action.command)).collect();
    format!("{} {} {} {}", row.id, row.title, detail, actions.join(" ")).to_lowercase()
}

#[test]
fn no_secret_value_is_reachable_from_managed_rows_or_the_settings_file() {
    let seeded = seeded_accounts();
    let seeded_count = seeded.accounts.len() + seeded.unavailable.len();
    let account_rows = git_account_rows(&seeded);
    assert_eq!(account_rows.len(), seeded_count);
    let rows: Vec<ManagedRow> = account_rows.into_iter().chain(about_identity_rows()).collect();
    let allowed = [copy::TOKEN_PERSONAL.as_str(), copy::COMMON_UNAVAILABLE_2.as_str()];
    let row_offenders: Vec<&str> = rows
        .iter()
        .filter(|row| {
            let text = allowed
                .iter()
                .fold(exposed_text(row), |text, phrase| text.replace(&phrase.to_lowercase(), ""));
            SECRET_WORDS.iter().any(|word| text.contains(word))
        })
        .map(|row| row.id.as_str())
        .collect();
    assert!(row_offenders.is_empty(), "{row_offenders:?}");
    assert!(!SETTING_DESCRIPTORS.is_empty());
    let offenders: Vec<&str> = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| {
            let text =
                format!("{} {}", descriptor.id.key(), copy::setting_copy(descriptor.id).label)
                    .to_lowercase();
            SECRET_WORDS.iter().any(|word| text.contains(word))
        })
        .map(|descriptor| descriptor.id.key())
        .collect();
    assert!(offenders.is_empty(), "{offenders:?}");
}

fn git(directory: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(directory)
        .args(GIT_IDENTITY)
        .args(arguments)
        .output()
        .expect("git");
    assert!(output.status.success(), "{arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn commit(directory: &Path, message: &str) {
    git(directory, &["commit", "--allow-empty", "-m", message]);
}

struct Repositories {
    work: PathBuf,
    bare: PathBuf,
}

fn repositories(fixture: &Fixture) -> Repositories {
    let work = fixture.directory.path().join("work");
    let bare = fixture.directory.path().join("remote.git");
    std::fs::create_dir_all(&work).expect("work");
    std::fs::create_dir_all(&bare).expect("bare");
    git(&bare, &["init", "--bare", "-b", MAIN]);
    git(&work, &["init", "-b", MAIN]);
    git(&work, &["remote", "add", ORIGIN, &bare.display().to_string()]);
    commit(&work, "first");
    let granted = fixture
        .tokio
        .block_on(fixture.session.open_repository(work.clone()))
        .expect("granted repository");
    Repositories { work: granted, bare }
}

fn show_engine(
    fixture: &Fixture,
    repository: &Path,
    cx: &mut VisualTestContext,
) -> Vec<ManagedRow> {
    fixture.view.update(cx, |view, cx| {
        view.set_repository(Some(repository.to_path_buf()), cx);
        view.open_at(SettingsDestination::Repository, cx);
        view.select_managed(ManagedPage::EngineRemotes, cx)
    });
    assert!(settle(cx, |cx| loaded_rows(fixture, cx).is_some()));
    loaded(fixture, cx)
}

fn loaded(fixture: &Fixture, cx: &mut VisualTestContext) -> Vec<ManagedRow> {
    fixture.view.read_with(cx, |view, _| match view.managed_state() {
        Some(ManagedState::Loaded(rows)) => rows.clone(),
        _ => Vec::new(),
    })
}

fn remote_row(rows: &[ManagedRow]) -> &ManagedRow {
    rows.iter().find(|row| row.title == ORIGIN).expect("origin row")
}

fn assert_push_unavailable(row: &ManagedRow) {
    assert_eq!(row.actions.len(), FETCH_AND_PUSH);
    let reasons: Vec<_> = row.actions.iter().map(|action| action.unavailable).collect();
    assert_eq!(reasons, [None, Some(copy::COMMAND_NO_BRANCH_PUSH.as_str())]);
}

#[test]
fn engine_rows_disable_push_on_a_detached_head() {
    let remotes = vec![RemoteEntry {
        name: ORIGIN.to_owned(),
        sanitized_url: "https://example.test/repo.git".to_owned(),
        for_pull_request: false,
    }];
    let detached = RepositoryData {
        trunk: Listing::Listed("main".to_owned()),
        common_directory: Some(std::path::PathBuf::from("/repo/.git")),
        branches: Vec::new(),
        tags: Listing::Listed(Vec::new()),
        remotes,
        fetch_status: Listing::Listed(Default::default()),
        stashes: Vec::new(),
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
            address_base: None,
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: Vec::new(),
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
        open_sequence: None,
        waiting_step: Listing::Listed(None),
        bisect_states: Vec::new(),
    };
    let rows = repository_engine_rows(Some((Path::new("/work/repo"), &detached)));
    assert_eq!(rows.len(), REPOSITORY_INFO_ROWS + detached.remotes.len());
    assert_push_unavailable(remote_row(&rows));
}

#[gpui::test]
fn push_runs_through_the_runtime_and_reports_the_outcome(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let repositories = repositories(&fixture);
    let rows = show_engine(&fixture, &repositories.work, window_cx);
    assert_eq!(rows.len(), REPOSITORY_INFO_ROWS + 1);
    assert_eq!(remote_row(&rows).actions.len(), FETCH_AND_PUSH);
    fixture.view.update(window_cx, |view, cx| {
        view.run_managed(ManagedCommand::Push(ORIGIN.to_owned()), cx)
    });
    assert!(settle(window_cx, |cx| {
        crate::support::draw(cx);
        !summaries(&fixture, cx).is_empty()
            && PUSH_OUTCOME_IDS
                .iter()
                .all(|id| crate::support::bounds(cx, managed_row_selector(id)).is_some())
    }));
    assert_eq!(
        git(&repositories.bare, &["rev-parse", MAIN]),
        git(&repositories.work, &["rev-parse", MAIN])
    );
    assert_eq!(summaries(&fixture, window_cx), vec![copy::push_done(MAIN, ORIGIN)]);
}

const LOCKED_DETAIL: &str = "keychain locked";

#[test]
fn account_form_demands_every_required_field_and_masks_the_token() {
    let mut form = AccountForm::default();
    assert_eq!(form.request().err(), Some(AccountField::Token));
    form.set_text(AccountField::Token, "  secret-value  ".to_owned());
    let Ok(AccountRequest::Provider(request)) = form.request() else {
        panic!("complete provider form");
    };
    assert_eq!(request.token.as_str(), "secret-value");
    assert!(request.proxy.is_none() && request.trusted_root_pem.is_none());
    assert!(AccountField::Token.masked());
    assert_eq!(AccountField::ALL.iter().filter(|field| field.masked()).count(), 1);
    form.pick_deployment(ProviderDeployment::SelfHosted);
    assert_eq!(form.request().err(), Some(AccountField::WebOrigin));
    form.set_text(AccountField::ApiOrigin, "https://api.example.test".to_owned());
    assert_eq!(form.request().err(), Some(AccountField::WebOrigin));
    form.clear_token();
    assert!(form.text(AccountField::Token).is_empty());
    let placeholders: BTreeSet<&str> =
        AccountField::ALL.iter().map(|field| field.placeholder()).collect();
    assert_eq!(placeholders.len(), AccountField::ALL.len());
    assert!(placeholders.iter().all(|placeholder| !placeholder.is_empty()));
}

#[test]
fn account_form_api_address_follows_the_web_address_until_it_is_edited() {
    let mut form = AccountForm::default();
    form.pick_deployment(ProviderDeployment::SelfHosted);
    form.set_text(AccountField::WebOrigin, "https://example.test/git/".to_owned());
    let kinds = [
        (IntegrationKind::GitHub, "https://example.test/git/api/v3"),
        (IntegrationKind::GitLab, "https://example.test/git/api/v4"),
        (IntegrationKind::Forgejo, "https://example.test/git/api/v1"),
    ];
    for (kind, api) in kinds {
        form.select_kind(kind);
        assert_eq!(form.text(AccountField::ApiOrigin), api);
    }
    let edited = "https://api.example.test/api/v1";
    form.set_text(AccountField::ApiOrigin, edited.to_owned());
    form.set_text(AccountField::WebOrigin, "https://other.example.test".to_owned());
    form.select_kind(IntegrationKind::GitLab);
    assert_eq!(form.text(AccountField::ApiOrigin), edited);
}

#[gpui::test]
fn showing_the_same_repository_again_reads_its_commit_signing_once(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let idle =
        |cx: &mut VisualTestContext| fixture.jobs.read_with(cx, |jobs, _| jobs.active_count()) == 0;
    assert!(settle(window_cx, idle));
    let seen = Rc::new(RefCell::new(BTreeSet::new()));
    let observed = Rc::clone(&seen);
    window_cx.update(|_, cx| {
        cx.observe(&fixture.jobs, move |jobs, cx| {
            let jobs = jobs.read(cx);
            let reads = jobs.running().chain(jobs.queued());
            let reads = reads.filter(|job| &*job.label == copy::JOB_LOADING_SIGNING.as_str());
            observed.borrow_mut().extend(reads.map(|job| job.id));
        })
        .detach();
    });
    let repository = fixture.directory.path().to_path_buf();
    fixture.view.update(window_cx, |view, cx| {
        view.set_repository(Some(repository.clone()), cx);
        view.set_repository(Some(repository), cx);
    });
    assert!(settle(window_cx, idle));
    assert_eq!(seen.borrow().len(), 1);
}

fn sign_in_jobs(fixture: &Fixture, cx: &mut VisualTestContext) -> Vec<JobOutcome> {
    fixture.jobs.read_with(cx, |jobs, _| {
        jobs.finished()
            .iter()
            .filter(|job| &*job.label == copy::JOB_SIGNING_IN.as_str())
            .map(|job| job.outcome)
            .collect()
    })
}

#[gpui::test]
fn second_sign_in_click_while_the_first_is_beginning_starts_no_second_attempt(
    cx: &mut TestAppContext,
) {
    let (fixture, window_cx) = mount(cx);
    let clicks = 2;
    fixture.view.update(window_cx, |view, cx| {
        for _ in 0..clicks {
            view.account_action(AccountAction::SignIn(ProviderKind::GitHub), cx);
        }
    });
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert!(settle(window_cx, |cx| fixture.jobs.read_with(cx, |jobs, _| jobs.active_count()) == 0));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::ACCOUNT_SIGN_IN_FAILED.to_owned()]);
    assert_eq!(sign_in_jobs(&fixture, window_cx), vec![JobOutcome::Failed]);
}

#[gpui::test]
fn the_account_form_is_a_dialog_that_escape_and_cancel_close(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| view.select_managed(ManagedPage::GitAccounts, cx));
    assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()));
    let shown = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        bounds(cx, ACCOUNT_CONNECT_SELECTOR.to_owned()).is_some()
    };
    assert!(!shown(window_cx));
    click(window_cx, ACCOUNT_OPEN_ID.to_owned());
    assert!(shown(window_cx));
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    assert!(!shown(window_cx));
    click(window_cx, ACCOUNT_OPEN_ID.to_owned());
    assert!(shown(window_cx));
    window_cx.simulate_keystrokes("tab");
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    assert!(!shown(window_cx));
    click(window_cx, ACCOUNT_OPEN_ID.to_owned());
    assert!(shown(window_cx));
    assert!(bounds(window_cx, ACCOUNT_SIGN_IN_SELECTOR.to_owned()).is_some());
    click(window_cx, account_tab_id(1).to_string());
    window_cx.run_until_parked();
    assert!(bounds(window_cx, ACCOUNT_SIGN_IN_SELECTOR.to_owned()).is_none());
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    assert!(!shown(window_cx));
    click(window_cx, ACCOUNT_OPEN_ID.to_owned());
    assert!(shown(window_cx));
    click(window_cx, ACCOUNT_CANCEL_ID.to_owned());
    assert!(!shown(window_cx));
}

const REMEMBERED_EMAIL: &str = "reporter@example.com";

#[test]
fn feedback_and_outbox_guards_use_error_variants_with_unrelated_wording() {
    use gitvane_core::outbox_replay::SendOutcome;
    use shared_errors::Error;

    let mut form = FeedbackForm::default();
    assert!(!form.uncertain());
    assert!(form.mark_uncertain(&Error::FeedbackDeliveryUncertain {
        detail: "receipt lost after sending".to_owned(),
    }));
    assert!(form.uncertain());
    assert!(
        !form.mark_uncertain(&Error::Validation { reason: "could not be confirmed".to_owned() })
    );
    assert!(form.uncertain());
    assert!(matches!(
        SendOutcome::from_provider_result(Err(Error::ReviewHeadChanged {
            reason: "a newer revision arrived".to_owned(),
        })),
        Ok(SendOutcome::HeadChanged)
    ));
}

fn identified_text(form: &mut FeedbackForm) -> String {
    if form.anonymous() {
        form.toggle_anonymous();
    }
    form.text(FeedbackField::Email).to_owned()
}

#[test]
fn the_feedback_email_survives_a_store_restart() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    {
        let store = store::open_app_sql_store(&data_dir).expect("store");
        let saved = workspace_runtime::operational_settings::remember_feedback_email(
            &store,
            REMEMBERED_EMAIL,
        )
        .expect("saved");
        assert_eq!(saved.feedback.last_email, REMEMBERED_EMAIL);
    }
    let reopened = store::open_app_sql_store(&data_dir).expect("reopened store");
    let settings =
        workspace_runtime::operational_settings::app_settings(&reopened).expect("settings");
    let mut form = FeedbackForm::default();
    form.remember_email(settings.feedback.last_email).expect("remembered");
    assert_eq!(identified_text(&mut form), REMEMBERED_EMAIL);
    form.clear_draft();
    assert!(!form.anonymous());
    assert_eq!(form.text(FeedbackField::Email), REMEMBERED_EMAIL);
}

#[test]
fn an_oversized_remembered_feedback_email_is_refused_not_dropped() {
    let mut form = FeedbackForm::default();
    let refused =
        form.remember_email("a".repeat(providers::feedback::FEEDBACK_MAX_EMAIL_BYTES + 1));
    assert!(refused.is_err());
    assert!(!form.has_remembered_email());
}

#[test]
fn the_anonymous_choice_survives_a_restart_and_a_sent_draft() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    {
        let store = store::open_app_sql_store(&data_dir).expect("store");
        workspace_runtime::operational_settings::remember_feedback_identified(&store, true)
            .expect("saved");
    }
    let reopened = store::open_app_sql_store(&data_dir).expect("reopened store");
    let settings =
        workspace_runtime::operational_settings::app_settings(&reopened).expect("settings");
    let mut form = FeedbackForm::default();
    form.set_anonymous(!settings.feedback.identified);
    assert!(!form.anonymous());
    form.clear_draft();
    assert!(!form.anonymous());
}

#[test]
fn an_access_token_close_to_its_end_is_warned_about() {
    let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
    let warned = |days| token_expiry_warning(today + chrono::Days::new(days), today);
    assert_eq!(warned(4), Some(copy::TOKEN_EXPIRES_SOON));
    assert_eq!(warned(0), Some(copy::TOKEN_EXPIRED));
    assert_eq!(warned(60), None);
}
