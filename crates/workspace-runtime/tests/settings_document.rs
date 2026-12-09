use shared_errors::{Error, SettingsEditRejection};
use shared_types::settings_id::SettingChoice;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use shared_types::{
    AppSettings, Ecosystem, RepositorySettings, ReviewDerivationRule, ReviewRelationKind,
};
use workspace_runtime::repository_settings;
use workspace_runtime::settings_document::{
    NumberBounds, SettingChange, SettingDisplay, SettingEdit, SettingValue, SettingsDocument,
    SettingsWrite, save_edits,
};
use workspace_runtime::settings_watch::{EffectiveSettings, Sourced};

const DESCRIPTOR_FLOOR: usize = 30;
const UNSET_TOGGLE_COUNT: usize = 3;
const STRUCTURAL_MERGE_KEY: &str = "structuralMergeEnabled";
const DENSITY_KEY: &str = "appearance.density";
const BINDINGS_KEY: &str = "keyboard.bindings";
const ECOSYSTEMS_KEY: &str = "dependencyInsights.enabledEcosystems";
const REVIEW_ORDER_KEY: &str = "reviewOrder";
const FETCH_CHORD: &str = "Mod+KeyF";
const RESERVED_CHORD: &str = if cfg!(target_os = "macos") { "Mod+KeyQ" } else { "Alt+F4" };
const INVALID_CHORD: &str = "Shift+Mod+KeyF";
const UNKNOWN_SHORTCUT: &str = "no-such-shortcut";
const UNKNOWN_KEY: &str = "no.such.setting";

fn effective() -> EffectiveSettings {
    EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
        os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
    }
}

fn document(common: Option<&std::path::Path>) -> SettingsDocument {
    let settings = RepositorySettings::default();
    SettingsDocument::new(&effective(), common.map(|common| (common, &settings))).expect("document")
}

fn rejection(error: Error) -> SettingsEditRejection {
    match error {
        Error::SettingsEdit { reason, .. } => reason,
        other => panic!("expected a settings edit refusal, got {other:?}"),
    }
}

#[test]
fn every_descriptor_yields_one_row_with_a_modelled_display() {
    assert!(SETTING_DESCRIPTORS.len() >= DESCRIPTOR_FLOOR);
    let document = document(None);
    let mut seen = 0;
    for scope in [SettingScope::Global, SettingScope::Repository] {
        let rows: Vec<_> = document.rows(scope).collect();
        assert!(!rows.is_empty());
        seen += rows.len();
    }
    assert_eq!(seen, SETTING_DESCRIPTORS.len());
}

#[test]
fn only_inherit_less_repository_toggles_are_unset() {
    let document = document(None);
    let unset = document
        .rows(SettingScope::Repository)
        .filter(|row| row.display == SettingDisplay::UnsetToggle)
        .count();
    assert_eq!(unset, UNSET_TOGGLE_COUNT);
}

#[test]
fn map_rows_write_typed_values_and_refuse_conflicting_chords() {
    let document = document(None);
    let map_keys = [BINDINGS_KEY, ECOSYSTEMS_KEY, REVIEW_ORDER_KEY];
    let population = SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| map_keys.contains(&descriptor.id.key()))
        .count();
    assert_eq!(population, map_keys.len());
    let conflict = document
        .change(
            SettingScope::Global,
            SettingEdit {
                key: BINDINGS_KEY,
                change: SettingChange::Set(SettingValue::Bindings(
                    [("repo-fetch", FETCH_CHORD), ("repo-pull", FETCH_CHORD)]
                        .map(|(id, chord)| (id.to_owned(), chord.to_owned()))
                        .into(),
                )),
            },
        )
        .expect_err("duplicate chord");
    assert_eq!(rejection(conflict), SettingsEditRejection::ChordConflict);
    let rule = ReviewDerivationRule {
        kind: ReviewRelationKind::GeneratedFrom,
        source_glob: "src/**".to_owned(),
        derived_glob: "gen/**".to_owned(),
    };
    let written = document
        .change(
            SettingScope::Global,
            SettingEdit {
                key: REVIEW_ORDER_KEY,
                change: SettingChange::Set(SettingValue::Derivations(vec![rule.clone()])),
            },
        )
        .expect("derivations");
    let SettingsWrite::App(app) = written else { panic!("global write") };
    assert_eq!(app.review_order.global.derivations, vec![rule]);
    let written = document
        .change(
            SettingScope::Global,
            SettingEdit {
                key: ECOSYSTEMS_KEY,
                change: SettingChange::Set(SettingValue::Ecosystems(vec![
                    Ecosystem::CratesIo,
                    Ecosystem::Npm,
                ])),
            },
        )
        .expect("ecosystems");
    let SettingsWrite::App(app) = written else { panic!("global write") };
    assert_eq!(app.dependency_insights.enabled_ecosystems, [Ecosystem::Npm, Ecosystem::CratesIo]);
}

