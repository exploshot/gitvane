mod support;

use std::ffi::OsString;
use std::mem::discriminant;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::rc::Rc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    KEY_ESCAPE, SETTINGS_CLOSE_ID, SETTINGS_UNAVAILABLE_SELECTOR, setting_row_selector,
};
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::managed::ManagedBackend;
use gitvane_gpui::messages::{MessageCentre, MessageKind};
use gitvane_gpui::model::{
    EffectInputs, ManagedPage, ManagedState, RepositoryTarget, SettingsDestination, SettingsModel,
    SettingsState, ShellNavigation, ShellPage, live_effect,
};
use gitvane_gpui::organisms::{SettingRowHandlers, SettingRowState, setting_row};
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gitvane_gpui::views::{SettingsClosed, SettingsView};
use gpui::prelude::*;
use gpui::{Context, TestAppContext, VisualTestContext, Window};
use shared_types::AgentSettingsStatus;
use shared_types::agent_runtime::IsolationClass;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingCategory, SettingScope};
use shared_types::{
    AppSettings, EffectiveSigningValues, RepositorySettings, SigningFormat, SigningSettings,
    SigningValues, SourcedSigningValue,
};
use workspace_runtime::settings_document::{
    Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingValue, SettingsDocument,
};
use workspace_runtime::settings_watch::{EffectiveSettings, SettingsEvent, Sourced};

use workspace_runtime::signing_rows::{SigningKey, signing_rows};

const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const OS_SANDBOX_KEY: &str = "osSandboxAgentsEnabled";
const FETCH_PRUNE_KEY: &str = "git.fetch.prune";
const DENSITY_KEY: &str = "appearance.density";
const DESCRIPTOR_FLOOR: usize = 30;
const DISPLAY_KIND_COUNT: usize = 8;
const SANDBOX_QUERY: &str = "SANDBOX";
const NO_MATCH_QUERY: &str = "zzzz-no-such-setting";
const NON_UTF8_BYTE: u8 = 0xff;
const INVALID_LINE: u32 = 3;
const INVALID_REASON: &str = "expected a table";

const SIGNING_QUERY: &str = "signing key";

const EFFECT_CATEGORIES: [SettingCategory; 6] = [
    SettingCategory::General,
    SettingCategory::Appearance,
    SettingCategory::Performance,
    SettingCategory::Agents,
    SettingCategory::Sandboxing,
    SettingCategory::Worktrees,
];
const SHORTCUT_COUNT: usize = 7;

const LOCAL_LEVEL: &str = "local";

fn effective() -> EffectiveSettings {
    EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
        os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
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
    for entry in categories {
        model.select(entry.category);
        let page = model.page();
        assert_eq!(page.rows.len(), entry.count);
        rows.extend(page.rows.into_iter().cloned());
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
        keys.extend(rows.iter().map(|row| row.descriptor.key));
    }
    let rendered = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), rendered);
    assert_eq!(rendered, SETTING_DESCRIPTORS.len());
}

#[test]
fn search_narrows_categories_and_rows_over_label_key_and_description() {
    let mut model = model(None);
    let unfiltered = model.page().categories.len();
    let unfiltered_rows = visit_every_category(&mut model).len();
    assert!(unfiltered > 1);
    model.set_query(SANDBOX_QUERY.to_owned());
    let narrowed = model.page().categories.len();
    let narrowed_rows = visit_every_category(&mut model);
    assert!(!narrowed_rows.is_empty());
    assert!(narrowed < unfiltered);
    assert!(narrowed_rows.len() < unfiltered_rows);
    let needle = SANDBOX_QUERY.to_lowercase();
    for row in &narrowed_rows {
        let descriptor = row.descriptor;
        assert!(
            [
                descriptor.label,
                descriptor.key,
                descriptor.description,
                copy::category_label(descriptor.category),
            ]
            .iter()
            .any(|field| field.to_lowercase().contains(&needle))
        );
    }
    model.set_query(NO_MATCH_QUERY.to_owned());
    let page = model.page();
    assert!(page.categories.is_empty());
    assert!(page.pages.is_empty());
    assert!(page.rows.is_empty());
    assert!(page.selected.is_none());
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
    let inherited = model.row(OS_SANDBOX_KEY).expect("inherited row");
    assert_eq!(inherited.origin, Origin::Inherited);
    assert_eq!(inherited.display, SettingDisplay::Toggle(true));
    let unset = model.row(FETCH_PRUNE_KEY).expect("unset row");
    assert_eq!(unset.origin, Origin::Inherited);
    assert_eq!(unset.display, SettingDisplay::UnsetToggle);
    assert!(model.row(DENSITY_KEY).is_none());
}

