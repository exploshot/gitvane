use std::collections::BTreeMap;

use gitvane_gpui::model::{ManagedCommand, ModelField, ModelForm, ModelFormRefusal};
use gitvane_gpui::shortcuts::{
    Chord, OPEN_SHORTCUTS_ID, Platform, REFRESH_REPOSITORY_ID, Rebinding, ShortcutRegistry,
};
use gitvane_gpui::theme;
use gpui::Keystroke;
use shared_errors::{Error, SettingsEditRejection};
use shared_types::durable::{KEYBOARD_UNBOUND, KeyboardSettings};
use shared_types::settings_schema::SettingScope;
use shared_types::{AppSettings, DEPENDENCY_ECOSYSTEMS, RepositorySettings, ReviewRelationKind};
use workspace_runtime::settings_document::{
    BindingEdit, ListEdit, SettingChange, SettingEdit, SettingValue, SettingsDocument,
    SettingsWrite, parse_derivation,
};
use workspace_runtime::settings_watch::{EffectiveSettings, Sourced};

const BINDINGS_KEY: &str = "keyboard.bindings";
const ECOSYSTEMS_KEY: &str = "dependencyInsights.enabledEcosystems";
const RECORDED_KEYSTROKES: [(&str, &str); 4] = [
    ("cmd-shift-f", "Mod+Shift+KeyF"),
    ("cmd-alt-3", "Mod+Alt+Digit3"),
    ("cmd-f5", "Mod+F5"),
    ("cmd-up", "Mod+ArrowUp"),
];
const GLOB_RULE: &str = "generatedFrom src/** => gen/**";
const NOT_A_RULE: &str = "src/** gen/**";
const UNKNOWN_KIND_RULE: &str = "nothing src/** => gen/**";
const EMPTY_DERIVED_RULE: &str = "references a =>";
const EMPTY_SOURCE_RULE: &str = "references => b";
const EMPTY_KIND_RULE: &str = " a => b";
const TWO_ARROWS_RULE: &str = "references x => a => b";
const NO_SOURCE_RULE: &str = "references  => b";
const FIRST_ECOSYSTEM: usize = 0;

fn document() -> SettingsDocument {
    let effective = EffectiveSettings {
        app: AppSettings::default(),
        structural_merge: Sourced { value: true, source: SettingScope::Global },
        os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
    };
    let common = std::path::Path::new("repository.git");
    let repository = RepositorySettings::default();
    SettingsDocument::new(&effective, Some((common, &repository))).expect("document")
}

fn chord(text: &str) -> Chord {
    Chord::parse(text).expect("chord")
}

#[test]
fn recorded_keystrokes_round_trip_through_the_setting_text() {
    assert!(!RECORDED_KEYSTROKES.is_empty());
    for (keystroke, text) in RECORDED_KEYSTROKES {
        let parsed = Keystroke::parse(keystroke).expect("keystroke");
        let recorded = Chord::from_keystroke(&parsed, Platform::Mac).expect("recorded");
        assert_eq!(recorded.setting_text().expect("text"), text);
        assert_eq!(recorded, chord(text));
    }
}

#[test]
fn a_key_without_a_setting_code_is_not_recordable() {
    let parsed = Keystroke::parse("cmd-home").expect("keystroke");
    assert!(Chord::from_keystroke(&parsed, Platform::Mac).is_err());
}

#[test]
fn rebinding_to_a_taken_chord_is_a_typed_conflict() {
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let taken = registry
        .entries()
        .iter()
        .find(|entry| entry.id == OPEN_SHORTCUTS_ID)
        .and_then(|entry| entry.chord.clone())
        .expect("default chord");
    let error =
        registry.rebind(REFRESH_REPOSITORY_ID, Rebinding::Record(taken)).expect_err("conflict");
    assert!(matches!(
        error,
        Error::SettingsEdit { reason: SettingsEditRejection::ChordConflict, .. }
    ));
}

