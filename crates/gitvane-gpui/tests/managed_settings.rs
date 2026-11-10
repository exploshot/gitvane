use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    ManagedCommand, ManagedPage, RepositoryTarget, about_rows, layer_rows, signing_rows,
};
use gitvane_gpui::views::SettingsView;
use gpui::{Entity, TestAppContext, VisualTestContext};
use shared_types::settings_schema::SETTING_DESCRIPTORS;
use shared_types::{SigningFormat, SigningSettings, SigningValues};
use tokio::runtime::Runtime;

const SETTLE_ATTEMPTS: usize = 200;
const SETTLE_PAUSE: Duration = Duration::from_millis(25);
const SCHEMA: u32 = 14;
const PAGE_COUNT: usize = 5;
const ABOUT_ROW_COUNT: usize = 4;
const SIGNING_ROW_COUNT: usize = 6;
const FORMAT_SWITCH_COUNT: usize = 2;
const DESCRIPTOR_FLOOR: usize = 30;
const POPULATED_PAGE_FLOOR: usize = 2;
const SECRET_WORDS: [&str; 5] = ["token", "secret", "password", "credential", "apikey"];
const REJECTED_ACCOUNT: &str = "not a valid account id";
const MISSING_LAYER: &str = "layer-that-does-not-exist";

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
    fixture.view.read_with(cx, |view, _| view.managed_rows().map(<[_]>::len))
}

#[gpui::test]
fn every_managed_page_loads_its_rows(cx: &mut TestAppContext) {
    assert_eq!(ManagedPage::ALL.len(), PAGE_COUNT);
    let (fixture, window_cx) = mount(cx);
    let mut populated = 0;
    for page in ManagedPage::ALL {
        fixture.view.update(window_cx, |view, cx| view.select_managed(page, cx));
        assert!(settle(window_cx, |cx| loaded_rows(&fixture, cx).is_some()), "{page:?}");
        assert_eq!(fixture.view.read_with(window_cx, |view, _| view.managed_page()), Some(page));
        if loaded_rows(&fixture, window_cx).is_some_and(|count| count > 0) {
            populated += 1;
        }
        assert!(summaries(&fixture, window_cx).is_empty(), "{page:?}");
    }
    assert!(populated >= POPULATED_PAGE_FLOOR);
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

#[test]
fn no_secret_value_is_reachable_from_the_settings_file() {
    assert!(SETTING_DESCRIPTORS.len() >= DESCRIPTOR_FLOOR);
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
