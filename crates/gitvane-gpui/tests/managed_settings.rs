use providers::transport::SpendCaller;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::model_providers::{
    ModelProviderAccount, ModelProviderAvailability, ModelProviderLane, ModelProviderLoginPhase,
    ModelProviderLoginStatus, ModelProviderSnapshot,
};
use gitvane_core::provider_accounts::{SavedAccount, SavedAccountUnavailable, SavedAccounts};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::remote_consent::DeploymentConsentService;
use gitvane_core::remote_reopen::{
    RemoteSession, RemoteSessionConnector, SessionFuture, SessionRemoteReopener,
};
use gitvane_gpui::copy;
use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    AccountAction, AccountField, AccountForm, AccountRequest, FeedbackField, FeedbackForm,
    LayerField, LayerForm, Listing, ManagedCommand, ManagedDetail, ManagedPage, ManagedRow,
    ManagedState, ModelBusy, RepositoryData, RepositoryTarget, SettingsDestination,
    SignInAvailability, about_rows, agent_status_rows, cli_gate, consent_rows, git_account_rows,
    guest_layer_rows, layer_rows, model_provider_rows, repository_engine_rows,
};
use gitvane_gpui::remote::RemoteRuntime;
use gitvane_gpui::runtime::RepositoryRuntime;
use gitvane_gpui::views::{FeedbackView, SettingsView};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_errors::{CredentialStoreUnavailableReason, RemoteConnectError};
use shared_types::account_registry::AccountToolKind;
use shared_types::agent_runtime::IsolationClass;
use shared_types::provider::{
    ProviderAccount, ProviderCompatibility, ProviderCompatibilityVerdict, ProviderDeployment,
    ProviderKind, ProviderScopeProfile, ProviderTokenKind,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::remote_connect::RemoteConnectIntent;
use shared_types::remote_consent::{RemoteDeploymentConsentGrant, RemoteDeploymentConsentList};
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{AGENT_CLI_KEYS, SETTING_DESCRIPTORS, SettingCategory};
use shared_types::user_guest_layer::UserLayerStatus;
use shared_types::{
    AgentSettingsStatus, RemoteEntry, StoreIdentity, SubmoduleListing, SubtreeListing,
};
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::guest_layers::GuestLayerStatus;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotUsage;
use workspace_runtime::settings_document::{
    SettingChange, SettingDisplay, SettingEdit, SettingValue,
};
use workspace_runtime::signing_rows::SigningKey;

use crate::click_support;
use crate::support;

const SETTLE_ATTEMPTS: usize = 200;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);
const ABOUT_ROW_COUNT: usize = 11;
const STORAGE_TITLES: [&str; 5] = [
    copy::STORAGE_FILE,
    copy::STORAGE_GRAPH_ROWS,
    copy::STORAGE_VIEW_ROWS,
    copy::STORAGE_SETTINGS_ROWS,
    copy::STORAGE_SESSION_ROWS,
];
const HOME_VARIABLE: &str = "HOME";
const CHILD_TEST: &str = "managed_settings::every_managed_page_loads_child";
const SIGNING_CHILD_TEST: &str = "managed_settings::signing_edits_child";
const LOCAL_KEY: &str = "local-signing-key";
const LOCAL_LEVEL: &str = "local";
const INVALID_PROGRAM: &str = "../escape";
const SEEDED_LOGIN: &str = "seeded-login";
const SECRET_WORDS: [&str; 4] = ["token", "secret", "password", "credential"];
const REJECTED_ACCOUNT: &str = "not a valid account id";
const LAYER_NAME: &str = "tools";
const LAYER_FLAKE: &str = "nixpkgs#ripgrep";
const LAYER_DIGEST: &str = "abc123digest";
const LAYER_REVISION: &str = "rev456";
const LAYER_BYTES: u64 = 8192;
const MISSING_LAYER: &str = "layer-that-does-not-exist";
const PINNED_DIGEST: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
const SHIPPED_BYTES: u64 = 4096;
const MISSING_GRANT: &str = "grant-that-does-not-exist";
const ORIGIN: &str = "origin";
const MAIN: &str = "main";
const REPOSITORY_INFO_ROWS: usize = 3;
const PUSH_OUTCOME_ROWS: usize = 4;
const FETCH_OUTCOME_HEADER_ROWS: usize = 1;
const FETCH_AND_PUSH: usize = 2;
const GRANT_HOST: &str = "build.example.test";
const GRANT_PORT: u16 = 22;
const GRANTED_AT: i64 = 1_700_000_000;
const GRANT_SCHEMA: u16 = 1;
const AGENT_STATUS_ROW_COUNT: usize = 2;
const MCP_ADDRESS: &str = "127.0.0.1:7777";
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
    store: Arc<store::SqlStore>,
    cache: Arc<store::StoreHandle>,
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
    let session = Arc::new(
        tokio
            .block_on(async {
                DashboardSession::open(
                    Arc::clone(&store),
                    RecentRepositoryProfile::Development,
                    Arc::new(UnsupportedRemoteReopener),
                )
            })
            .expect("session"),
    );
    let engine =
        RepositoryRuntime::new(tokio.handle().clone(), Arc::clone(&session)).with_remote(remote);
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data_dir,
    )
    .with_engine(engine)
    .with_cache(Arc::clone(&cache))
    .with_gitvane_account()
    .with_agent_status_loader(Arc::new(|_, _| {
        Box::pin(async { Ok(agent_status(Some(true), Some(false), true)) })
    }))
    .with_snapshot_usage_loader(Arc::new(|_, _| {
        Box::pin(async { Ok(PullRequestSnapshotUsage { store_bytes: 0, sandbox_bytes: None }) })
    }));
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        let jobs = jobs.clone();
        let store = Arc::clone(&store);
        move |_, cx| {
            let mut view = SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx);
            view.attach_managed(backend, cx);
            view
        }
    });
    (Fixture { directory, store, cache, tokio, session, view, messages, jobs }, window_cx)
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

