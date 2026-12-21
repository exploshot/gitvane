use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use shared_types::repository_settings::RepositorySettingsOperation;
use shared_types::settings_schema::SettingScope;
use shared_types::{AppSettings, GeneralSettings};
use workspace_runtime::settings_watch::{SettingsEvent, SettingsWatch, Sourced, effective};

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
const QUIET_PERIOD: Duration = Duration::from_millis(600);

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
    store::put_app_settings(&store, &restoring()).expect("donor write");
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

fn wait_for(
    receiver: &Receiver<SettingsEvent>,
    wanted: impl Fn(&SettingsEvent) -> bool,
) -> SettingsEvent {
    loop {
        let event = receiver.recv_timeout(EVENT_TIMEOUT).expect("awaited event");
        if wanted(&event) {
            return event;
        }
    }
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
    let events = wait_for(&receiver, |event| matches!(event, SettingsEvent::Invalid { .. }));
    let SettingsEvent::Invalid { path, line, .. } = events else { unreachable!() };
    assert_eq!(path, global);
    assert!(line.is_some());
    watch.stop().expect("stop");
}

#[test]
fn a_global_only_key_in_a_repository_file_is_rejected_and_the_override_stays_empty() {
    let fixture = fixture();
    let (watch, receiver) = watch(&fixture);
    write(&repository_file(&fixture), &valid_global_text());
    let repository_file = repository_file(&fixture);
    let is_rejection = |event: &SettingsEvent| matches!(event, SettingsEvent::Invalid { path, line: Some(_), .. } if *path == repository_file);
    let mut events = vec![wait_for(&receiver, is_rejection)];
    events.extend(drain(&receiver));
    let rejected: Vec<_> = events.iter().filter(|event| is_rejection(event)).collect();
    assert_eq!(rejected.len(), 1, "events: {events:?}");
    assert!(workspace_runtime::repository_settings::read(&fixture.store, &fixture.common).is_err());
    watch.stop().expect("stop");
}

#[test]
fn recovering_the_same_valid_content_after_an_invalid_write_emits_changed_again() {
    let fixture = fixture();
    let (watch, receiver) = watch(&fixture);
    let global = store::global_settings_path(&fixture.store).expect("global path");
    let valid = valid_global_text();
    write(&global, &valid);
    let changed = |event: &SettingsEvent| matches!(event, SettingsEvent::Changed(_));
    wait_for(&receiver, changed);
    drain(&receiver);
    write(&global, "version = 1\n[general\nbroken\n");
    wait_for(&receiver, |event| matches!(event, SettingsEvent::Invalid { .. }));
    drain(&receiver);
    write(&global, &valid);
    assert_eq!(wait_for(&receiver, changed), SettingsEvent::Changed(SettingScope::Global));
    watch.stop().expect("stop");
}

#[test]
fn a_repository_override_shadows_global_only_for_repository_scope_keys() {
    let fixture = fixture();
    store::put_app_settings(&fixture.store, &restoring()).expect("global");
    let unset = effective(&fixture.store, Some(&fixture.common)).expect("unset");
    assert_eq!(unset.structural_merge, Sourced { value: true, source: SettingScope::Global });
    assert_eq!(unset.os_sandbox_agents, Sourced { value: false, source: SettingScope::Global });
    workspace_runtime::repository_settings::execute(
        &fixture.store,
        &fixture.common,
        RepositorySettingsOperation::SetStructuralMergeEnabled(false),
    )
    .expect("override");
    let resolved = effective(&fixture.store, Some(&fixture.common)).expect("effective");
    assert_eq!(
        resolved.structural_merge,
        Sourced { value: false, source: SettingScope::Repository }
    );
    assert_eq!(resolved.os_sandbox_agents, unset.os_sandbox_agents);
    assert!(resolved.app.general.restore_session_on_launch);
    let global_only = effective(&fixture.store, None).expect("global only");
    assert_eq!(global_only.structural_merge, unset.structural_merge);
}
