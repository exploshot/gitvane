use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use shared_types::settings_schema::SettingScope;
use shared_types::{AppSettings, GeneralSettings, RepositorySettings};
use workspace_runtime::settings_watch::{SettingsEvent, SettingsWatch, effective};

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const QUIET_PERIOD: Duration = Duration::from_millis(600);
const MINIMUM_SEEDED_EVENTS: usize = 1;

struct Fixture {
    _directory: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    common: PathBuf,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("fixture");
    let common = directory.path().join("repository.git");
    std::fs::create_dir_all(common.join("objects")).expect("objects");
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
    Fixture { _directory: directory, store, common }
}

fn restoring() -> AppSettings {
    AppSettings {
        general: GeneralSettings { restore_session_on_launch: true },
        ..AppSettings::default()
    }
}

fn valid_global_text() -> String {
    let donor = tempfile::tempdir().expect("donor");
    let store = store::open_app_sql_store(donor.path()).expect("donor store");
    store::put_app_settings(&store, restoring()).expect("donor write");
    std::fs::read_to_string(store::global_settings_path(&store).expect("donor path"))
        .expect("donor text")
}

fn watch(fixture: &Fixture) -> (SettingsWatch, Receiver<SettingsEvent>) {
    let (sender, receiver) = mpsc::channel();
    let watch = SettingsWatch::start(
        Arc::clone(&fixture.store),
        Some(fixture.common.clone()),
        move |event| {
            sender.send(event).ok();
        },
    )
    .expect("start watch");
    (watch, receiver)
}

fn repository_file(fixture: &Fixture) -> PathBuf {
    store::repository_settings_path(&fixture.store, fixture.common.to_str().expect("utf8"))
        .expect("repository path")
}

fn drain(receiver: &Receiver<SettingsEvent>) -> Vec<SettingsEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.recv_timeout(QUIET_PERIOD) {
        events.push(event);
    }
    events
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
    std::fs::write(path, text).expect("write settings file");
}

#[test]
fn an_external_valid_write_gives_one_changed_within_the_coalesce_window() {
    let fixture = fixture();
    let (watch, receiver) = watch(&fixture);
    let global = store::global_settings_path(&fixture.store).expect("global path");
    write(&global, &valid_global_text());
    let first = receiver.recv_timeout(EVENT_TIMEOUT).expect("changed event");
    assert_eq!(first, SettingsEvent::Changed(SettingScope::Global));
    let rest = drain(&receiver);
    assert!(rest.is_empty(), "unexpected extra events: {rest:?}");
    assert!(watch.current().expect("state").app.general.restore_session_on_launch);
    watch.stop().expect("stop");
}

#[test]
fn an_invalid_write_reports_the_line_and_keeps_the_last_good_value() {
    let fixture = fixture();
    let (watch, receiver) = watch(&fixture);
    let global = store::global_settings_path(&fixture.store).expect("global path");
    write(&global, &valid_global_text());
    receiver.recv_timeout(EVENT_TIMEOUT).expect("changed event");
    write(&global, "version = 1\n[general\nbroken\n");
    let events = loop {
        let event = receiver.recv_timeout(EVENT_TIMEOUT).expect("invalid event");
        if matches!(event, SettingsEvent::Invalid { .. }) {
            break event;
        }
    };
    let SettingsEvent::Invalid { path, line, .. } = events else { unreachable!() };
    assert_eq!(path, global);
    assert!(line.is_some());
    assert!(watch.current().expect("state").app.general.restore_session_on_launch);
    watch.stop().expect("stop");
}

#[test]
fn a_global_only_key_in_a_repository_file_is_rejected_and_the_override_stays_empty() {
    let fixture = fixture();
    let (watch, receiver) = watch(&fixture);
    write(&repository_file(&fixture), &valid_global_text());
    let events = drain(&receiver);
    assert!(events.len() >= MINIMUM_SEEDED_EVENTS, "no events: {events:?}");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, SettingsEvent::Invalid { path, .. } if *path == repository_file(&fixture)))
    );
    assert_eq!(watch.current().expect("state").repository, RepositorySettings::default());
    watch.stop().expect("stop");
}

#[test]
fn a_repository_override_shadows_global_only_for_repository_scope_keys() {
    let fixture = fixture();
    store::put_app_settings(&fixture.store, restoring()).expect("global");
    workspace_runtime::repository_settings::set(&fixture.store, &fixture.common, false)
        .expect("override");
    let resolved = effective(&fixture.store, Some(&fixture.common)).expect("effective");
    assert!(resolved.app.general.restore_session_on_launch);
    assert!(!resolved.repository.structural_merge());
    let global_only = effective(&fixture.store, None).expect("global only");
    assert!(global_only.repository.structural_merge());
    assert_eq!(global_only.app, resolved.app);
}
