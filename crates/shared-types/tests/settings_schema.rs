use serde_json::Value;
use shared_types::AppSettings;
use shared_types::settings_id::SettingChoice;
use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingDescriptor, SettingKind, SettingScope,
};

const SECRET_KEY_FRAGMENTS: [&str; 3] = ["token", "secret", "password"];
const REJECTED_OPTION: &str = "notAnOption";
const PATH_SEPARATOR: char = '.';

fn rows(scope: SettingScope) -> Vec<&'static SettingDescriptor> {
    SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == scope).collect()
}

fn set_path(root: &mut Value, key: &str, replacement: Value) {
    let mut cursor = root;
    for segment in key.split(PATH_SEPARATOR) {
        cursor = cursor.get_mut(segment).expect("settings path exists in the serialized defaults");
    }
    *cursor = replacement;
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
