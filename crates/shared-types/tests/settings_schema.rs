use serde_json::Value;
use shared_types::settings_id::SettingChoice;
use shared_types::settings_schema::{
    SETTING_DESCRIPTORS, SettingDescriptor, SettingKind, SettingScope,
};
use shared_types::{AppSettings, TeamRelay, team_relay_url_valid};

const SECRET_KEY_FRAGMENTS: [&str; 3] = ["token", "secret", "password"];
const REJECTED_OPTION: &str = "notAnOption";
const PATH_SEPARATOR: char = '.';

fn rows(scope: SettingScope) -> Vec<&'static SettingDescriptor> {
    SETTING_DESCRIPTORS.iter().filter(|descriptor| descriptor.scope == scope).collect()
}

fn set_path(root: &mut Value, key: &str, replacement: Value) {
    let mut path: Vec<&str> = key.split(PATH_SEPARATOR).collect();
    let name = path.pop().expect("a setting has a name");
    let mut cursor = root;
    for segment in path {
        cursor = cursor.get_mut(segment).expect("settings group exists in the serialized defaults");
    }
    cursor.as_object_mut().expect("settings group").insert(name.to_owned(), replacement);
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
fn settings_stored_before_antigravity_load_and_no_role_defaults_to_it() {
    let mut stored = serde_json::to_value(AppSettings::default()).expect("serialize defaults");
    assert!(stored["agents"].get("antigravityModel").is_none());
    let settings: AppSettings = serde_json::from_value(stored.clone()).expect("stored settings");
    assert_eq!(settings.agents.antigravity_model, None);
    for role in ["reviewerCli", "featureCli", "conflictCli"] {
        let previous = stored["agents"][role].take();
        stored["agents"][role] = Value::String("antigravity".to_owned());
        let chosen: AppSettings = serde_json::from_value(stored.clone()).expect("known agent");
        assert!(chosen.validated().is_err(), "{role}");
        stored["agents"][role] = previous;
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
fn a_relay_address_needs_https_or_loopback_and_carries_no_credentials() {
    for accepted in ["https://relay.example.test", "http://127.0.0.1:3340", "http://[::1]:3340"] {
        assert!(team_relay_url_valid(accepted), "{accepted}");
    }
    for rejected in [
        "http://relay.example.test",
        "https://user:pass@relay.example.test",
        "https://relay.example.test/?key=value",
        "relay.example.test",
    ] {
        assert!(!team_relay_url_valid(rejected), "{rejected}");
    }
    let stored: AppSettings =
        serde_json::from_value(serde_json::json!({ "presence": { "showPointer": "on" } }))
            .expect("settings stored before the relay choice");
    assert_eq!(stored.presence.relay, TeamRelay::Account);
}

#[test]
fn continuing_with_another_account_is_off_for_new_and_older_settings() {
    assert!(!AppSettings::default().agents.continue_with_other_account_at_limit);
    let older: AppSettings =
        serde_json::from_value(serde_json::json!({ "agents": { "maxConcurrentAgents": 4 } }))
            .expect("settings stored before the choice");
    assert!(!older.agents.continue_with_other_account_at_limit);
    let written = serde_json::to_value(older).expect("serialize settings");
    assert!(written["agents"].get("continueWithOtherAccountAtLimit").is_none());
}
