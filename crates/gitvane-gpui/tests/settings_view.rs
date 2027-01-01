use crate::{click_support, support};
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    KEY_ESCAPE, SETTING_CONTROL_TEXT, choice_id, select_trigger_selector, setting_control_id,
    setting_entry_row_id, setting_row_selector,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::{MessageCentre, MessageKind};
use gitvane_gpui::model::{RepositoryTarget, SettingsDestination, SettingsModel, SettingsState};
use gitvane_gpui::theme;
use gitvane_gpui::views::{SettingsApplied, SettingsView};
use gpui::prelude::*;
use gpui::{TestAppContext, VisualTestContext};
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingCategory, SettingScope};
use shared_types::{AppSettings, DEPENDENCY_ECOSYSTEMS, RepositorySettings};
use std::rc::Rc;
use workspace_runtime::settings_document::{
    Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingsDocument, SettingsWrite,
};
use workspace_runtime::settings_watch::{EffectiveSettings, SettingsEvent, Sourced};
use workspace_runtime::signing_rows::{SigningKey, SigningRow};

const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const AUTOMATIC_SYNC_KEY: &str = "pullRequests.automaticSync";
const DENSITY_KEY: &str = "appearance.density";
const DESCRIPTOR_FLOOR: usize = 30;
const INVALID_LINE: u32 = 3;
const INVALID_REASON: &str = "expected a table";

fn effective() -> EffectiveSettings {
    EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
    }
}

fn document(repository: Option<&RepositorySettings>) -> SettingsDocument {
    let common = std::path::Path::new("repository.git");
    SettingsDocument::new(&effective(), repository.map(|settings| (common, settings)))
        .expect("document")
}

fn model(repository: Option<&RepositorySettings>) -> SettingsModel {
    SettingsModel::new(
        SettingsState::Loaded(document(repository)),
        RepositoryTarget::Resolved("repository.git".into()),
    )
}

fn visit_every_category(model: &mut SettingsModel) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    let categories = model.page().categories;
    for category in categories {
        model.select(category);
        rows.extend(model.page().rows.into_iter().cloned());
    }
    rows
}

#[test]
fn every_descriptor_renders_exactly_one_row() {
    assert!(SETTING_DESCRIPTORS.len() >= DESCRIPTOR_FLOOR);
    let mut model = model(None);
    let mut keys = Vec::new();
    for scope in [SettingScope::Global, SettingScope::Repository] {
        model.set_scope(scope);
        let rows = visit_every_category(&mut model);
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|row| row.descriptor.scope == scope));
        keys.extend(rows.iter().map(|row| row.descriptor.id.key()));
    }
    let rendered = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), rendered);
    assert_eq!(rendered, SETTING_DESCRIPTORS.len());
}

#[test]
fn scope_switch_shows_inherited_then_overridden() {
    let overrides = RepositorySettings {
        structural_merge_enabled: Some(false),
        ..RepositorySettings::default()
    };
    let mut model = model(Some(&overrides));
    let global = model.row(DENSITY_KEY).expect("density row");
    assert_eq!(global.origin, Origin::Global);
    model.set_scope(SettingScope::Repository);
    let overridden = model.row(STRUCTURAL_MERGE_KEY).expect("override row");
    assert_eq!(overridden.origin, Origin::Overridden);
    assert_eq!(overridden.display, SettingDisplay::Toggle(false));
    let unset = model.row(AUTOMATIC_SYNC_KEY).expect("unset row");
    assert_eq!(unset.origin, Origin::Inherited);
    assert_eq!(unset.display, SettingDisplay::UnsetToggle);
    assert!(model.row(DENSITY_KEY).is_none());
}

#[test]
fn a_repository_identity_is_read_from_its_own_row() {
    let row = |scope, value: &str| SigningRow {
        key: SigningKey::UserName,
        scope,
        display: SettingDisplay::Text(value.to_owned()),
        effective: None,
    };
    let mut model = model(Some(&RepositorySettings::default()));
    model.signing =
        vec![row(SettingScope::Global, "Everywhere"), row(SettingScope::Repository, "Local")];
    model.set_scope(SettingScope::Repository);
    assert_eq!(model.display("user.name"), Some(&SettingDisplay::Text("Local".to_owned())));
}