fn guaranteed_rows(page: ManagedPage) -> bool {
    matches!(
        page,
        ManagedPage::GuestImage
            | ManagedPage::EngineRemotes
            | ManagedPage::ModelProviders
            | ManagedPage::About
    )
}

fn run_isolated(child: &str) {
    let home = tempfile::tempdir().expect("home");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", child, "--nocapture"])
        .env(HOME_VARIABLE, home.path())
        .output()
        .expect("child");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn every_managed_page_loads_its_rows() {
    run_isolated(CHILD_TEST);
}

#[test]
fn signing_edits_persist_report_and_show_the_repository_source() {
    run_isolated(SIGNING_CHILD_TEST);
}

#[gpui::test]
#[ignore = "isolated home directory"]
fn every_managed_page_loads_child(cx: &mut TestAppContext) {
    let expected = ManagedPage::ALL.iter().filter(|page| guaranteed_rows(**page)).count();
    assert!(expected > 0 && expected < ManagedPage::ALL.len());
    let (fixture, window_cx) = mount(cx);
    let mut populated = 0;
    for page in ManagedPage::ALL {
        fixture.view.update(window_cx, |view, cx| view.select_managed(page, cx));
        assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()), "{page:?}");
        assert_eq!(fixture.view.read_with(window_cx, |view, _| view.managed_page()), Some(page));
        let rows = loaded_rows(&fixture, window_cx).expect("loaded");
        assert_eq!(rows > 0, guaranteed_rows(page), "{page:?}");
        populated += usize::from(rows > 0);
        assert!(summaries(&fixture, window_cx).is_empty(), "{page:?}");
    }
    assert_eq!(populated, expected);
}

#[gpui::test]
fn about_page_reports_identity_rows(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| view.select_managed(ManagedPage::About, cx));
    assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()));
    assert_eq!(loaded_rows(&fixture, window_cx), Some(ABOUT_ROW_COUNT));
}

fn identity(fixture: &Fixture) -> StoreIdentity {
    store::store_identity(&fixture.cache, &fixture.store).expect("identity")
}

fn detail(rows: &[ManagedRow], title: &str) -> Option<String> {
    rows.iter().find(|row| row.title == title).map(|row| match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
    })
}

#[gpui::test]
fn about_page_counts_equal_the_store_identity_and_refresh_reloads(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| view.select_managed(ManagedPage::About, cx));
    assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()));
    let expected = identity(&fixture);
    let rows = loaded(&fixture, window_cx);
    let found: Vec<&str> =
        STORAGE_TITLES.into_iter().filter(|title| detail(&rows, title).is_some()).collect();
    assert_eq!(found.len(), STORAGE_TITLES.len());
    assert!(expected.schema_version > 0 && !expected.file_name.is_empty());
    let counts = [
        (copy::STORAGE_FILE, expected.file_name.clone()),
        (copy::ABOUT_SCHEMA, expected.schema_version.to_string()),
        (copy::STORAGE_GRAPH_ROWS, expected.commit_graph_cache_rows.to_string()),
        (copy::STORAGE_VIEW_ROWS, expected.worktree_view_state_rows.to_string()),
        (copy::STORAGE_SETTINGS_ROWS, expected.app_settings_rows.to_string()),
        (copy::STORAGE_SESSION_ROWS, expected.workspace_session_rows.to_string()),
    ];
    for (title, value) in counts {
        assert_eq!(detail(&rows, title), Some(value), "{title}");
    }
    assert_eq!(detail(&rows, copy::ABOUT_NAME), Some(copy::APPLICATION_NAME.to_owned()));
    fixture.view.update(window_cx, |view, cx| view.run_managed(ManagedCommand::RefreshStorage, cx));
    assert!(settle(window_cx, |cx| {
        fixture.jobs.read_with(cx, |jobs, _| {
            jobs.finished().iter().any(|job| job.label.as_ref() == copy::JOB_REFRESHING_STORAGE)
        })
    }));
    assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx) == Some(ABOUT_ROW_COUNT)));
    assert!(summaries(&fixture, window_cx).is_empty());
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

#[gpui::test]
fn failing_layer_removal_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = ManagedCommand::RemoveLayer(MISSING_LAYER.to_owned());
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
        copy::APPLICATION_NAME,
        "1.0.0",
        Path::new("data"),
        Path::new("settings.toml"),
        &identity,
    )
}

#[test]
fn about_and_layer_rows_carry_no_actions() {
    let rows = about_identity_rows();
    assert_eq!(rows.len(), ABOUT_ROW_COUNT);
    let (refresh, passive): (Vec<_>, Vec<_>) =
        rows.iter().partition(|row| row.id == copy::STORAGE_REFRESH_ID);
    assert_eq!(refresh.len(), 1);
    assert_eq!(refresh[0].actions.len(), 1);
    assert_eq!(passive.len(), ABOUT_ROW_COUNT - 1);
    assert!(passive.iter().all(|row| row.actions.is_empty()));
    assert!(layer_rows(&[]).is_empty());
}

