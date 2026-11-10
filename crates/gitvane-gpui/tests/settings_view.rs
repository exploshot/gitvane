use std::mem::discriminant;
use std::rc::Rc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::setting_row_selector;
use gitvane_gpui::jobs::BackgroundJobs;
use gitvane_gpui::messages::{MessageCentre, MessageKind};
use gitvane_gpui::model::{RepositoryTarget, SettingsModel, SettingsState};
use gitvane_gpui::molecules::{SettingRowHandlers, setting_row};
use gitvane_gpui::views::SettingsView;
use gpui::prelude::*;
use gpui::{Context, TestAppContext, VisualTestContext, Window};
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingScope};
use shared_types::{AppSettings, RepositorySettings};
use workspace_runtime::settings_document::{
    Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingsDocument,
};
use workspace_runtime::settings_watch::{EffectiveSettings, SettingsEvent, Sourced};

const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const OS_SANDBOX_KEY: &str = "osSandboxAgentsEnabled";
const FETCH_PRUNE_KEY: &str = "git.fetch.prune";
const DENSITY_KEY: &str = "appearance.density";
const DESCRIPTOR_FLOOR: usize = 30;
const DISPLAY_KIND_COUNT: usize = 6;
const SANDBOX_QUERY: &str = "SANDBOX";
const NO_MATCH_QUERY: &str = "zzzz-no-such-setting";
const INVALID_LINE: u32 = 3;
const INVALID_REASON: &str = "expected a table";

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
            [descriptor.label, descriptor.key, descriptor.description]
                .iter()
                .any(|field| field.to_lowercase().contains(&needle))
        );
    }
    model.set_query(NO_MATCH_QUERY.to_owned());
    let page = model.page();
    assert!(page.categories.is_empty());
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
        let handlers =
            SettingRowHandlers { edit: Rc::new(|_, _| {}), begin_text: Rc::new(|_, _| {}) };
        gpui::div()
            .flex()
            .flex_col()
            .children(self.rows.iter().map(|row| setting_row(row, self.scope, None, &handlers)))
    }
}

fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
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
    redraw(window_cx);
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