#[test]
fn unavailable_state_renders_no_rows() {
    let model = SettingsModel::new(SettingsState::Unavailable, RepositoryTarget::None);
    let page = model.page();
    assert!(!page.categories.is_empty());
    assert!(page.rows.is_empty());
    assert!(model.row(DENSITY_KEY).is_none());
}

#[test]
fn document_refuses_reset_of_a_global_setting() {
    let document = document(None);
    assert!(
        document
            .change(
                SettingScope::Global,
                SettingEdit { key: DENSITY_KEY, change: SettingChange::Reset },
            )
            .is_err()
    );
}

struct RowHost {
    rows: Vec<SettingRow>,
    scope: SettingScope,
}

impl Render for RowHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let handlers = SettingRowHandlers {
            edit: Rc::new(|_, _| {}),
            begin: Rc::new(|_, _| {}),
            shortcut: Rc::new(|_, _| {}),
        };
        let shortcuts = ShortcutRegistry::defaults(Platform::Other);
        gpui::div().flex().flex_col().children(self.rows.iter().map(|row| {
            setting_row(
                row,
                self.scope,
                SettingRowState {
                    editing: None,
                    recording: None,
                    shortcuts: &shortcuts,
                    agent_status: None,
                },
                &handlers,
            )
        }))
    }
}

fn one_row_per_display_kind(document: &SettingsDocument) -> Vec<SettingRow> {
    let mut chosen: Vec<SettingRow> = Vec::new();
    for scope in [SettingScope::Global, SettingScope::Repository] {
        for row in document.rows(scope) {
            if !chosen.iter().any(|seen| discriminant(&seen.display) == discriminant(&row.display))
            {
                chosen.push(row.clone());
            }
        }
    }
    chosen
}

#[gpui::test]
fn every_display_kind_renders_its_row(cx: &mut TestAppContext) {
    let rows = one_row_per_display_kind(&document(None));
    assert_eq!(rows.len(), DISPLAY_KIND_COUNT);
    let selectors: Vec<String> =
        rows.iter().map(|row| setting_row_selector(row.descriptor.key)).collect();
    let (_, window_cx) =
        cx.add_window_view(move |_, _| RowHost { rows, scope: SettingScope::Global });
    support::redraw(window_cx);
    for selector in selectors {
        let leaked: &'static str = Box::leak(selector.clone().into_boxed_str());
        assert!(window_cx.debug_bounds(leaked).is_some(), "no row for {selector}");
    }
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
    assert_eq!(reported[0].0, copy::SETTINGS_INVALID);
    let detail = reported[0].1.as_ref().expect("detail").to_string();
    assert!(detail.contains(&format!(":{INVALID_LINE}")));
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

fn non_utf8_common() -> PathBuf {
    PathBuf::from(OsString::from_vec(vec![NON_UTF8_BYTE]))
}

fn summaries(messages: &gpui::Entity<MessageCentre>, cx: &mut VisualTestContext) -> Vec<String> {
    messages.read_with(cx, |messages, _| {
        messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
    })
}

fn count(summaries: &[String], summary: &str) -> usize {
    summaries.iter().filter(|candidate| candidate.as_str() == summary).count()
}

#[gpui::test]
fn load_error_reaches_the_message_centre_and_page_shows_only_copy(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| {
            SettingsView::new(
                store,
                messages,
                jobs,
                RepositoryTarget::Resolved(non_utf8_common()),
                cx,
            )
        }
    });
    support::redraw(window_cx);
    let reported = summaries(&messages, window_cx);
    assert_eq!(count(&reported, copy::SETTINGS_LOAD_FAILED), 1);
    assert_eq!(
        view.read_with(window_cx, |view, _| view.model().state().clone()),
        SettingsState::Unavailable
    );
    assert!(window_cx.debug_bounds(SETTINGS_UNAVAILABLE_SELECTOR).is_some());
    for descriptor in SETTING_DESCRIPTORS {
        let selector: &'static str =
            Box::leak(setting_row_selector(descriptor.key).into_boxed_str());
        assert!(window_cx.debug_bounds(selector).is_none());
    }
    view.update(window_cx, |view, cx| view.set_target(RepositoryTarget::None, cx));
    let recovered = summaries(&messages, window_cx);
    assert_eq!(count(&recovered, copy::SETTINGS_LOAD_FAILED), 0);
    assert!(matches!(
        view.read_with(window_cx, |view, _| view.model().state().clone()),
        SettingsState::Loaded(_)
    ));
}