fn user_layer(name: &str, unverified: bool) -> UserLayerStatus {
    UserLayerStatus {
        name: name.to_owned(),
        active: false,
        installed: true,
        corrupt: false,
        incompatible: false,
        nixpkgs_revision: Some(LAYER_REVISION.to_owned()),
        sha256: Some(LAYER_DIGEST.to_owned()),
        bytes: Some(LAYER_BYTES),
        unverified,
    }
}
#[test]
fn layer_rows_show_digest_bytes_revision_and_the_unverified_state() {
    let layers = [user_layer("tools", true), user_layer("verified", false)];
    let rows = layer_rows(&layers);
    assert_eq!(rows.len(), layers.len());
    let text = exposed_text(&rows[0]);
    for field in
        [LAYER_DIGEST, LAYER_BYTES.to_string().as_str(), LAYER_REVISION, copy::LAYER_UNVERIFIED]
    {
        assert!(text.contains(&field.to_lowercase()), "{field}");
    }
    assert!(exposed_text(&rows[1]).contains(&copy::LAYER_VERIFIED.to_lowercase()));
}
#[test]
fn layer_form_builds_a_package_or_flake_request_from_its_fields() {
    let mut form = LayerForm::default();
    form.set_text(LayerField::Name, format!(" {LAYER_NAME} "));
    form.set_text(LayerField::Packages, "ripgrep   fd".to_owned());
    form.set_text(LayerField::Flake, LAYER_FLAKE.to_owned());
    assert_eq!(
        form.command(),
        ManagedCommand::BuildLayer {
            name: LAYER_NAME.to_owned(),
            packages: vec!["ripgrep".to_owned(), "fd".to_owned()],
            flake_ref: None,
        }
    );
    form.cycle_source();
    assert_eq!(form.fields(), [LayerField::Name, LayerField::Flake]);
    assert_eq!(
        form.command(),
        ManagedCommand::BuildLayer {
            name: LAYER_NAME.to_owned(),
            packages: Vec::new(),
            flake_ref: Some(LAYER_FLAKE.to_owned()),
        }
    );
}
#[gpui::test]
fn failing_layer_build_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = LayerForm::default().command();
    fixture.view.update(window_cx, |view, cx| view.run_managed(command, cx));
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::LAYER_BUILD_FAILED.to_owned()]);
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

fn saved_account(id: &str, compatibility: Option<ProviderCompatibility>) -> SavedAccount {
    SavedAccount {
        account: provider_account(id),
        compatibility,
        token_kind: ProviderTokenKind::PersonalAccess,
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
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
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
    let allowed = [copy::TOKEN_PERSONAL, copy::UNAVAILABLE_ACCOUNT];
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

fn guest_status(name: &str, installed: bool, corrupt: bool) -> GuestLayerStatus {
    GuestLayerStatus {
        name: name.to_owned(),
        installed,
        corrupt,
        fetching: false,
        sha256: None,
        bytes: None,
        version: None,
        shipped_bytes: Some(SHIPPED_BYTES),
        installed_bytes: None,
        pinned_digest: PINNED_DIGEST.to_owned(),
    }
}

fn unavailable(row: &ManagedRow, label: &str) -> Option<&'static str> {
    row.actions.iter().find(|action| action.label == label).and_then(|action| action.unavailable)
}

fn labels(row: &ManagedRow) -> Vec<&str> {
    row.actions.iter().map(|action| action.label.as_str()).collect()
}

#[test]
fn guest_layer_rows_offer_fetch_update_remove_and_the_cache_actions() {
    let statuses: Vec<GuestLayerStatus> = copy::GUEST_LAYER_LABELS
        .iter()
        .enumerate()
        .map(|(index, (name, _))| guest_status(name, index == 1, index == 2))
        .collect();
    let rows = guest_layer_rows(&statuses).expect("rows");
    assert_eq!(rows.len(), statuses.len() + 1);
    assert_eq!(labels(&rows[0]), vec![copy::GUEST_LAYER_FETCH]);
    assert_eq!(labels(&rows[1]), vec![copy::GUEST_LAYER_UPDATE, copy::ACTION_REMOVE]);
    assert_eq!(labels(&rows[2]), vec![copy::GUEST_LAYER_UPDATE, copy::ACTION_REMOVE]);
    assert_eq!(labels(&rows[3]), vec![copy::GUEST_LAYER_FETCH]);
    assert_eq!(labels(&rows[4]), vec![copy::GUEST_LAYER_FETCH]);
    let all = rows.last().expect("all row");
    assert_eq!(all.id, copy::GUEST_LAYER_ALL_ID);
    assert_eq!(
        labels(all),
        vec![copy::LAYER_REFRESH, copy::GUEST_LAYER_PRUNE, copy::GUEST_LAYER_REMOVE_ALL]
    );
    assert!(
        exposed_text(&rows[1]).contains(&copy::guest_layer_bytes(SHIPPED_BYTES).to_lowercase())
    );
}

#[test]
fn guest_layer_rows_refuse_a_missing_layer_status() {
    assert!(
        guest_layer_rows(&[guest_status(copy::GUEST_LAYER_LABELS[0].0, false, false)]).is_err()
    );
}

#[gpui::test]
fn failing_guest_layer_fetch_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = ManagedCommand::FetchGuestLayer(MISSING_LAYER.to_owned());
    fixture.view.update(window_cx, |view, cx| view.run_managed(command, cx));
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::MANAGED_MUTATION_FAILED.to_owned()]);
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

fn repositories(fixture: &Fixture, remote_url: Option<&Path>) -> Repositories {
    let work = fixture.directory.path().join("work");
    let bare = fixture.directory.path().join("remote.git");
    std::fs::create_dir_all(&work).expect("work");
    std::fs::create_dir_all(&bare).expect("bare");
    git(&bare, &["init", "--bare", "-b", MAIN]);
    git(&work, &["init", "-b", MAIN]);
    git(&work, &["remote", "add", ORIGIN, &remote_url.unwrap_or(&bare).display().to_string()]);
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
    assert_eq!(reasons, [None, Some(copy::COMMAND_NO_BRANCH_PUSH)]);
}

fn outcome_rows(fixture: &Fixture, cx: &mut VisualTestContext) -> Vec<ManagedRow> {
    fixture.view.read_with(cx, |view, _| view.engine_outcome().to_vec())
}

fn grant() -> RemoteDeploymentConsentGrant {
    RemoteDeploymentConsentGrant {
        schema_version: GRANT_SCHEMA,
        host: GRANT_HOST.to_owned(),
        user: None,
        port: GRANT_PORT,
        proxy_command: None,
        proxy_jump: None,
        artifacts: Vec::new(),
        resources: Vec::new(),
        granted_at_unix_seconds: GRANTED_AT,
    }
}

