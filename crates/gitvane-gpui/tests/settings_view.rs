use gitvane_gpui::model::{
    Origin, RepositoryTarget, SettingChange, SettingEdit, SettingRow, SettingValue,
    SettingsDocument, SettingsModel, SettingsState, SettingsWrite, stepped,
};
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use shared_types::{AppSettings, RepositorySettings};
use workspace_runtime::repository_settings;
use workspace_runtime::settings_watch::{EffectiveSettings, Sourced};

const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const OS_SANDBOX_KEY: &str = "osSandboxAgentsEnabled";
const FETCH_PRUNE_KEY: &str = "git.fetch.prune";
const DENSITY_KEY: &str = "appearance.density";
const DESCRIPTOR_FLOOR: usize = 30;
const SANDBOX_QUERY: &str = "SANDBOX";
const NO_MATCH_QUERY: &str = "zzzz-no-such-setting";

fn effective() -> EffectiveSettings {
    EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
        os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
    }
}

fn document(repository: Option<&RepositorySettings>) -> SettingsDocument {
    SettingsDocument::new(&effective(), repository).expect("document")
}

fn model(repository: Option<&RepositorySettings>) -> SettingsModel {
    SettingsModel::new(
        SettingsState::Loaded(document(repository)),
        RepositoryTarget::Unresolved(String::new()),
    )
}

fn all_rows(model: &mut SettingsModel) -> Vec<SettingRow> {
    let mut rows = Vec::new();
    for entry in model.categories() {
        model.select(entry.category);
        let page = model.rows();
        assert_eq!(page.len(), entry.count);
        rows.extend(page);
    }
    rows
}

fn row(model: &mut SettingsModel, key: &str) -> SettingRow {
    let matching: Vec<SettingRow> =
        all_rows(model).into_iter().filter(|row| row.descriptor.key == key).collect();
    assert_eq!(matching.len(), 1, "expected one row for {key}");
    matching[0].clone()
}

#[test]
fn every_descriptor_renders_exactly_one_row() {
    assert!(SETTING_DESCRIPTORS.len() >= DESCRIPTOR_FLOOR);
    let mut model = model(None);
    let mut keys = Vec::new();
    for scope in [SettingScope::Global, SettingScope::Repository] {
        model.set_scope(scope);
        let rows = all_rows(&mut model);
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
    let unfiltered = model.categories();
    let unfiltered_rows = all_rows(&mut model).len();
    assert!(unfiltered.len() > 1);
    model.set_query(SANDBOX_QUERY.to_owned());
    let narrowed = model.categories();
    let narrowed_rows = all_rows(&mut model);
    assert!(!narrowed_rows.is_empty());
    assert!(narrowed.len() < unfiltered.len());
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
    assert!(model.categories().is_empty());
    assert!(model.rows().is_empty());
}

#[test]
fn scope_switch_shows_inherited_then_overridden() {
    let overrides = RepositorySettings {
        structural_merge_enabled: Some(false),
        ..RepositorySettings::default()
    };
    let mut model = model(Some(&overrides));
    model.set_scope(SettingScope::Global);
    let global = row(&mut model, DENSITY_KEY);
    assert_eq!(global.origin, Origin::Global);
    model.set_scope(SettingScope::Repository);
    let overridden = row(&mut model, STRUCTURAL_MERGE_KEY);
    assert_eq!(overridden.origin, Origin::Overridden);
    assert_eq!(overridden.value, SettingValue::Toggle(false));
    let inherited = row(&mut model, OS_SANDBOX_KEY);
    assert_eq!(inherited.origin, Origin::Inherited);
    assert_eq!(inherited.value, SettingValue::Toggle(true));
    let unset = row(&mut model, FETCH_PRUNE_KEY);
    assert_eq!(unset.origin, Origin::Inherited);
    assert_eq!(unset.value, SettingValue::Unset);
}

#[test]
fn reset_dispatches_repository_write_that_clears_the_override() {
    let overrides = RepositorySettings {
        structural_merge_enabled: Some(false),
        os_sandbox_agents_enabled: Some(true),
        ..RepositorySettings::default()
    };
    let mut model = model(Some(&overrides));
    model.set_scope(SettingScope::Repository);
    let write = model
        .change(SettingEdit { key: STRUCTURAL_MERGE_KEY, change: SettingChange::Reset })
        .expect("reset");
    let expected = RepositorySettings {
        structural_merge_enabled: None,
        os_sandbox_agents_enabled: Some(true),
        ..RepositorySettings::default()
    };
    assert_eq!(write, SettingsWrite::Repository(expected));

    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let common = directory.path().join("repository.git");
    repository_settings::write(&store, &common, overrides).expect("seed");
    write.apply(&store, Some(&common)).expect("apply");
    assert_eq!(repository_settings::read(&store, &common).expect("read"), expected);
}

#[test]
fn global_edit_dispatches_app_write_and_wrong_scope_is_refused() {
    let mut model = model(None);
    let write = model
        .change(SettingEdit {
            key: DENSITY_KEY,
            change: SettingChange::Set(SettingValue::Choice("compact".to_owned())),
        })
        .expect("edit");
    let SettingsWrite::App(settings) = write else {
        panic!("expected an app write");
    };
    assert_ne!(settings, AppSettings::default());
    model.set_scope(SettingScope::Repository);
    assert!(
        model
            .change(SettingEdit {
                key: DENSITY_KEY,
                change: SettingChange::Set(SettingValue::Choice("compact".to_owned())),
            })
            .is_err()
    );
}

#[test]
fn unavailable_state_renders_no_rows_and_refuses_edits() {
    let model = SettingsModel::new(
        SettingsState::Unavailable("settings file unreadable".to_owned()),
        RepositoryTarget::None,
    );
    assert!(!model.categories().is_empty());
    assert!(model.rows().is_empty());
    assert!(model.change(SettingEdit { key: DENSITY_KEY, change: SettingChange::Reset }).is_err());
}

#[test]
fn stepper_clamps_to_descriptor_bounds() {
    let numbers: Vec<SettingKind> = SETTING_DESCRIPTORS
        .iter()
        .map(|descriptor| descriptor.kind)
        .filter(|kind| matches!(kind, SettingKind::Number { .. }))
        .collect();
    assert!(!numbers.is_empty());
    for kind in numbers {
        let SettingKind::Number { min, max, step, .. } = kind else {
            panic!("filtered to numbers");
        };
        assert_eq!(stepped(min, kind, false), min);
        assert_eq!(stepped(max, kind, true), max);
        assert_eq!(stepped(min, kind, true), min.saturating_add(step).min(max));
    }
}
