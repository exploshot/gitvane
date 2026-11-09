use std::collections::BTreeSet;

use serde_json::Value;
use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingKind, SettingScope};
use shared_types::{AppSettings, RepositorySettings};

const DESIGN_INVENTORY_GLOBAL_KEYS: usize = 36;
const DESIGN_INVENTORY_REPOSITORY_KEYS: usize = 5;
const SECRET_KEY_FRAGMENTS: [&str; 3] = ["token", "secret", "password"];

fn keys(scope: SettingScope) -> BTreeSet<String> {
    SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.scope == scope)
        .map(|descriptor| descriptor.key.to_owned())
        .collect()
}

fn leaves(prefix: &str, value: &Value, found: &mut BTreeSet<String>) {
    let opaque = SETTING_DESCRIPTORS
        .iter()
        .any(|descriptor| descriptor.kind == SettingKind::Map && descriptor.key == prefix);
    match value {
        Value::Object(fields) if !fields.is_empty() && !opaque => {
            for (name, field) in fields {
                let path =
                    if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
                leaves(&path, field, found);
            }
        }
        _ => {
            found.insert(prefix.to_owned());
        }
    }
}

fn serialized_leaves<T: serde::Serialize>(settings: &T, floor: usize) -> BTreeSet<String> {
    let value = serde_json::to_value(settings).expect("serialize settings");
    let mut found = BTreeSet::new();
    leaves("", &value, &mut found);
    assert!(found.len() >= floor.max(value.as_object().expect("object").len()));
    found
}

#[test]
fn global_descriptor_keys_equal_the_serialized_leaves_of_app_settings() {
    let defaults = AppSettings::default();
    let leaves = serialized_leaves(&defaults, DESIGN_INVENTORY_GLOBAL_KEYS);
    assert_eq!(keys(SettingScope::Global), leaves);
    assert!(defaults.validated().is_ok());
}

#[test]
fn repository_descriptor_keys_equal_the_serialized_leaves_of_repository_settings() {
    let leaves =
        serialized_leaves(&RepositorySettings::default(), DESIGN_INVENTORY_REPOSITORY_KEYS);
    assert_eq!(keys(SettingScope::Repository), leaves);
}

#[test]
fn no_descriptor_key_names_a_secret() {
    assert!(SETTING_DESCRIPTORS.len() >= DESIGN_INVENTORY_GLOBAL_KEYS);
    assert!(SETTING_DESCRIPTORS.iter().all(|descriptor| {
        let key = descriptor.key.to_ascii_lowercase();
        !SECRET_KEY_FRAGMENTS.iter().any(|fragment| key.contains(fragment))
    }));
}

#[test]
fn app_settings_reject_unknown_top_level_keys() {
    let stored = serde_json::json!({ "general": {}, "unknownCategory": {} });
    assert!(serde_json::from_value::<AppSettings>(stored).is_err());
}