#[test]
fn engine_rows_list_one_revoke_per_grant() {
    let granted = RemoteDeploymentConsentList::new(vec![grant()], 0);
    let rows = consent_rows(Some(&granted));
    let revokes: Vec<&ManagedCommand> =
        rows.iter().flat_map(|row| &row.actions).map(|action| &action.command).collect();
    let begin = ManagedCommand::BeginRevokeConsent {
        key: grant().consent_key(),
        destination: format!("{GRANT_HOST}:{GRANT_PORT}"),
    };
    assert_eq!(revokes, [&begin]);
    assert_eq!(rows.len(), granted.grants.len());
    let empty = consent_rows(Some(&RemoteDeploymentConsentList::new(Vec::new(), 0)));
    assert_eq!(empty.len(), 1);
    assert!(empty.iter().all(|row| row.actions.is_empty()));
}

#[test]
fn engine_rows_disable_push_on_a_detached_head() {
    let remotes = vec![RemoteEntry {
        name: ORIGIN.to_owned(),
        sanitized_url: "https://example.test/repo.git".to_owned(),
    }];
    let detached = RepositoryData {
        branches: Vec::new(),
        tags: Listing::Listed(Vec::new()),
        remotes,
        stashes: Vec::new(),
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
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
    };
    let rows = repository_engine_rows(Some((Path::new("/work/repo"), &detached)));
    assert_eq!(rows.len(), REPOSITORY_INFO_ROWS + detached.remotes.len());
    assert_push_unavailable(remote_row(&rows));
}

#[gpui::test]
fn global_engine_page_shows_only_the_consent_row(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| view.select_managed(ManagedPage::EngineRemotes, cx));
    assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()));
    let rows = loaded(&fixture, window_cx);
    assert_eq!(rows.len(), 1);
    assert!(rows.iter().all(|row| row.actions.is_empty()));
    assert!(summaries(&fixture, window_cx).is_empty());
}

#[gpui::test]
fn push_runs_through_the_runtime_and_reports_the_outcome(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let repositories = repositories(&fixture, None);
    let rows = show_engine(&fixture, &repositories.work, window_cx);
    assert_eq!(rows.len(), REPOSITORY_INFO_ROWS + 1);
    assert_eq!(remote_row(&rows).actions.len(), FETCH_AND_PUSH);
    fixture.view.update(window_cx, |view, cx| {
        view.run_managed(ManagedCommand::Push(ORIGIN.to_owned()), cx)
    });
    assert!(settle(window_cx, |cx| !outcome_rows(&fixture, cx).is_empty()));
    assert_eq!(outcome_rows(&fixture, window_cx).len(), PUSH_OUTCOME_ROWS);
    assert_eq!(
        git(&repositories.bare, &["rev-parse", MAIN]),
        git(&repositories.work, &["rev-parse", MAIN])
    );
    assert_eq!(summaries(&fixture, window_cx), vec![copy::push_done(MAIN, ORIGIN)]);
}

#[gpui::test]
fn fetch_reports_each_updated_reference(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let repositories = repositories(&fixture, None);
    git(&repositories.work, &["push", ORIGIN, MAIN]);
    git(&repositories.work, &["fetch", ORIGIN]);
    let other = fixture.directory.path().join("other");
    git(fixture.directory.path(), &["clone", &repositories.bare.display().to_string(), "other"]);
    commit(&other, "second");
    git(&other, &["push", ORIGIN, MAIN]);
    let advanced = git(&other, &["rev-parse", MAIN]);
    show_engine(&fixture, &repositories.work, window_cx);
    fixture.view.update(window_cx, |view, cx| {
        view.run_managed(ManagedCommand::Fetch(ORIGIN.to_owned()), cx)
    });
    assert!(settle(window_cx, |cx| !outcome_rows(&fixture, cx).is_empty()));
    let outcome = outcome_rows(&fixture, window_cx);
    let updates = outcome.len() - FETCH_OUTCOME_HEADER_ROWS;
    assert_eq!(updates, 1);
    assert!(matches!(&outcome[1].detail, ManagedDetail::Text(text) if text.ends_with(&advanced)));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::fetch_done(ORIGIN, updates)]);
}

#[gpui::test]
fn failing_fetch_reaches_the_message_centre_without_inline_state(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let missing = fixture.directory.path().join("missing.git");
    let repositories = repositories(&fixture, Some(&missing));
    let rows = show_engine(&fixture, &repositories.work, window_cx);
    fixture.view.update(window_cx, |view, cx| {
        view.run_managed(ManagedCommand::Fetch(ORIGIN.to_owned()), cx)
    });
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::FETCH_FAILED.to_owned()]);
    assert!(outcome_rows(&fixture, window_cx).is_empty());
    assert_eq!(loaded(&fixture, window_cx), rows);
}

#[gpui::test]
fn detached_head_disables_push_with_a_hint(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let repositories = repositories(&fixture, None);
    git(&repositories.work, &["checkout", "--detach"]);
    let rows = show_engine(&fixture, &repositories.work, window_cx);
    assert_push_unavailable(remote_row(&rows));
}

#[gpui::test]
fn revoking_a_missing_grant_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = ManagedCommand::RevokeConsent(MISSING_GRANT.to_owned());
    fixture.view.update(window_cx, |view, cx| view.run_managed(command, cx));
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::MANAGED_MUTATION_FAILED.to_owned()]);
}

fn signing_display(
    fixture: &Fixture,
    key: SigningKey,
    cx: &mut VisualTestContext,
) -> Option<SettingDisplay> {
    fixture.view.read_with(cx, |view, _| {
        view.model().signing().iter().find(|row| row.key == key).map(|row| row.display.clone())
    })
}

fn signing_edit(key: SigningKey, value: SettingValue) -> SettingEdit {
    SettingEdit { key: key.config_key(), change: SettingChange::Set(value) }
}