#[test]
fn global_reset_restores_the_default_and_clears_modified() {
    let document = document(None);
    let write = document
        .change(
            SettingScope::Global,
            SettingEdit { key: DENSITY_KEY, change: SettingChange::Reset },
        )
        .expect("global reset");
    let SettingsWrite::App(app) = write else { panic!("global write") };
    assert_eq!(app.appearance.density, AppSettings::default().appearance.density);
    let row = document
        .rows(SettingScope::Global)
        .find(|row| row.descriptor.id.key() == DENSITY_KEY)
        .expect("density row");
    assert!(!row.modified);
}

#[gpui::test]
fn invalid_file_event_reports_once_and_clears_when_the_file_becomes_valid(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let settings_path = store::global_settings_path(&store).expect("path");
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    let invalid = || SettingsEvent::Invalid {
        path: settings_path.clone(),
        line: Some(INVALID_LINE),
        reason: INVALID_REASON.to_owned(),
    };
    let stale = SettingsEvent::Invalid {
        path: directory.path().join("closed-repository.toml"),
        line: None,
        reason: INVALID_REASON.to_owned(),
    };
    view.update(window_cx, |view, cx| view.apply_event(stale, cx));
    assert!(messages.read_with(window_cx, |messages, _| messages.entries().is_empty()));
    view.update(window_cx, |view, cx| view.apply_event(invalid(), cx));
    view.update(window_cx, |view, cx| view.apply_event(invalid(), cx));
    let reported = messages.read_with(window_cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter(|entry| {
                entry.key.as_ref().is_some_and(|key| key.kind == MessageKind::SettingsInvalid)
            })
            .map(|entry| (entry.summary.to_string(), entry.detail.clone()))
            .collect::<Vec<_>>()
    });
    assert_eq!(reported.len(), 1);
    assert_eq!(reported[0].0, copy::SETTINGS_INVALID.as_str());
    let detail = reported[0].1.as_ref().expect("detail").to_string();
    assert!(detail.contains(INVALID_REASON));
    view.update(window_cx, |view, cx| {
        view.apply_event(SettingsEvent::Changed(SettingScope::Global), cx)
    });
    let remaining = messages.read_with(window_cx, |messages, _| {
        messages
            .entries()
            .iter()
            .filter(|entry| {
                entry.key.as_ref().is_some_and(|key| key.kind == MessageKind::SettingsInvalid)
            })
            .count()
    });
    assert_eq!(remaining, 0);
}

#[gpui::test]
fn a_settings_reload_preserves_an_independent_pending_scale_preview(cx: &mut TestAppContext) {
    let (view, _, _directory, window_cx) = attached_settings(cx);
    let applied = applied_counter(&view, window_cx);
    font_edit_session(&view, window_cx);
    let stored = theme::palette().rem_size_px;
    click_support::click(
        window_cx,
        setting_control_id(SCALE_PERCENT_KEY, SETTING_CONTROL_TEXT).to_string(),
    );
    support::redraw(window_cx);
    window_cx.simulate_keystrokes(CLEAR_FIELD);
    window_cx.simulate_keystrokes("1 1 0");
    let previewed = theme::palette().rem_size_px;
    assert_eq!(previewed, stored * 1.1);
    view.update(window_cx, |view, cx| {
        view.apply_event(SettingsEvent::Changed(SettingScope::Global), cx)
    });
    support::redraw(window_cx);
    assert_eq!(applied.get(), 1);
    assert_eq!(theme::palette().rem_size_px, previewed);
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    assert_eq!(theme::palette().rem_size_px, stored);
}

