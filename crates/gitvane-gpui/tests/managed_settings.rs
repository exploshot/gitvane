use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::provider_accounts::{SavedAccount, SavedAccountUnavailable, SavedAccounts};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    ManagedCommand, ManagedDetail, ManagedPage, ManagedRow, ManagedState, RepositoryTarget,
    about_rows, git_account_rows, guest_layer_rows, layer_rows, signing_rows,
};
use gitvane_gpui::views::SettingsView;
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderTokenKind,
};
use shared_types::settings_schema::SETTING_DESCRIPTORS;
use shared_types::{SigningFormat, SigningSettings, SigningValues};
use tokio::runtime::Runtime;
use workspace_runtime::guest_layers::GuestLayerStatus;

const SETTLE_ATTEMPTS: usize = 200;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);
const SCHEMA: u32 = 14;
const ABOUT_ROW_COUNT: usize = 4;
const SIGNING_ROW_COUNT: usize = 6;
const FORMAT_SWITCH_COUNT: usize = 2;
const HOME_VARIABLE: &str = "HOME";
const CHILD_TEST: &str = "every_managed_page_loads_child";
const SEEDED_LOGIN: &str = "seeded-login";
const SECRET_WORDS: [&str; 4] = ["token", "secret", "password", "credential"];
const REJECTED_ACCOUNT: &str = "not a valid account id";
const MISSING_LAYER: &str = "layer-that-does-not-exist";
const PINNED_DIGEST: &str = "sha256:pinned";
const SHIPPED_BYTES: u64 = 4096;

struct Fixture {
    _directory: tempfile::TempDir,
    _tokio: Runtime,
    view: Entity<SettingsView>,
    messages: Entity<MessageCentre>,
}

fn mount(cx: &mut TestAppContext) -> (Fixture, &mut VisualTestContext) {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    let store = Arc::new(store::open_app_sql_store(&data_dir).expect("store"));
    let tokio = Runtime::new().expect("tokio runtime");
    let environment = ProviderEnvironment::from_store(Arc::clone(&store)).expect("environment");
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        Arc::clone(&store),
        Arc::clone(environment.provider()),
        data_dir,
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| {
            let mut view = SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx);
            view.attach_managed(backend);
            view
        }
    });
    (Fixture { _directory: directory, _tokio: tokio, view, messages }, window_cx)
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
    matches!(page, ManagedPage::CommitSigning | ManagedPage::GuestImage | ManagedPage::About)
}

#[test]
fn every_managed_page_loads_its_rows() {
    let home = tempfile::tempdir().expect("home");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args(["--ignored", "--exact", CHILD_TEST, "--nocapture"])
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

#[test]
fn signing_rows_offer_the_other_formats_and_both_toggles() {
    let settings = SigningSettings {
        global: SigningValues {
            format: SigningFormat::Openpgp,
            key: None,
            commit_sign: false,
            tag_sign: true,
            gpg_program: None,
            ssh_program: None,
        },
        effective: None,
    };
    let rows = signing_rows(&settings);
    assert_eq!(rows.len(), SIGNING_ROW_COUNT);
    assert_eq!(rows[0].actions.len(), FORMAT_SWITCH_COUNT);
    assert!(rows[1..3].iter().all(|row| row.actions.len() == 1));
    assert!(rows[3..].iter().all(|row| row.actions.is_empty()));
}

#[test]
fn about_and_layer_rows_carry_no_actions() {
    let rows = about_rows("1.0.0", Path::new("data"), Path::new("settings.toml"), SCHEMA);
    assert_eq!(rows.len(), ABOUT_ROW_COUNT);
    assert!(rows.iter().all(|row| row.actions.is_empty()));
    assert!(layer_rows(&[]).is_empty());
}

fn seeded_accounts() -> SavedAccounts {
    let account = |id: &str| ProviderAccount {
        connection_id: id.to_owned(),
        kind: ProviderKind::GitHub,
        deployment: ProviderDeployment::Cloud,
        account_id: id.to_owned(),
        login: SEEDED_LOGIN.to_owned(),
        api_origin: "https://api.example.test".to_owned(),
        web_origin: "https://example.test".to_owned(),
        server_version: None,
    };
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
        unavailable: vec![SavedAccountUnavailable {
            connection_id: "three".to_owned(),
            detail: "keychain locked".to_owned(),
        }],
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
    let rows: Vec<ManagedRow> = account_rows
        .into_iter()
        .chain(about_rows("1.0.0", Path::new("data"), Path::new("settings.toml"), SCHEMA))
        .collect();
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
            let text = format!("{} {}", descriptor.key, descriptor.label).to_lowercase();
            SECRET_WORDS.iter().any(|word| text.contains(word))
        })
        .map(|descriptor| descriptor.key)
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
        vec![copy::GUEST_LAYER_REFRESH, copy::GUEST_LAYER_PRUNE, copy::GUEST_LAYER_REMOVE_ALL]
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