#[gpui::test]
#[ignore = "isolated home directory"]
fn signing_edits_child(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    assert!(settle(window_cx, |cx| {
        fixture.view.read_with(cx, |view, _| !view.model().signing().is_empty())
    }));
    let rows = fixture.view.read_with(window_cx, |view, _| view.model().signing().to_vec());
    assert_eq!(rows.len(), SigningKey::ALL.len());
    assert!(rows.iter().all(|row| row.effective.is_none()));
    fixture.view.update(window_cx, |view, cx| {
        view.apply_edit(
            signing_edit(SigningKey::Format, SettingValue::Choice(SettingChoice::Ssh)),
            cx,
        )
    });
    let ssh = SettingDisplay::Choice {
        options: &[SettingChoice::OpenPgp, SettingChoice::Ssh, SettingChoice::X509],
        current: SettingChoice::Ssh,
    };
    assert!(settle(window_cx, |cx| signing_display(&fixture, SigningKey::Format, cx)
        == Some(ssh.clone())));
    assert!(summaries(&fixture, window_cx).is_empty());
    fixture.view.update(window_cx, |view, cx| {
        view.apply_edit(
            signing_edit(SigningKey::GpgProgram, SettingValue::Text(INVALID_PROGRAM.to_owned())),
            cx,
        )
    });
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::SETTINGS_WRITE_FAILED.to_owned()]);
    assert_eq!(
        signing_display(&fixture, SigningKey::GpgProgram, window_cx),
        Some(SettingDisplay::UnsetText)
    );
    let work = fixture.directory.path().join("repository");
    std::fs::create_dir_all(&work).expect("repository");
    git(&work, &["init", "-b", MAIN]);
    git(&work, &["config", "--local", "user.signingkey", LOCAL_KEY]);
    fixture.view.update(window_cx, |view, cx| view.set_repository(Some(work.clone()), cx));
    let local_key = |cx: &mut VisualTestContext| {
        fixture.view.read_with(cx, |view, _| {
            view.model()
                .signing()
                .iter()
                .find(|row| row.key == SigningKey::Key)
                .and_then(|row| row.effective.clone())
        })
    };
    assert!(settle(window_cx, |cx| local_key(cx).is_some()));
    let effective = local_key(window_cx).expect("effective key");
    assert_eq!(effective.value.as_deref(), Some(LOCAL_KEY));
    assert_eq!(effective.level.as_deref(), Some(LOCAL_LEVEL));
}

fn agent_status(codex: Option<bool>, claude: Option<bool>, guest: bool) -> AgentSettingsStatus {
    AgentSettingsStatus {
        codex_installed: codex,
        claude_code_installed: claude,
        effective_backend: guest.then_some(IsolationClass::MicroVm),
        fallback_reason: None,
        mcp_endpoint_enabled: false,
        mcp_endpoint_address: None,
    }
}

#[test]
fn only_an_installed_agent_cli_is_enabled() {
    let agents_ids: Vec<SettingId> = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.category == SettingCategory::Agents)
        .map(|descriptor| descriptor.id)
        .collect();
    assert!(AGENT_CLI_KEYS.iter().all(|id| agents_ids.contains(id)));
    for key in AGENT_CLI_KEYS.map(Some) {
        let host = agent_status(Some(true), Some(false), false);
        let installed = cli_gate(key, SettingChoice::Codex, Some(&host));
        assert!(installed.enabled);
        assert_eq!(installed.status, Some(copy::AGENT_CLI_INSTALLED));
        let missing = cli_gate(key, SettingChoice::ClaudeCode, Some(&host));
        assert!(!missing.enabled);
        assert_eq!(missing.status, Some(copy::AGENT_CLI_MISSING));
        let guest = agent_status(Some(false), Some(true), true);
        assert_eq!(
            cli_gate(key, SettingChoice::Codex, Some(&guest)).status,
            Some(copy::AGENT_CLI_GUEST_MISSING)
        );
        assert_eq!(
            cli_gate(key, SettingChoice::ClaudeCode, Some(&guest)).status,
            Some(copy::AGENT_CLI_GUEST_INSTALLED)
        );
        let unknown = cli_gate(key, SettingChoice::Codex, Some(&agent_status(None, None, false)));
        assert!(!unknown.enabled && unknown.status.is_none());
        let unloaded = cli_gate(key, SettingChoice::Codex, None);
        assert!(!unloaded.enabled && unloaded.status.is_none());
    }
    let unrelated: Vec<SettingId> =
        agents_ids.into_iter().filter(|id| !AGENT_CLI_KEYS.contains(id)).collect();
    assert!(!unrelated.is_empty());
    for id in unrelated {
        let gate =
            cli_gate(Some(id), SettingChoice::Codex, Some(&agent_status(Some(false), None, false)));
        assert!(gate.enabled && gate.status.is_none());
    }
}

#[test]
fn agent_status_rows_show_the_backend_and_the_mcp_endpoint() {
    let mut status = agent_status(Some(true), Some(true), true);
    let rows = agent_status_rows(&status);
    assert_eq!(rows.len(), AGENT_STATUS_ROW_COUNT);
    assert_eq!(rows[0].detail, ManagedDetail::Text(copy::AGENT_BACKEND_MICRO_VM.to_owned()));
    assert_eq!(rows[1].detail, ManagedDetail::Text(copy::AGENT_MCP_UNAVAILABLE.to_owned()));
    status.effective_backend = None;
    status.fallback_reason = Some(shared_errors::MicroVmRefusal::MissingKvm);
    status.mcp_endpoint_enabled = true;
    status.mcp_endpoint_address = Some(MCP_ADDRESS.to_owned());
    let rows = agent_status_rows(&status);
    let expected = format!(
        "{}{}{}",
        copy::AGENT_BACKEND_NONE,
        copy::GUEST_LAYER_DETAIL_SEPARATOR,
        shared_errors::MicroVmRefusal::MissingKvm
    );
    assert_eq!(rows[0].detail, ManagedDetail::Text(expected));
    assert_eq!(rows[1].detail, ManagedDetail::Text(MCP_ADDRESS.to_owned()));
}