#[gpui::test]
fn unresolved_target_reaches_the_message_centre_and_clears_on_recovery(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    view.update(window_cx, |view, cx| view.target_unresolved("not a repository".to_owned(), cx));
    support::redraw(window_cx);
    let reported = summaries(&messages, window_cx);
    assert_eq!(count(&reported, copy::SETTINGS_REPOSITORY_UNAVAILABLE), 1);
    assert_eq!(
        view.read_with(window_cx, |view, _| view.model().target().clone()),
        RepositoryTarget::Unresolved
    );
    view.update(window_cx, |view, cx| {
        view.apply_event(SettingsEvent::Changed(SettingScope::Global), cx)
    });
    let after_reload = summaries(&messages, window_cx);
    assert_eq!(count(&after_reload, copy::SETTINGS_REPOSITORY_UNAVAILABLE), 1);
    view.update(window_cx, |view, cx| view.set_target(RepositoryTarget::None, cx));
    let recovered = summaries(&messages, window_cx);
    assert_eq!(count(&recovered, copy::SETTINGS_REPOSITORY_UNAVAILABLE), 0);
}

#[gpui::test]
fn event_attribution_failures_reach_the_message_centre(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| {
            SettingsView::new(
                store,
                messages,
                jobs,
                RepositoryTarget::Resolved(non_utf8_common()),
                cx,
            )
        }
    });
    let unrelated = || SettingsEvent::Invalid {
        path: directory.path().join("unrelated.toml"),
        line: None,
        reason: INVALID_REASON.to_owned(),
    };
    view.update(window_cx, |view, cx| view.apply_event(unrelated(), cx));
    let errored = summaries(&messages, window_cx);
    assert_eq!(count(&errored, copy::SETTINGS_EVENT_UNRESOLVED), 1);

    let resolvable = directory.path().to_path_buf();
    view.update(window_cx, |view, cx| view.set_target(RepositoryTarget::Resolved(resolvable), cx));
    assert!(view.read_with(window_cx, |view, _| view.model().common().is_some()));
    messages.update(window_cx, |messages, cx| messages.clear(cx));
    view.update(window_cx, |view, cx| view.apply_event(unrelated(), cx));
    let mismatched = summaries(&messages, window_cx);
    assert_eq!(count(&mismatched, copy::SETTINGS_EVENT_UNRESOLVED), 1);
}