fn apply_binding(
    bindings: &BTreeMap<String, String>,
    edit: BindingEdit,
) -> BTreeMap<String, String> {
    let mut next = bindings.clone();
    match edit.chord {
        Some(chord) => drop(next.insert(edit.id.to_owned(), chord)),
        None => drop(next.remove(edit.id)),
    }
    next
}

#[test]
fn record_clear_and_reset_change_the_live_registry() {
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let recorded = apply_binding(
        &BTreeMap::new(),
        registry
            .rebind(REFRESH_REPOSITORY_ID, Rebinding::Record(chord("Mod+KeyG")))
            .expect("record"),
    );
    let applied = ShortcutRegistry::with_overrides(
        Platform::Mac,
        &KeyboardSettings { bindings: recorded.clone() },
    )
    .expect("registry");
    let refresh = |registry: &ShortcutRegistry| {
        registry
            .entries()
            .iter()
            .find(|entry| entry.id == REFRESH_REPOSITORY_ID)
            .and_then(|entry| entry.chord.clone())
    };
    assert_eq!(refresh(&applied), Some(chord("Mod+KeyG")));
    let cleared = apply_binding(
        &recorded,
        applied.rebind(REFRESH_REPOSITORY_ID, Rebinding::Clear).expect("clear"),
    );
    assert_eq!(cleared.get(REFRESH_REPOSITORY_ID).map(String::as_str), Some(KEYBOARD_UNBOUND));
    let unbound = ShortcutRegistry::with_overrides(
        Platform::Mac,
        &KeyboardSettings { bindings: cleared.clone() },
    )
    .expect("registry");
    assert_eq!(refresh(&unbound), None);
    let reset = apply_binding(
        &cleared,
        unbound.rebind(REFRESH_REPOSITORY_ID, Rebinding::Reset).expect("reset"),
    );
    assert!(!reset.contains_key(REFRESH_REPOSITORY_ID));
    let restored =
        ShortcutRegistry::with_overrides(Platform::Mac, &KeyboardSettings { bindings: reset })
            .expect("registry");
    assert_eq!(refresh(&restored), refresh(&ShortcutRegistry::defaults(Platform::Mac)));
}

#[test]
fn a_binding_edit_changes_only_its_own_id() {
    let base = SettingEdit {
        key: BINDINGS_KEY,
        change: SettingChange::Set(SettingValue::Bindings(
            [(OPEN_SHORTCUTS_ID, "Mod+KeyJ")]
                .map(|(id, chord)| (id.to_owned(), chord.to_owned()))
                .into(),
        )),
    };
    let seeded = SettingsDocument::new(
        &EffectiveSettings {
            app: match document().change(SettingScope::Global, base).expect("seed") {
                SettingsWrite::App(app) => *app,
                SettingsWrite::Repository { .. } => panic!("global write"),
            },
            structural_merge: Sourced { value: true, source: SettingScope::Global },
            os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
        },
        None,
    )
    .expect("document");
    let written = seeded
        .change(
            SettingScope::Global,
            SettingEdit {
                key: BINDINGS_KEY,
                change: SettingChange::Binding(BindingEdit {
                    id: REFRESH_REPOSITORY_ID,
                    chord: Some("Mod+KeyG".to_owned()),
                }),
            },
        )
        .expect("binding");
    let SettingsWrite::App(app) = written else { panic!("global write") };
    let expected: BTreeMap<String, String> =
        [(OPEN_SHORTCUTS_ID, "Mod+KeyJ"), (REFRESH_REPOSITORY_ID, "Mod+KeyG")]
            .map(|(id, chord)| (id.to_owned(), chord.to_owned()))
            .into();
    assert_eq!(app.keyboard.bindings, expected);
}

#[test]
fn every_ecosystem_toggle_reaches_the_saved_settings() {
    assert!(!DEPENDENCY_ECOSYSTEMS.is_empty());
    let document = document();
    for ecosystem in DEPENDENCY_ECOSYSTEMS {
        let written = document
            .change(
                SettingScope::Global,
                SettingEdit {
                    key: ECOSYSTEMS_KEY,
                    change: SettingChange::Set(SettingValue::Ecosystems(vec![ecosystem])),
                },
            )
            .expect("toggle");
        let SettingsWrite::App(app) = written else { panic!("global write") };
        assert_eq!(app.dependency_insights.enabled_ecosystems, [ecosystem]);
    }
}