fn agent_rows_shown(cx: &mut VisualTestContext) -> usize {
    support::redraw(cx);
    [copy::AGENT_BACKEND_ID, copy::AGENT_MCP_ID]
        .into_iter()
        .filter(|id| {
            support::bounds(cx, gitvane_gpui::element_ids::managed_row_selector(id)).is_some()
        })
        .count()
}

#[gpui::test]
fn agent_status_rows_appear_only_on_the_agents_category(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    assert_eq!(agent_rows_shown(window_cx), 0);
    let agents = copy::category_label(SettingCategory::Agents);
    click_support::click(window_cx, gitvane_gpui::element_ids::settings_category_selector(agents));
    assert!(settle(window_cx, |cx| {
        fixture.view.read_with(cx, |view, _| view.agent_status().is_some())
    }));
    assert_eq!(agent_rows_shown(window_cx), AGENT_STATUS_ROW_COUNT);
    let general = copy::category_label(SettingCategory::General);
    click_support::click(window_cx, gitvane_gpui::element_ids::settings_category_selector(general));
    assert_eq!(agent_rows_shown(window_cx), 0);
    assert!(summaries(&fixture, window_cx).is_empty());
}

const LOCKED_DETAIL: &str = "keychain locked";
const COMPATIBILITY_MINIMUM: &str = "16.0";
const CREDENTIAL_REASONS: [CredentialStoreUnavailableReason; 6] = [
    CredentialStoreUnavailableReason::PromptPending,
    CredentialStoreUnavailableReason::Slow,
    CredentialStoreUnavailableReason::Locked,
    CredentialStoreUnavailableReason::Denied,
    CredentialStoreUnavailableReason::ServiceMissing,
    CredentialStoreUnavailableReason::Unrecognised,
];
const COMPATIBILITY_VERDICTS: [ProviderCompatibilityVerdict; 3] = [
    ProviderCompatibilityVerdict::Compatible,
    ProviderCompatibilityVerdict::BelowMinimum,
    ProviderCompatibilityVerdict::Unverified,
];

fn account_detail(row: &ManagedRow) -> String {
    match &row.detail {
        ManagedDetail::Text(text) => text.clone(),
        ManagedDetail::Unset => copy::VALUE_UNSET.to_owned(),
    }
}

#[test]
fn account_rows_state_the_compatibility_verdict() {
    let compatibility = |verdict| ProviderCompatibility {
        verdict,
        minimum_version: COMPATIBILITY_MINIMUM.to_owned(),
        server_version: None,
        unavailable_capabilities: Vec::new(),
    };
    let seeded = SavedAccounts {
        accounts: COMPATIBILITY_VERDICTS
            .iter()
            .map(|verdict| saved_account("one", Some(compatibility(*verdict))))
            .collect(),
        unavailable: Vec::new(),
    };
    let rows = git_account_rows(&seeded);
    assert_eq!(rows.len(), COMPATIBILITY_VERDICTS.len());
    for (row, verdict) in rows.iter().zip(COMPATIBILITY_VERDICTS) {
        let expected = copy::compatibility_verdict(verdict, COMPATIBILITY_MINIMUM);
        assert!(account_detail(row).contains(&expected), "{}", account_detail(row));
    }
    let details: std::collections::BTreeSet<String> = rows.iter().map(account_detail).collect();
    assert_eq!(details.len(), COMPATIBILITY_VERDICTS.len());
    let bare = SavedAccounts { accounts: vec![saved_account("one", None)], unavailable: vec![] };
    assert!(!account_detail(&git_account_rows(&bare)[0]).contains(COMPATIBILITY_MINIMUM));
}

#[test]
fn unavailable_account_rows_explain_each_credential_store_reason() {
    let seeded = SavedAccounts {
        accounts: Vec::new(),
        unavailable: CREDENTIAL_REASONS
            .iter()
            .map(|reason| unavailable_account(Some(*reason)))
            .collect(),
    };
    let rows = git_account_rows(&seeded);
    assert_eq!(rows.len(), CREDENTIAL_REASONS.len());
    for (row, reason) in rows.iter().zip(CREDENTIAL_REASONS) {
        assert_eq!(account_detail(row), copy::credential_note(reason));
    }
    let notes: std::collections::BTreeSet<String> = rows.iter().map(account_detail).collect();
    assert_eq!(notes.len(), CREDENTIAL_REASONS.len());
    let plain = SavedAccounts { accounts: vec![], unavailable: vec![unavailable_account(None)] };
    assert_eq!(account_detail(&git_account_rows(&plain)[0]), LOCKED_DETAIL);
}

#[test]
fn account_form_demands_every_required_field_and_masks_the_token() {
    let mut form = AccountForm::default();
    assert_eq!(form.request().err(), Some(AccountField::Token));
    form.set_text(AccountField::Token, "  secret-value  ".to_owned());
    let Ok(AccountRequest::Provider(request)) = form.request() else {
        panic!("complete provider form");
    };
    assert_eq!(request.token, "secret-value");
    assert!(request.proxy.is_none() && request.trusted_root_pem.is_none());
    assert!(AccountField::Token.masked());
    assert_eq!(AccountField::ALL.iter().filter(|field| field.masked()).count(), 1);
    form.pick_deployment(ProviderDeployment::SelfHosted);
    assert_eq!(form.request().err(), Some(AccountField::ApiOrigin));
    form.set_text(AccountField::ApiOrigin, "https://api.example.test".to_owned());
    assert_eq!(form.request().err(), Some(AccountField::WebOrigin));
    form.clear_token();
    assert!(form.text(AccountField::Token).is_empty());
    let placeholders: std::collections::BTreeSet<&str> =
        AccountField::ALL.iter().map(|field| field.placeholder()).collect();
    assert_eq!(placeholders.len(), AccountField::ALL.len());
    assert!(placeholders.iter().all(|placeholder| !placeholder.is_empty()));
}