#[test]
fn cached_matches_follow_scope_and_query_changes() {
    let mut model = model(None);
    let expected = |scope: SettingScope, needle: &str| {
        SETTING_DESCRIPTORS
            .iter()
            .filter(|descriptor| {
                descriptor.scope == scope
                    && [
                        descriptor.label,
                        descriptor.key,
                        descriptor.description,
                        copy::category_label(descriptor.category),
                    ]
                    .iter()
                    .any(|field| field.to_lowercase().contains(needle))
            })
            .count()
    };
    let total = |model: &mut SettingsModel| {
        model.page().categories.iter().map(|entry| entry.count).sum::<usize>()
    };
    let global_all = expected(SettingScope::Global, "");
    assert_eq!(total(&mut model), global_all);
    model.set_query(SANDBOX_QUERY.to_owned());
    let global_sandbox = expected(SettingScope::Global, &SANDBOX_QUERY.to_lowercase());
    assert!(global_sandbox > 0 && global_sandbox < global_all);
    assert_eq!(total(&mut model), global_sandbox);
    model.set_scope(SettingScope::Repository);
    let repository_sandbox = expected(SettingScope::Repository, &SANDBOX_QUERY.to_lowercase());
    assert!(repository_sandbox > 0);
    assert_ne!(global_sandbox, repository_sandbox);
    assert_eq!(total(&mut model), repository_sandbox);
    model.set_query(String::new());
    let repository_all = expected(SettingScope::Repository, "");
    assert_ne!(repository_all, global_all);
    assert_ne!(repository_all, repository_sandbox);
    assert_eq!(total(&mut model), repository_all);
    model.set_scope(SettingScope::Global);
    assert_eq!(total(&mut model), global_all);
}

#[gpui::test]
fn reset_all_shortcuts_failure_reaches_the_message_centre(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| {
            SettingsView::new(
                store,
                messages,
                jobs,
                RepositoryTarget::Resolved(non_utf8_common()),
                cx,
            )
        }
    });
    support::redraw(window_cx);
    assert_eq!(count(&summaries(&messages, window_cx), copy::SETTINGS_SHORTCUT_REJECTED), 0);
    view.update(window_cx, |view, cx| view.reset_all_shortcuts(cx));
    support::redraw(window_cx);
    assert_eq!(count(&summaries(&messages, window_cx), copy::SETTINGS_SHORTCUT_REJECTED), 1);
}

