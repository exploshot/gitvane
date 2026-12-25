use std::fs;

use shared_types::{AiHelpModelAssignment, AiHelpService, AiHelpSettings, RepositoryIdentity};
use store::{
    get_ai_help_consent, get_ai_help_settings, open_app_sql_store, set_ai_help_consent,
    set_ai_help_settings,
};

const SET_AT_MS: i64 = 10_000;
const SERVICE_IDENTITY: &str = "http://192.168.1.20:11434/v1";

fn repository(root: &std::path::Path) -> std::path::PathBuf {
    let path = root.join("repo");
    fs::create_dir_all(&path).expect("create repository");
    path
}

fn canonical(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn settings_are_off_by_default_and_round_trip() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");

    assert_eq!(get_ai_help_settings(&store).expect("get"), AiHelpSettings::default());

    let settings = AiHelpSettings {
        service: AiHelpService::Local { address: "http://localhost:11434/v1".to_owned() },
        models: AiHelpModelAssignment::Shared { model: "llama3".to_owned() },
    };
    set_ai_help_settings(&store, &settings).expect("set");

    assert_eq!(get_ai_help_settings(&store).expect("get after set"), settings);
    drop(store);
    let path = scratch.path().join("legacy.engine.redb");
    let settings_prefix = store::engine::AI_HELP_SETTINGS.prefix();
    let consent_prefix = store::engine::AI_HELP_CONSENT.prefix();
    let records =
        [(settings_prefix.bytes.to_vec(), vec![1]), (consent_prefix.bytes.to_vec(), vec![1])];
    crate::legacy_records::legacy_engine(&path, 26, &records);
    for (key, _) in &records {
        assert_eq!(crate::legacy_records::records_with_prefix(&path, key).len(), 1);
    }
    let engine =
        store::engine::Engine::open(&path, store::engine::DEFAULT_COMMIT_LIMITS).expect("migrate");
    engine.close().expect("close");
    let mut checked = 0;
    for (key, _) in &records {
        assert_eq!(crate::legacy_records::records_with_prefix(&path, key).len(), 0);
        assert_eq!(
            crate::legacy_records::records_with_prefix(&store::engine::backup_path(&path), key)
                .len(),
            1
        );
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, records.len());
}

#[test]
fn consent_is_scoped_to_repository_and_service() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);

    assert_eq!(
        get_ai_help_consent(&store, &directory, &identity, SERVICE_IDENTITY).expect("get"),
        None
    );

    set_ai_help_consent(&store, &directory, &identity, SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    assert_eq!(
        get_ai_help_consent(&store, &directory, &identity, SERVICE_IDENTITY).expect("get"),
        Some(true)
    );
    assert_eq!(
        get_ai_help_consent(&store, &directory, &identity, "https://openrouter.ai/api/v1")
            .expect("get other service"),
        None
    );
}

#[test]
fn a_replaced_repository_loses_its_consent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let directory = canonical(&repo);
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");

    set_ai_help_consent(&store, &directory, &identity, SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    fs::rename(&repo, scratch.path().join("moved")).expect("move repository away");
    fs::create_dir_all(&repo).expect("replace repository");
    let replaced_identity = RepositoryIdentity::from_directory(&repo).expect("new identity");
    assert_ne!(replaced_identity, identity);

    assert_eq!(
        get_ai_help_consent(&store, &directory, &replaced_identity, SERVICE_IDENTITY).expect("get"),
        None
    );
}