#[test]
fn account_form_scope_profile_cycles_between_full_and_read_only() {
    let mut form = AccountForm::default();
    assert_eq!(form.scope(), ProviderScopeProfile::Full);
    assert_eq!(form.scope_label(), copy::ACCOUNT_SCOPE_FULL);
    form.cycle_scope();
    assert_eq!(form.scope(), ProviderScopeProfile::ReadOnly);
    assert_eq!(form.scope_label(), copy::ACCOUNT_SCOPE_READ_ONLY);
    form.cycle_scope();
    assert_eq!(form.scope(), ProviderScopeProfile::Full);
}

#[test]
fn sign_in_is_startable_only_when_configured_and_idle() {
    assert!(SignInAvailability::Ready.startable());
    assert!(!SignInAvailability::Starting.startable());
    assert!(!SignInAvailability::NotConfigured.startable());
}

#[gpui::test]
fn incomplete_account_form_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| view.select_managed(ManagedPage::GitAccounts, cx));
    fixture.view.update(window_cx, |view, cx| view.account_action(AccountAction::Submit, cx));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::ACCOUNT_FORM_INCOMPLETE.to_owned()]);
}

fn sign_in_jobs(fixture: &Fixture, cx: &mut VisualTestContext) -> Vec<JobOutcome> {
    fixture.jobs.read_with(cx, |jobs, _| {
        jobs.finished()
            .iter()
            .filter(|job| &*job.label == copy::JOB_SIGNING_IN)
            .map(|job| job.outcome)
            .collect()
    })
}

#[gpui::test]
fn failed_sign_in_runs_as_a_job_and_reports_only_to_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    fixture.view.update(window_cx, |view, cx| {
        view.account_action(AccountAction::SignIn(ProviderKind::GitHub), cx)
    });
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::ACCOUNT_SIGN_IN_FAILED.to_owned()]);
    assert_eq!(sign_in_jobs(&fixture, window_cx), vec![JobOutcome::Failed]);
    assert_eq!(fixture.jobs.read_with(window_cx, |jobs, _| jobs.active_count()), 0);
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

const MODEL_TILE_ROWS: usize = 2;
const MODEL_CAPACITY_ROWS: usize = 2;
const MODEL_ACCOUNT_IDS: [&str; 2] = ["first-account", "second-account"];
const MODEL_REVISION: &str = "revision-1";
const SUBSCRIPTION_CAP: usize = 1;
const API_KEY_CAP: usize = 3;

fn model_account(id: &str, lane: ModelProviderLane, cap: usize) -> ModelProviderAccount {
    ModelProviderAccount {
        id: id.to_owned(),
        tool: AccountToolKind::Codex,
        label: id.to_owned(),
        lane,
        enabled: true,
        concurrency_cap: cap,
        model_families: Vec::new(),
        running: 0,
        cooling: None,
        availability: ModelProviderAvailability::SignedOut,
        login_command: None,
        login_email: shared_types::account_registry::LoginEmail::Absent,
    }
}

fn model_snapshot(claude: bool, codex: bool) -> ModelProviderSnapshot {
    ModelProviderSnapshot {
        revision: MODEL_REVISION.to_owned(),
        accounts: vec![
            model_account(MODEL_ACCOUNT_IDS[0], ModelProviderLane::Subscription, SUBSCRIPTION_CAP),
            model_account(MODEL_ACCOUNT_IDS[1], ModelProviderLane::ApiKey, API_KEY_CAP),
        ],
        available_capacity: 4,
        cooling_capacity: 0,
        claude_available: claude,
        codex_available: codex,
    }
}

#[test]
fn model_rows_show_tiles_capacity_and_account_actions_within_bounds() {
    let rows = model_provider_rows(&model_snapshot(false, true), &[]).expect("rows");
    assert_eq!(rows.len(), MODEL_TILE_ROWS + MODEL_CAPACITY_ROWS + MODEL_ACCOUNT_IDS.len());
    assert_eq!(labels(&rows[0]), vec![copy::MODEL_ACTION_COPY_INSTALL]);
    assert_eq!(labels(&rows[1]), vec![copy::MODEL_ACTION_CONNECT]);
    let first = &rows[MODEL_TILE_ROWS + MODEL_CAPACITY_ROWS];
    let second = &rows[MODEL_TILE_ROWS + MODEL_CAPACITY_ROWS + 1];
    assert_eq!(unavailable(first, copy::MODEL_ACTION_MOVE_UP), Some(copy::MODEL_REASON_FIRST));
    assert!(labels(first).contains(&copy::MODEL_ACTION_MOVE_DOWN));
    assert!(!labels(first).contains(&copy::MODEL_ACTION_FEWER_RUNS));
    assert!(labels(second).contains(&copy::MODEL_ACTION_FEWER_RUNS));
    assert!(labels(second).contains(&copy::MODEL_ACTION_MOVE_UP));
    assert_eq!(unavailable(second, copy::MODEL_ACTION_MOVE_DOWN), Some(copy::MODEL_REASON_LAST));
    assert!(labels(second).contains(&copy::MODEL_ACTION_RENAME));
}

#[test]
fn a_running_sign_in_offers_cancel_and_hides_connect() {
    let login = gitvane_gpui::model::ModelLogin {
        account_id: MODEL_ACCOUNT_IDS[0].to_owned(),
        tool: AccountToolKind::Codex,
        connecting: true,
        terminal_fallback: false,
    };
    let rows = model_provider_rows(&model_snapshot(true, true), &[login]).expect("rows");
    assert_eq!(labels(&rows[1]), vec![copy::MODEL_ACTION_CANCEL]);
    assert!(labels(&rows[0]).is_empty());
    assert!(
        labels(&rows[MODEL_TILE_ROWS + MODEL_CAPACITY_ROWS]).contains(&copy::MODEL_ACTION_CANCEL)
    );
}