#[gpui::test]
fn a_good_edit_dismisses_the_earlier_failure_for_that_key(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view({
        let messages = messages.clone();
        move |_, cx| SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    let edit = |change| SettingEdit { key: STRUCTURAL_MERGE_KEY, change };
    assert_eq!(count(&summaries(&messages, window_cx), copy::SETTINGS_WRITE_FAILED), 0);
    view.update(window_cx, |view, cx| {
        view.apply_edit(edit(SettingChange::Set(SettingValue::Number(1))), cx)
    });
    support::redraw(window_cx);
    assert_eq!(count(&summaries(&messages, window_cx), copy::SETTINGS_WRITE_FAILED), 1);
    view.update(window_cx, |view, cx| {
        view.apply_edit(edit(SettingChange::Set(SettingValue::Toggle(true))), cx)
    });
    support::redraw(window_cx);
    assert_eq!(count(&summaries(&messages, window_cx), copy::SETTINGS_WRITE_FAILED), 0);
}

const OPENED_CATEGORY: SettingCategory = SettingCategory::Keyboard;
const OPENED_MANAGED: ManagedPage = ManagedPage::About;

#[gpui::test]
fn open_at_selects_the_category_and_close_control_emits_closed(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view(move |_, cx| {
        SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    let closed = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let counter = closed.clone();
    window_cx.update(|_, cx| {
        cx.subscribe(&view, move |_, _: &SettingsClosed, _| counter.set(counter.get() + 1)).detach()
    });
    let categories = view.read_with(window_cx, |view, _| view.model().page().categories.len());
    assert!(categories > 1);
    let initial = view.read_with(window_cx, |view, _| view.model().page().selected);
    assert_ne!(initial, Some(OPENED_CATEGORY));
    view.update(window_cx, |view, cx| {
        view.open_at(SettingsDestination::Category(OPENED_CATEGORY), cx)
    });
    let opened = view.read_with(window_cx, |view, _| view.model().page().selected);
    assert_eq!(opened, Some(OPENED_CATEGORY));
    assert!(view.read_with(window_cx, |view, _| view.managed_page().is_none()));
    support::redraw(window_cx);
    assert_eq!(closed.get(), 0);
    support::click(window_cx, SETTINGS_CLOSE_ID.to_owned());
    window_cx.run_until_parked();
    assert_eq!(closed.get(), 1);
}

#[gpui::test]
fn open_at_a_managed_page_selects_it_once_a_backend_is_attached(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let data_dir = directory.path().join("state");
    let store = std::sync::Arc::new(store::open_app_sql_store(&data_dir).expect("store"));
    let tokio = tokio::runtime::Runtime::new().expect("tokio runtime");
    let environment =
        ProviderEnvironment::from_store(std::sync::Arc::clone(&store)).expect("environment");
    let backend = ManagedBackend::new(
        tokio.handle().clone(),
        std::sync::Arc::clone(&store),
        std::sync::Arc::clone(environment.provider()),
        data_dir,
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view(move |_, cx| {
        SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    let destination = SettingsDestination::Managed(OPENED_MANAGED);
    view.update(window_cx, |view, cx| view.open_at(destination, cx));
    assert!(view.read_with(window_cx, |view, _| view.managed_page().is_none()));
    view.update(window_cx, |view, cx| view.attach_managed(backend, cx));
    view.update(window_cx, |view, cx| view.open_at(destination, cx));
    assert_eq!(view.read_with(window_cx, |view, _| view.managed_page()), Some(OPENED_MANAGED));
    view.update(window_cx, |view, cx| {
        view.open_at(SettingsDestination::Category(OPENED_CATEGORY), cx)
    });
    assert_eq!(
        view.read_with(window_cx, |view, _| view.model().page().selected),
        Some(OPENED_CATEGORY)
    );
}

#[gpui::test]
fn escape_closes_settings_when_no_edit_or_recording_is_active(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("directory");
    let store = std::sync::Arc::new(
        store::open_app_sql_store(&directory.path().join("state")).expect("store"),
    );
    let messages = cx.new(|_| MessageCentre::new());
    let jobs = cx.new(|_| BackgroundJobs::new());
    let (view, window_cx) = cx.add_window_view(move |_, cx| {
        SettingsView::new(store, messages, jobs, RepositoryTarget::None, cx)
    });
    let closed = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let counter = closed.clone();
    window_cx.update(|_, cx| {
        cx.subscribe(&view, move |_, _: &SettingsClosed, _| counter.set(counter.get() + 1)).detach()
    });
    window_cx.update(|window, cx| view.update(cx, |view, cx| view.focus(window, cx)));
    support::redraw(window_cx);
    window_cx.simulate_keystrokes(KEY_ESCAPE);
    assert_eq!(closed.get(), 1);
}

#[test]
fn closing_settings_returns_to_the_page_open_before_settings() {
    let mut navigation = ShellNavigation::new();
    assert_eq!(navigation.page(), ShellPage::Workspace);
    navigation.select(ShellPage::Settings);
    assert_eq!(navigation.page(), ShellPage::Settings);
    navigation.select(ShellPage::Settings);
    navigation.close_settings();
    assert_eq!(navigation.page(), ShellPage::Workspace);
    navigation.close_settings();
    assert_eq!(navigation.page(), ShellPage::Workspace);
}

#[test]
fn scope_switch_keeps_the_selected_category_when_the_scope_has_it() {
    let mut model = model(None);
    let shared: Vec<SettingCategory> = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.scope == SettingScope::Global)
        .map(|descriptor| descriptor.category)
        .filter(|category| {
            SETTING_DESCRIPTORS.iter().any(|descriptor| {
                descriptor.scope == SettingScope::Repository && descriptor.category == *category
            })
        })
        .collect();
    assert!(!shared.is_empty());
    let first = model.page().selected.expect("first category");
    let chosen = shared.iter().copied().find(|category| *category != first);
    let chosen = chosen.unwrap_or(first);
    model.select(chosen);
    model.set_scope(SettingScope::Repository);
    assert_eq!(model.page().selected, Some(chosen));
    model.set_scope(SettingScope::Global);
    assert_eq!(model.page().selected, Some(chosen));
}

#[test]
fn search_matches_category_names() {
    let mut model = model(None);
    let category = SettingCategory::Sandboxing;
    let label = copy::category_label(category);
    let in_category = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.scope == SettingScope::Global)
        .filter(|descriptor| descriptor.category == category)
        .count();
    assert!(in_category > 0);
    model.set_query(label.to_uppercase());
    let page = model.page();
    let entry =
        page.categories.iter().find(|entry| entry.category == category).expect("category listed");
    assert_eq!(entry.count, in_category);
}

#[test]
fn search_filters_managed_pages_and_no_match_needs_both_empty() {
    let mut model = model(None);
    assert_eq!(model.page().pages, ManagedPage::ALL.to_vec());
    let target = ManagedPage::GitAccounts;
    model.set_query(copy::page_label(target).to_uppercase());
    let page = model.page();
    assert!(page.pages.contains(&target));
    assert!(page.pages.len() < ManagedPage::ALL.len());
    model.set_query(NO_MATCH_QUERY.to_owned());
    let page = model.page();
    assert!(page.pages.is_empty() && page.categories.is_empty());
}

fn sourced(value: &str, level: Option<&str>) -> SourcedSigningValue {
    SourcedSigningValue { value: Some(value.to_owned()), level: level.map(str::to_owned) }
}

fn signing_settings() -> SigningSettings {
    SigningSettings {
        global: SigningValues {
            format: SigningFormat::Ssh,
            key: Some("global-key".to_owned()),
            commit_sign: true,
            tag_sign: false,
            gpg_program: None,
            ssh_program: None,
        },
        effective: Some(EffectiveSigningValues {
            format: sourced("ssh", Some(LOCAL_LEVEL)),
            key: sourced("local-key", Some(LOCAL_LEVEL)),
            commit_sign: sourced("true", Some("global")),
            tag_sign: sourced("false", None),
            gpg_program: SourcedSigningValue { value: None, level: None },
            ssh_program: SourcedSigningValue { value: None, level: None },
        }),
    }
}

#[test]

fn signing_rows_carry_global_values_and_the_effective_source() {
    let rows = signing_rows(&signing_settings());
    assert_eq!(rows.len(), SigningKey::ALL.len());
    let keys: std::collections::BTreeSet<&str> =
        rows.iter().map(|row| row.key.config_key()).collect();
    assert_eq!(keys.len(), rows.len());
    assert!(rows.iter().all(|row| row.effective.is_some()));
    let key = rows.iter().find(|row| row.key == SigningKey::Key).expect("key row");
    assert_eq!(key.display, SettingDisplay::Text("global-key".to_owned()));
    assert_eq!(key.effective.as_ref().and_then(|value| value.level.as_deref()), Some(LOCAL_LEVEL));
    let global_only = SigningSettings { effective: None, ..signing_settings() };
    assert!(signing_rows(&global_only).iter().all(|row| row.effective.is_none()));
}

#[test]

fn signing_rows_join_the_git_category_and_follow_the_query() {
    let mut model = model(None);
    let git_count = |model: &SettingsModel| {
        model
            .page()
            .categories
            .iter()
            .find(|entry| entry.category == SettingCategory::Git)
            .map(|entry| entry.count)
    };
    let before = git_count(&model).expect("git descriptors");
    model.set_signing(signing_rows(&signing_settings()));
    assert_eq!(git_count(&model), Some(before + SigningKey::ALL.len()));
    model.select(SettingCategory::Git);
    let page = model.page();
    assert_eq!(page.rows.len(), before);
    assert_eq!(page.signing.len(), SigningKey::ALL.len());
    model.set_query(SIGNING_QUERY.to_owned());
    let page = model.page();
    assert_eq!(page.selected, Some(SettingCategory::Git));
    assert!(page.rows.iter().all(|row| SigningKey::from_config_key(row.descriptor.key).is_none()));
    assert_eq!(page.signing.len(), 1);
    assert_eq!(
        model.display(SigningKey::Key.config_key()),
        Some(&SettingDisplay::Text("global-key".to_owned()))
    );
    model.set_scope(SettingScope::Repository);
    assert!(model.page().signing.is_empty());
}

fn effect_inputs<'a>(
    model: &'a SettingsModel,
    selected: Option<SettingCategory>,
    managed: Option<(ManagedPage, &'a ManagedState)>,
    agent_status: Option<&'a AgentSettingsStatus>,
) -> EffectInputs<'a> {
    EffectInputs {
        model,
        selected,
        managed,
        agent_status,
        repository: None,
        shortcuts: SHORTCUT_COUNT,
    }
}

#[test]
fn live_effect_has_one_line_per_global_row_of_each_category() {
    let model = model(None);
    let mut populated = 0;
    for category in EFFECT_CATEGORIES {
        let cards = live_effect(&effect_inputs(&model, Some(category), None, None)).expect("cards");
        let expected = model.global_rows(category).count();
        assert!(expected > 0, "{category:?}");
        assert_eq!(cards.len(), 1, "{category:?}");
        assert_eq!(cards[0].heading, copy::category_label(category));
        assert_eq!(cards[0].lines.len(), expected, "{category:?}");
        populated += cards[0].lines.len();
    }
    assert!(populated >= EFFECT_CATEGORIES.len());
}

#[test]
fn live_effect_names_the_current_density() {
    let model = model(None);
    let cards = live_effect(&effect_inputs(&model, Some(SettingCategory::Appearance), None, None))
        .expect("cards");
    let density = model.row(DENSITY_KEY).expect("density row");
    let SettingDisplay::Choice { current, .. } = &density.display else {
        panic!("density is a choice")
    };
    assert!(cards[0].lines.contains(&copy::effect_line(density.descriptor.label, current)));
}

#[test]
fn live_effect_is_empty_while_settings_are_unavailable_and_for_uncarded_pages() {
    let unavailable = SettingsModel::new(SettingsState::Unavailable, RepositoryTarget::None);
    let cards =
        live_effect(&effect_inputs(&unavailable, Some(SettingCategory::General), None, None))
            .expect("cards");
    assert!(cards.is_empty());
    let loaded = model(None);
    let review = live_effect(&effect_inputs(&loaded, Some(SettingCategory::Review), None, None))
        .expect("cards");
    assert!(review.is_empty());
    let loading = ManagedState::Loading;
    let accounts = live_effect(&effect_inputs(
        &loaded,
        None,
        Some((ManagedPage::GitAccounts, &loading)),
        None,
    ))
    .expect("cards");
    assert!(accounts.is_empty());
}

#[test]
fn live_effect_counts_accounts_and_shortcuts() {
    let loaded = model(None);
    let accounts = ManagedState::Loaded(Vec::new());
    let cards = live_effect(&effect_inputs(
        &loaded,
        None,
        Some((ManagedPage::GitAccounts, &accounts)),
        None,
    ))
    .expect("cards");
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].lines, vec!["0".to_owned()]);
    let keyboard =
        live_effect(&effect_inputs(&loaded, Some(SettingCategory::Keyboard), None, None))
            .expect("cards");
    assert_eq!(keyboard[0].lines[0], SHORTCUT_COUNT.to_string());
}

#[test]
fn live_effect_sandboxing_reports_the_backend_and_forced_network_off() {
    let loaded = model(None);
    let status = AgentSettingsStatus {
        codex_installed: None,
        claude_code_installed: None,
        effective_backend: Some(IsolationClass::OsSandbox),
        fallback_reason: None,
        mcp_endpoint_enabled: false,
        mcp_endpoint_address: None,
    };
    let with = live_effect(&effect_inputs(
        &loaded,
        Some(SettingCategory::Sandboxing),
        None,
        Some(&status),
    ))
    .expect("cards");
    let without =
        live_effect(&effect_inputs(&loaded, Some(SettingCategory::Sandboxing), None, None))
            .expect("cards");
    assert_eq!(with[0].lines.len(), without[0].lines.len() + 2);
    assert!(
        with[0].lines.contains(&copy::effect_line(copy::EFFECT_NETWORK, copy::EFFECT_NETWORK_OFF))
    );
}
