use std::collections::BTreeMap;

use gitvane_gpui::model::{ManagedCommand, ModelField, ModelForm, ModelFormRefusal};
use gitvane_gpui::shortcuts::{
    Chord, OPEN_SHORTCUTS_ID, Platform, REFRESH_REPOSITORY_ID, Rebinding, ShortcutRegistry,
};
use gitvane_gpui::theme;
use shared_errors::{Error, SettingsEditRejection};
use shared_types::ReviewRelationKind;
use shared_types::durable::{KEYBOARD_UNBOUND, KeyboardSettings};
use workspace_runtime::settings_document::{BindingEdit, parse_derivation};

const GLOB_RULE: &str = "generatedFrom src/** => gen/**";
const NOT_A_RULE: &str = "src/** gen/**";
const UNKNOWN_KIND_RULE: &str = "nothing src/** => gen/**";
const EMPTY_DERIVED_RULE: &str = "references a =>";
const EMPTY_SOURCE_RULE: &str = "references => b";
const EMPTY_KIND_RULE: &str = " a => b";
const TWO_ARROWS_RULE: &str = "references x => a => b";
const NO_SOURCE_RULE: &str = "references  => b";

fn chord(text: &str) -> Chord {
    Chord::parse(text).expect("chord")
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