#[test]
fn terminal_fallback_offers_the_active_profile_command_and_cancel_while_busy() {
    let mut snapshot = model_snapshot(true, true);
    let account = MODEL_ACCOUNT_IDS[0].to_owned();
    let command = "CODEX_HOME='/path with spaces' codex login";
    snapshot.accounts[0].login_command = Some(command.to_owned());
    let tool = AccountToolKind::Codex;
    let login = gitvane_gpui::model::ModelLogin {
        account_id: account.clone(),
        tool,
        connecting: true,
        terminal_fallback: true,
    };
    let mut busy = ModelBusy::default();
    let sign_in = ManagedCommand::SignInModel { account: account.clone(), tool };
    busy.begin(&sign_in);
    busy.begin(&ManagedCommand::ConnectModel(tool));
    assert!(busy.blocks(&sign_in));
    let rows = model_provider_rows(&snapshot, &[login]).expect("rows");
    let tile = &rows[1];
    let profile = &rows[MODEL_TILE_ROWS + MODEL_CAPACITY_ROWS];
    assert!(
        matches!(&tile.detail, ManagedDetail::Text(text) if text.contains(copy::MODEL_TERMINAL_WAITING))
    );
    assert!(matches!(&profile.detail, ManagedDetail::Text(text) if text.contains(command)));
    for row in [tile, profile] {
        assert!(!row.menu);
        assert_eq!(labels(row), vec![copy::MODEL_ACTION_COPY_LOGIN, copy::MODEL_ACTION_CANCEL]);
        assert_eq!(row.actions[0].command, ManagedCommand::CopyText(command.to_owned()));
        assert_eq!(row.actions[1].command, ManagedCommand::CancelModelLogin(account.clone()));
        for action in &row.actions {
            assert!(action.unavailable.is_none());
            assert!(!busy.blocks(&action.command));
        }
    }
}

#[gpui::test]
fn rejected_model_rename_reaches_the_message_centre(cx: &mut TestAppContext) {
    let (fixture, window_cx) = mount(cx);
    let command = ManagedCommand::RenameModel {
        account: REJECTED_ACCOUNT.to_owned(),
        label: MODEL_ACCOUNT_IDS[0].to_owned(),
        revision: String::new(),
    };
    fixture.view.update(window_cx, |view, cx| view.run_managed(command, cx));
    assert!(settle(window_cx, |cx| !summaries(&fixture, cx).is_empty()));
    assert_eq!(summaries(&fixture, window_cx), vec![copy::MANAGED_MUTATION_FAILED.to_owned()]);
}

const GONE_LOGIN: &str = "login-whose-core-job-is-gone";
const SECOND_ACCOUNT: &str = "second-account";
const BUSY_REVISION: &str = "busy-revision";

fn running_login(account: &str) -> ModelProviderLoginStatus {
    ModelProviderLoginStatus {
        account_id: Some(account.to_owned()),
        phase: ModelProviderLoginPhase::Running,
        code: None,
        terminal_command: None,
        terminal_fallback: false,
    }
}

#[test]
fn a_failed_login_poll_settles_the_login_entry() {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    let store = Arc::new(store::open_app_sql_store(&data_dir).expect("store"));
    let tokio = Runtime::new().expect("tokio runtime");
    let environment =
        ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::ManualRefresh)
            .expect("environment");
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        store,
        Arc::clone(environment.provider()),
        data_dir,
    );
    let logins = backend.logins();
    logins.settle(Some(AccountToolKind::Codex), &running_login(GONE_LOGIN)).expect("seed");
    assert_eq!(logins.snapshot().expect("snapshot").len(), 1);
    assert!(tokio.block_on(backend.model_login_poll(GONE_LOGIN.to_owned())).is_err());
    assert!(logins.snapshot().expect("snapshot").is_empty());
}

#[test]
fn the_busy_guard_blocks_only_the_account_in_flight() {
    let rename = ManagedCommand::RenameModel {
        account: MODEL_ACCOUNT_IDS[0].to_owned(),
        label: String::new(),
        revision: BUSY_REVISION.to_owned(),
    };
    let other = ManagedCommand::SetModelConcurrency {
        account: SECOND_ACCOUNT.to_owned(),
        cap: 1,
        revision: BUSY_REVISION.to_owned(),
    };
    let reorder = ManagedCommand::ReorderModels {
        order: MODEL_ACCOUNT_IDS.iter().map(|id| (*id).to_owned()).collect(),
        revision: BUSY_REVISION.to_owned(),
    };
    let mut busy = ModelBusy::default();
    assert!(!busy.blocks(&rename));
    busy.begin(&rename);
    assert!(busy.blocks(&rename));
    assert!(busy.blocks(&reorder));
    assert!(!busy.blocks(&other));
    busy.end(&rename);
    assert!(!busy.blocks(&rename));
    assert!(!busy.blocks(&reorder));
    busy.begin(&reorder);
    assert!(MODEL_ACCOUNT_IDS.len() > 1);
    assert!(busy.blocks(&rename) && busy.blocks(&other));
}

const REMEMBERED_EMAIL: &str = "reporter@example.com";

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
fn forgetting_the_feedback_email_through_the_view_clears_the_store() {
    let directory = tempfile::tempdir().expect("directory");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    workspace_runtime::operational_settings::remember_feedback_email(&store, REMEMBERED_EMAIL)
        .expect("saved");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (messages, jobs) = (cx.new(|_| MessageCentre::new()), cx.new(|_| BackgroundJobs::new()));
    let handle = tokio.handle().clone();
    let view = cx.new(|cx| FeedbackView::new(messages, jobs, handle, cx));
    view.update(&mut cx, |view, cx| view.attach_store(Arc::clone(&store), cx));
    view.update(&mut cx, |view, cx| view.forget_email(cx));
    cx.run_until_parked();
    let settings = workspace_runtime::operational_settings::app_settings(&store).expect("settings");
    assert!(settings.feedback.last_email.is_empty());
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