#[test]
fn mismatched_value_kind_unknown_key_and_wrong_scope_are_typed_refusals() {
    let document = document(None);
    let mismatch = document
        .change(
            SettingScope::Global,
            SettingEdit {
                key: DENSITY_KEY,
                change: SettingChange::Set(SettingValue::Toggle(true)),
            },
        )
        .expect_err("kind mismatch");
    assert_eq!(rejection(mismatch), SettingsEditRejection::ValueKindMismatch);
    let unknown = document
        .change(
            SettingScope::Global,
            SettingEdit { key: UNKNOWN_KEY, change: SettingChange::Reset },
        )
        .expect_err("unknown");
    assert_eq!(rejection(unknown), SettingsEditRejection::UnknownKey);
    let wrong_scope = document
        .change(
            SettingScope::Repository,
            SettingEdit {
                key: DENSITY_KEY,
                change: SettingChange::Set(SettingValue::Choice(SettingChoice::Compact)),
            },
        )
        .expect_err("wrong scope");
    assert_eq!(rejection(wrong_scope), SettingsEditRejection::WrongScope);
}

#[test]
fn repository_edit_without_a_repository_is_refused() {
    let error = document(None)
        .change(
            SettingScope::Repository,
            SettingEdit { key: STRUCTURAL_MERGE_KEY, change: SettingChange::Reset },
        )
        .expect_err("no repository");
    assert_eq!(rejection(error), SettingsEditRejection::NoRepository);
}

#[test]
fn global_choice_edit_produces_a_boxed_app_write() {
    let write = document(None)
        .change(
            SettingScope::Global,
            SettingEdit {
                key: DENSITY_KEY,
                change: SettingChange::Set(SettingValue::Choice(SettingChoice::Compact)),
            },
        )
        .expect("edit");
    let SettingsWrite::App(settings) = write else {
        panic!("expected an app write");
    };
    assert_ne!(*settings, AppSettings::default());
}

#[test]
fn number_bounds_clamp_in_both_directions() {
    let bounds: Vec<NumberBounds> = SETTING_DESCRIPTORS
        .iter()
        .filter_map(|descriptor| match descriptor.kind {
            SettingKind::Number { min, max, step, unit } => {
                Some(NumberBounds { min, max, step, unit, default: min })
            }
            _ => None,
        })
        .collect();
    assert!(!bounds.is_empty());
    for bounds in bounds {
        assert_eq!(bounds.stepped(bounds.min, false), bounds.min);
        assert_eq!(bounds.stepped(bounds.max, true), bounds.max);
        assert_eq!(
            bounds.stepped(bounds.min, true),
            bounds.min.saturating_add(bounds.step).min(bounds.max)
        );
    }
}

#[test]
fn repository_reset_clears_the_override_in_the_store() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let common = directory.path().join("repository.git");
    git2::Repository::init_bare(&common).expect("repository");
    let seeded = RepositorySettings {
        structural_merge_enabled: Some(false),
        os_sandbox_agents_enabled: Some(true),
        ..RepositorySettings::default()
    };
    repository_settings::update(&store, &common, |current| {
        *current = seeded;
        Ok(())
    })
    .expect("seed");
    save_edits(
        &store,
        Some(&common),
        SettingScope::Repository,
        vec![SettingEdit { key: STRUCTURAL_MERGE_KEY, change: SettingChange::Reset }],
    )
    .expect("reset");
    let expected = RepositorySettings {
        structural_merge_enabled: None,
        os_sandbox_agents_enabled: Some(true),
        ..RepositorySettings::default()
    };
    assert_eq!(repository_settings::read(&store, &common).expect("read"), expected);
}

#[test]
fn an_invalid_binding_is_refused_and_nothing_is_written() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(&directory.path().join("state")).expect("store");
    let before = store::get_app_settings(&store).expect("read");
    let cases = [
        ("repo-fetch", RESERVED_CHORD, SettingsEditRejection::ChordReserved),
        ("repo-fetch", INVALID_CHORD, SettingsEditRejection::ChordInvalid),
        (UNKNOWN_SHORTCUT, FETCH_CHORD, SettingsEditRejection::UnknownShortcut),
    ];
    assert!(!cases.is_empty());
    for (id, chord, expected) in cases {
        let edit = SettingEdit {
            key: BINDINGS_KEY,
            change: SettingChange::Set(SettingValue::Bindings(
                [(id.to_owned(), chord.to_owned())].into(),
            )),
        };
        let error = save_edits(&store, None, SettingScope::Global, vec![edit])
            .expect_err("refused binding");
        assert_eq!(rejection(error), expected, "{id} {chord}");
        assert_eq!(store::get_app_settings(&store).expect("reread"), before);
    }
}

#[test]
fn global_reset_restores_the_default_value() {
    let write = document(None)
        .change(
            SettingScope::Global,
            SettingEdit { key: DENSITY_KEY, change: SettingChange::Reset },
        )
        .expect("global reset");
    let SettingsWrite::App(app) = write else {
        panic!("expected an app write");
    };
    assert_eq!(app.appearance.density, AppSettings::default().appearance.density);
}