#[gpui::test]
fn automatic_fetch_scope_is_a_dropdown_that_keeps_the_interval_in_place(cx: &mut TestAppContext) {
    let (view, _, _directory, window_cx) = attached_settings(cx);
    view.update(window_cx, |view, cx| {
        view.open_at(SettingsDestination::Category(SettingCategory::Git), cx)
    });
    support::redraw(window_cx);
    let key = SettingId::AutomaticFetchScope.key();
    let interval = setting_row_selector(SettingId::AutomaticFetchInterval.key());
    let before = support::bounds(window_cx, interval.clone()).expect("interval row");
    let options = view.read_with(window_cx, |view, _| match view.model().display(key) {
        Some(SettingDisplay::Choice { options, current }) => {
            assert_eq!(*current, SettingChoice::ActiveRepository);
            *options
        }
        other => panic!("scope choices: {other:?}"),
    });
    assert_eq!(options.len(), 3);
    assert!(support::bounds(window_cx, choice_id(key, 0).to_string()).is_none());
    click_support::click(window_cx, select_trigger_selector(key));
    support::redraw(window_cx);
    for (index, option) in options.iter().enumerate() {
        assert!(
            support::bounds(window_cx, choice_id(key, index).to_string()).is_some(),
            "missing scope {option:?}"
        );
    }
    assert_eq!(support::bounds(window_cx, interval.clone()).expect("open interval row"), before);
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    support::redraw(window_cx);
    assert!(support::bounds(window_cx, choice_id(key, 0).to_string()).is_none());
    click_support::click(window_cx, select_trigger_selector(key));
    support::redraw(window_cx);
    let all = options
        .iter()
        .position(|choice| *choice == SettingChoice::AllRepositories)
        .expect("all open tabs option");
    click_support::click(window_cx, choice_id(key, all).to_string());
    support::redraw(window_cx);
    view.update(window_cx, |view, cx| {
        view.apply_event(SettingsEvent::Changed(SettingScope::Global), cx)
    });
    support::redraw(window_cx);
    assert!(support::bounds(window_cx, choice_id(key, 0).to_string()).is_none());
    assert_eq!(support::bounds(window_cx, interval).expect("closed interval row"), before);
    view.read_with(window_cx, |view, _| {
        assert!(matches!(
            view.model().display(key),
            Some(SettingDisplay::Choice { current: SettingChoice::AllRepositories, .. })
        ));
        assert!(matches!(
            view.model().display(SettingId::AutomaticFetchInterval.key()),
            Some(SettingDisplay::Choice { current: SettingChoice::FifteenMinutes, .. })
        ));
    });
}

#[gpui::test]
fn each_ecosystem_is_an_ordinary_settings_row(cx: &mut TestAppContext) {
    let (view, _, _directory, window_cx) = attached_settings(cx);
    view.update(window_cx, |view, cx| {
        view.open_at(SettingsDestination::Category(SettingCategory::Dependencies), cx)
    });
    support::redraw(window_cx);
    let network = setting_row_selector(SettingId::DependencyNetworkMode.key());
    let network = support::bounds(window_cx, network).expect("advisory lookup row");
    assert!(!DEPENDENCY_ECOSYSTEMS.is_empty());
    for ecosystem in DEPENDENCY_ECOSYSTEMS {
        let selector = setting_entry_row_id(ecosystem.name()).to_string();
        let row = support::bounds(window_cx, selector).expect("ecosystem row");
        assert_eq!((row.left(), row.right()), (network.left(), network.right()));
        assert_eq!(row.size.height, network.size.height);
    }
}

fn attached_settings(
    cx: &mut TestAppContext,
) -> (
    gpui::Entity<SettingsView>,
    gpui::Entity<MessageCentre>,
    tempfile::TempDir,
    &mut VisualTestContext,
) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let reported = messages.clone();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    let (view, window_cx) = cx.add_window_view(move |_, cx| {
        SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    (view, reported, directory, window_cx)
}

fn font_edit_session(view: &gpui::Entity<SettingsView>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| theme::apply(&shared_types::durable::AppearanceSettings::default(), cx));
    view.update(cx, |view, cx| {
        view.open_at(SettingsDestination::Category(SettingCategory::Appearance), cx)
    });
    support::redraw(cx);
    click_support::click(cx, setting_control_id(FONT_SIZE_KEY, SETTING_CONTROL_TEXT).to_string());
    support::redraw(cx);
}

fn applied_counter(
    view: &gpui::Entity<SettingsView>,
    cx: &mut VisualTestContext,
) -> Rc<std::cell::Cell<usize>> {
    let applied = Rc::new(std::cell::Cell::new(0_usize));
    let counter = applied.clone();
    cx.update(|_, cx| {
        cx.subscribe(view, move |_, _: &SettingsApplied, cx| {
            counter.set(counter.get() + 1);
            theme::apply(&shared_types::durable::AppearanceSettings::default(), cx);
        })
        .detach()
    });
    applied
}

const FONT_SIZE_KEY: &str = SettingId::FontSizePx.key();

const SCALE_PERCENT_KEY: &str = SettingId::ScalePercent.key();

const CLEAR_FIELD: &str = "backspace backspace backspace backspace backspace backspace";