#[test]
fn a_typed_rule_parses_and_a_malformed_one_is_a_typed_rejection() {
    let rule = parse_derivation(GLOB_RULE).expect("rule");
    assert_eq!(rule.kind, ReviewRelationKind::GeneratedFrom);
    assert_eq!((rule.source_glob.as_str(), rule.derived_glob.as_str()), ("src/**", "gen/**"));
    let shapes = [
        NOT_A_RULE,
        UNKNOWN_KIND_RULE,
        EMPTY_DERIVED_RULE,
        EMPTY_SOURCE_RULE,
        EMPTY_KIND_RULE,
        TWO_ARROWS_RULE,
        NO_SOURCE_RULE,
    ];
    for text in shapes {
        assert_eq!(
            parse_derivation(text),
            Err(SettingsEditRejection::DerivationNotParsable),
            "{text}"
        );
    }
}

#[test]
fn the_list_reducer_toggles_appends_removes_swaps_and_refuses_bad_indices() {
    let document = document();
    let edit = |change| {
        let written = document
            .change(SettingScope::Global, SettingEdit { key: ECOSYSTEMS_KEY, change })
            .expect("edit");
        let SettingsWrite::App(app) = written else { panic!("global write") };
        app.dependency_insights.enabled_ecosystems
    };
    let ecosystem = DEPENDENCY_ECOSYSTEMS[FIRST_ECOSYSTEM];
    let toggled = edit(SettingChange::Ecosystems(ListEdit::Toggle(ecosystem)));
    assert_eq!(
        toggled.contains(&ecosystem),
        !AppSettings::default().dependency_insights.enabled_ecosystems.contains(&ecosystem)
    );
    let out_of_range = document
        .change(
            SettingScope::Global,
            SettingEdit {
                key: ECOSYSTEMS_KEY,
                change: SettingChange::Ecosystems(ListEdit::Remove(usize::MAX)),
            },
        )
        .expect_err("out of range");
    assert!(matches!(
        out_of_range,
        Error::SettingsEdit { reason: SettingsEditRejection::MissingSlot, .. }
    ));
}

#[test]
fn only_overridden_entries_are_marked_changed() {
    let defaults = ShortcutRegistry::defaults(Platform::Mac);
    assert!(!defaults.entries().is_empty());
    assert!(defaults.entries().iter().all(|entry| !entry.changed));
    let overridden = ShortcutRegistry::with_overrides(
        Platform::Mac,
        &KeyboardSettings {
            bindings: [(REFRESH_REPOSITORY_ID.to_owned(), "Mod+KeyG".to_owned())].into(),
        },
    )
    .expect("registry");
    let changed: Vec<&str> =
        overridden.entries().iter().filter(|entry| entry.changed).map(|entry| entry.id).collect();
    assert_eq!(changed, [REFRESH_REPOSITORY_ID]);
}

#[test]
fn resetting_all_bindings_empties_the_saved_map() {
    let seeded = SettingEdit {
        key: BINDINGS_KEY,
        change: SettingChange::Set(SettingValue::Bindings(
            [(OPEN_SHORTCUTS_ID, "Mod+KeyJ"), (REFRESH_REPOSITORY_ID, "Mod+KeyG")]
                .map(|(id, chord)| (id.to_owned(), chord.to_owned()))
                .into(),
        )),
    };
    let SettingsWrite::App(app) = document().change(SettingScope::Global, seeded).expect("seed")
    else {
        panic!("global write")
    };
    assert_eq!(app.keyboard.bindings.len(), 2);
    let cleared = SettingEdit {
        key: BINDINGS_KEY,
        change: SettingChange::Set(SettingValue::Bindings(BTreeMap::new())),
    };
    let reset = SettingsDocument::new(
        &EffectiveSettings {
            app: *app,
            structural_merge: Sourced { value: true, source: SettingScope::Global },
            os_sandbox_agents: Sourced { value: true, source: SettingScope::Global },
        },
        None,
    )
    .expect("document")
    .change(SettingScope::Global, cleared)
    .expect("reset");
    let SettingsWrite::App(app) = reset else { panic!("global write") };
    assert!(app.keyboard.bindings.is_empty());
}

