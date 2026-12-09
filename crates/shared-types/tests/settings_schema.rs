use std::collections::BTreeSet;

use serde_json::Value;
use shared_types::settings_id::SettingChoice;
use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingDescriptor, SettingKind, SettingScope,
};
use shared_types::{AppSettings, RepositorySettings};

const SECRET_KEY_FRAGMENTS: [&str; 3] = ["token", "secret", "password"];
const REJECTED_OPTION: &str = "notAnOption";
const PATH_SEPARATOR: char = '.';

fn rows(scope: SettingScope) -> Vec<&'static SettingDescriptor> {
    SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == scope).collect()
}

fn keys(scope: SettingScope) -> BTreeSet<String> {
    let rows = rows(scope);
    let keys: BTreeSet<String> =
        rows.iter().map(|descriptor| descriptor.id.key().to_owned()).collect();
    assert_eq!(keys.len(), rows.len(), "duplicate descriptor rows in {scope:?}");
    keys
}

fn leaves(prefix: &str, value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (name, field) in fields {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}{PATH_SEPARATOR}{name}")
                };
                leaves(&path, field, found);
            }
        }
        _ => {
            found.insert(prefix.to_owned());
        }
    }
}

fn covering_key(leaf: &str, scope: SettingScope) -> String {
    let covering: Vec<&str> = rows(scope)
        .into_iter()
        .filter(|descriptor| {
            descriptor.id.key() == leaf
                || (matches!(descriptor.kind, SettingKind::Bindings | SettingKind::ReviewOrder)
                    && leaf.starts_with(&format!("{}{PATH_SEPARATOR}", descriptor.id.key())))
        })
        .map(|descriptor| descriptor.id.key())
        .collect();
    assert_eq!(covering.len(), 1, "leaf {leaf} must be covered by exactly one descriptor");
    covering[0].to_owned()
}

fn assert_descriptors_cover_serialized_leaves<T: serde::Serialize>(
    settings: &T,
    scope: SettingScope,
) {
    let value = serde_json::to_value(settings).expect("serialize settings");
    let mut found = BTreeSet::new();
    leaves("", &value, &mut found);
    let top_level_fields = value.as_object().expect("object").len();
    assert!(!found.is_empty());
    assert!(found.len() >= top_level_fields);
    let covered: BTreeSet<String> = found.iter().map(|leaf| covering_key(leaf, scope)).collect();
    assert_eq!(keys(scope), covered);
}

fn set_path(root: &mut Value, key: &str, replacement: Value) {
    let mut cursor = root;
    for segment in key.split(PATH_SEPARATOR) {
        cursor = cursor.get_mut(segment).expect("settings path exists in the serialized defaults");
    }
    *cursor = replacement;
}

#[test]
fn global_descriptor_keys_equal_the_serialized_leaves_of_app_settings() {
    let defaults = AppSettings::default();
    assert_descriptors_cover_serialized_leaves(&defaults, SettingScope::Global);
    assert!(defaults.validated().is_ok());
}

#[test]
fn repository_descriptor_keys_equal_the_serialized_leaves_of_repository_settings() {
    assert_descriptors_cover_serialized_leaves(
        &RepositorySettings::default(),
        SettingScope::Repository,
    );
}

#[test]
fn every_choice_option_deserializes_into_its_field_and_other_strings_do_not() {
    let defaults = serde_json::to_value(AppSettings::default()).expect("serialize defaults");
    let choices: Vec<(&str, &[SettingChoice])> = rows(SettingScope::Global)
        .into_iter()
        .filter_map(|descriptor| match descriptor.kind {
            SettingKind::Choice { options } => Some((descriptor.id.key(), options)),
            _ => None,
        })
        .collect();
    assert!(!choices.is_empty());
    for (key, options) in choices {
        assert!(!options.is_empty(), "{key} has no options");
        for option in options {
            let mut candidate = defaults.clone();
            set_path(&mut candidate, key, Value::String(option.value().to_owned()));
            assert!(
                serde_json::from_value::<AppSettings>(candidate).is_ok(),
                "{key} option {} does not deserialize",
                option.value()
            );
        }
        let mut rejected = defaults.clone();
        set_path(&mut rejected, key, Value::String(REJECTED_OPTION.to_owned()));
        assert!(
            serde_json::from_value::<AppSettings>(rejected).is_err(),
            "{key} accepts a string outside its options"
        );
    }
}

#[test]
fn no_descriptor_key_names_a_secret() {
    assert!(!SETTING_DESCRIPTORS.is_empty());
    assert!(SETTING_DESCRIPTORS.iter().all(|descriptor| {
        let key = descriptor.id.key().to_ascii_lowercase();
        !SECRET_KEY_FRAGMENTS.iter().any(|fragment| key.contains(fragment))
    }));
}

#[test]
fn app_settings_reject_unknown_top_level_keys() {
    let stored = serde_json::json!({ "general": {}, "unknownCategory": {} });
    assert!(serde_json::from_value::<AppSettings>(stored).is_err());
}