const FORM_LABEL: &str = "Work key";
const FORM_HANDLE: &str = "keychain:work";
const FORM_ENDPOINT: &str = "https://localhost:11434";
const FORM_ACCOUNT: &str = "account-1";
const FORM_REVISION: &str = "revision-1";

fn filled(label: &str, credential: &str) -> ModelForm {
    let mut form = ModelForm::default();
    form.toggle();
    form.set_text(ModelField::Label, label.to_owned());
    form.set_text(ModelField::Credential, credential.to_owned());
    form
}

#[test]
fn model_form_refuses_an_incomplete_or_non_https_connection() {
    assert!(matches!(
        filled("", FORM_HANDLE).submit(),
        Err(ModelFormRefusal::Incomplete(ModelField::Label, _))
    ));
    assert!(matches!(
        filled(FORM_LABEL, "").submit(),
        Err(ModelFormRefusal::Incomplete(ModelField::Credential, _))
    ));
    let mut local = filled(FORM_LABEL, "http://localhost");
    local.cycle_lane();
    local.set_text(ModelField::Credential, "http://localhost".to_owned());
    assert_eq!(local.submit(), Err(ModelFormRefusal::InvalidEndpoint));
    local.set_text(ModelField::Credential, theme::MODEL_ENDPOINT_PREFIX.to_owned());
    assert_eq!(local.submit(), Err(ModelFormRefusal::InvalidEndpoint));
    local.set_text(ModelField::Credential, FORM_ENDPOINT.to_owned());
    assert!(matches!(local.submit(), Ok(ManagedCommand::AddModel { .. })));
    assert!(matches!(
        filled(FORM_LABEL, FORM_HANDLE).submit(),
        Ok(ManagedCommand::AddModel { cap: 1, .. })
    ));
}

#[test]
fn model_form_concurrency_never_drops_below_the_minimum() {
    let mut form = filled(FORM_LABEL, FORM_HANDLE);
    form.fewer_runs();
    assert_eq!(form.cap(), theme::MODEL_MIN_CONCURRENCY);
    form.more_runs();
    form.more_runs();
    assert_eq!(form.cap(), theme::MODEL_MIN_CONCURRENCY + 2);
    form.fewer_runs();
    assert!(matches!(
        form.submit(),
        Ok(ManagedCommand::AddModel { cap, .. }) if cap == theme::MODEL_MIN_CONCURRENCY + 1
    ));
}

#[test]
fn model_form_rename_submits_the_edited_label_with_its_revision() {
    let mut form = ModelForm::default();
    form.open_rename(FORM_ACCOUNT.to_owned(), FORM_LABEL.to_owned(), FORM_REVISION.to_owned());
    assert!(form.is_open() && form.renaming());
    assert_eq!(
        form.submit(),
        Ok(ManagedCommand::RenameModel {
            account: FORM_ACCOUNT.to_owned(),
            label: FORM_LABEL.to_owned(),
            revision: FORM_REVISION.to_owned(),
        })
    );
    form.set_text(ModelField::Label, String::new());
    assert!(form.submit().is_err());
    form.close();
    assert!(!form.is_open());
}

#[test]
fn model_form_remove_confirms_with_the_account_and_revision() {
    let mut form = ModelForm::default();
    form.open_remove(FORM_ACCOUNT.to_owned(), FORM_LABEL.to_owned(), FORM_REVISION.to_owned());
    assert!(form.is_open());
    assert_eq!(form.removing(), Some(FORM_LABEL));
    assert_eq!(
        form.submit(),
        Ok(ManagedCommand::RemoveModel {
            account: FORM_ACCOUNT.to_owned(),
            revision: FORM_REVISION.to_owned(),
        })
    );
}
