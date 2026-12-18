use std::path::{Path, PathBuf};

use shared_errors::Error;

use crate::sql_support::put_repository_settings;
use shared_types::{AppSettings, GeneralSettings, RepositorySettings};
use store::engine::{
    APP_SETTINGS, DEFAULT_COMMIT_LIMITS, Engine, REPOSITORY_SETTINGS, RecordKey, WriteSet,
};
use store::{
    APP_SETTINGS_CURRENT_KEY, DURABLE_RECORD_ENCODING_VERSION, SETTINGS_FILE_NAME, SqlStore,
    durable_engine_path, get_app_settings, get_raw_durable_blob_for_test, get_repository_settings,
    open_app_sql_store, put_app_settings, put_raw_durable_blob_for_test,
};

const REPOSITORY_SETTINGS_FILE: &str = "gitvane/settings.toml";
const VANISHED_REPOSITORY: &str = "vanished";
const SEEDED_REPOSITORY_COUNT: usize = 3;
const OUT_OF_RANGE_FONT_SIZE: u32 = 999;

fn make_repository(common: &Path) {
    std::fs::create_dir_all(common.join("objects")).expect("objects");
    std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
}

fn close(store: &SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close");
}

fn restoring_settings() -> AppSettings {
    AppSettings {
        general: GeneralSettings { restore_session_on_launch: true },
        ..AppSettings::default()
    }
}

fn seed_legacy_app_settings(store: &SqlStore, settings: &AppSettings) {
    let mut payload = vec![DURABLE_RECORD_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(settings).expect("encode settings"));
    put_raw_durable_blob_for_test(
        store,
        &APP_SETTINGS,
        &RecordKey::new().text(APP_SETTINGS_CURRENT_KEY),
        APP_SETTINGS_CURRENT_KEY,
        &payload,
    )
    .expect("seed legacy settings");
}

fn legacy_record_present(store: &SqlStore) -> bool {
    get_raw_durable_blob_for_test(
        store,
        &APP_SETTINGS,
        &RecordKey::new().text(APP_SETTINGS_CURRENT_KEY),
    )
    .expect("read legacy record")
    .is_some()
}

fn seed_repository_records(
    app_data: &Path,
    repositories: &[PathBuf],
    settings: RepositorySettings,
) {
    let engine =
        Engine::open(&durable_engine_path(app_data), DEFAULT_COMMIT_LIMITS).expect("open engine");
    let mut writes = WriteSet::new();
    for repository in repositories {
        let identity = repository.to_str().expect("utf-8 path");
        writes
            .put(&REPOSITORY_SETTINGS, &RecordKey::new().text(identity), &settings)
            .expect("stage record");
    }
    engine.submit(writes).expect("submit").wait().expect("commit");
    engine.close().expect("close engine");
}

#[test]
fn app_settings_record_migrates_into_the_file_once() {
    let root = tempfile::tempdir().expect("root");
    let settings = restoring_settings();
    let store = open_app_sql_store(root.path()).expect("open");
    seed_legacy_app_settings(&store, &settings);
    assert!(legacy_record_present(&store));
    close(&store);

    let migrated = open_app_sql_store(root.path()).expect("migrating open");
    assert!(migrated.settings_migration_report().app_settings_migrated);
    assert_eq!(get_app_settings(&migrated).expect("read"), Some(settings.clone()));
    assert!(!legacy_record_present(&migrated));
    assert!(root.path().join(SETTINGS_FILE_NAME).is_file());
    close(&migrated);

    let reopened = open_app_sql_store(root.path()).expect("second open");
    assert!(!reopened.settings_migration_report().app_settings_migrated);
    assert_eq!(get_app_settings(&reopened).expect("read again"), Some(settings));
}

#[test]
fn repository_records_migrate_to_files_and_a_vanished_repository_is_skipped() {
    let app_data = tempfile::tempdir().expect("app data");
    let repositories = tempfile::tempdir().expect("repositories");
    close(&open_app_sql_store(app_data.path()).expect("create"));
    let existing: Vec<PathBuf> = (0..SEEDED_REPOSITORY_COUNT)
        .map(|index| {
            let common = repositories.path().join(format!("repo{index}")).join(".git");
            make_repository(&common);
            common
        })
        .collect();
    let vanished = repositories.path().join(VANISHED_REPOSITORY).join(".git");
    let seeded: Vec<PathBuf> = existing.iter().cloned().chain([vanished.clone()]).collect();
    assert!(existing.len() >= 2);
    let settings =
        RepositorySettings { structural_merge_enabled: Some(false), ..Default::default() };
    seed_repository_records(app_data.path(), &seeded, settings);

    let store = open_app_sql_store(app_data.path()).expect("migrating open");
    let report = store.settings_migration_report();
    let written =
        existing.iter().filter(|common| common.join(REPOSITORY_SETTINGS_FILE).is_file()).count();
    assert_eq!(written, seeded.len() - 1);
    assert_eq!(report.repositories_migrated, written);
    assert_eq!(report.repositories_skipped, vec![vanished.clone()]);
    assert!(!vanished.exists());
    for common in &existing {
        let identity = common.to_str().expect("utf-8 path");
        assert_eq!(get_repository_settings(&store, identity).expect("read"), settings);
    }
    assert!(matches!(
        put_repository_settings(&store, vanished.to_str().expect("utf-8 path"), settings),
        Err(Error::RepositoryNotFound { .. })
    ));
    close(&store);

    let reopened = open_app_sql_store(app_data.path()).expect("second open");
    assert_eq!(reopened.settings_migration_report().repositories_migrated, 0);
    assert_eq!(reopened.settings_migration_report().repositories_skipped, vec![vanished]);
}

#[test]
fn invalid_settings_files_are_rejected_with_the_offending_line() {
    let cases: [(&str, String, u32); 3] = [
        ("unknown key", "version = 1\n[general]\nbogus = true\n".to_owned(), 3),
        ("wrong type", "version = 1\n[general]\nrestoreSessionOnLaunch = \"yes\"\n".to_owned(), 3),
        (
            "out of range",
            format!("version = 1\n[appearance]\nfontSizePx = {OUT_OF_RANGE_FONT_SIZE}\n"),
            3,
        ),
    ];
    assert!(cases.len() >= 3);
    for (name, text, expected_line) in cases {
        let root = tempfile::tempdir().expect("root");
        let store = open_app_sql_store(root.path()).expect("open");
        std::fs::write(root.path().join(SETTINGS_FILE_NAME), text).expect("write file");
        match get_app_settings(&store) {
            Err(Error::SettingsFile { line: Some(line), .. }) => {
                assert_eq!(line, expected_line, "{name}")
            }
            other => panic!("{name}: expected a located settings error, got {other:?}"),
        }
    }
}

#[test]
fn put_preserves_user_comments_and_table_order() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    put_app_settings(&store, &AppSettings::default()).expect("first write");
    let path = root.path().join(SETTINGS_FILE_NAME);
    let original = std::fs::read_to_string(&path).expect("read");
    let commented = original.replace("restoreSessionOnLaunch", "# keep me\nrestoreSessionOnLaunch");
    assert_ne!(commented, original);
    std::fs::write(&path, &commented).expect("annotate");

    put_app_settings(&store, &restoring_settings()).expect("second write");
    let rewritten = std::fs::read_to_string(&path).expect("reread");
    let headers = |text: &str| -> Vec<String> {
        text.lines().filter(|line| line.starts_with('[')).map(str::to_owned).collect()
    };
    assert!(rewritten.contains("# keep me\nrestoreSessionOnLaunch = true"));
    assert!(headers(&original).len() >= 3);
    assert_eq!(headers(&rewritten), headers(&original));
    assert_eq!(get_app_settings(&store).expect("read"), Some(restoring_settings()));
}

#[test]
fn a_failed_repository_migration_opens_the_store_keeps_the_record_and_reports_unavailable() {
    let app_data = tempfile::tempdir().expect("app data");
    let repositories = tempfile::tempdir().expect("repositories");
    close(&open_app_sql_store(app_data.path()).expect("create"));
    let common = repositories.path().join("repo").join(".git");
    make_repository(&common);
    std::fs::create_dir_all(common.join("gitvane")).expect("settings directory");
    std::fs::write(common.join(REPOSITORY_SETTINGS_FILE), "version = 1\nnot toml [").expect("bad");
    let settings =
        RepositorySettings { structural_merge_enabled: Some(true), ..Default::default() };
    seed_repository_records(app_data.path(), std::slice::from_ref(&common), settings);

    let store = open_app_sql_store(app_data.path()).expect("open survives a failed migration");
    let failures = &store.settings_migration_report().failures;
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].path, common.join(REPOSITORY_SETTINGS_FILE));
    assert_eq!(store.settings_migration_report().repositories_migrated, 0);
    let identity = common.to_str().expect("utf-8 path");
    assert!(matches!(get_repository_settings(&store, identity), Err(Error::SettingsFile { .. })));
    close(&store);
    let engine =
        Engine::open(&durable_engine_path(app_data.path()), DEFAULT_COMMIT_LIMITS).expect("engine");
    let kept = engine
        .snapshot()
        .expect("snapshot")
        .get(&REPOSITORY_SETTINGS, &RecordKey::new().text(identity));
    assert!(kept.expect("read").is_some());
}

#[test]
fn a_failed_app_migration_is_retried_and_a_deleted_record_is_not_an_error() {
    let root = tempfile::tempdir().expect("root");
    let settings = restoring_settings();
    let store = open_app_sql_store(root.path()).expect("open");
    seed_legacy_app_settings(&store, &settings);
    close(&store);
    std::fs::write(root.path().join(SETTINGS_FILE_NAME), "version = 1\nbroken [").expect("bad");

    let failing = open_app_sql_store(root.path()).expect("open survives");
    assert_eq!(failing.settings_migration_report().failures.len(), 1);
    assert!(legacy_record_present(&failing));
    close(&failing);

    std::fs::remove_file(root.path().join(SETTINGS_FILE_NAME)).expect("remove bad file");
    let retried = open_app_sql_store(root.path()).expect("retry open");
    assert!(retried.settings_migration_report().app_settings_migrated);
    assert!(retried.settings_migration_report().failures.is_empty());
    assert_eq!(get_app_settings(&retried).expect("read"), Some(settings));
    close(&retried);

    let idle = open_app_sql_store(root.path()).expect("idle open");
    assert!(!idle.settings_migration_report().app_settings_migrated);
    assert!(idle.settings_migration_report().failures.is_empty());
}

#[test]
fn non_canonical_and_non_repository_identities_are_refused_and_write_nothing() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let repositories = tempfile::tempdir().expect("repositories");
    let real = repositories.path().join("real").join(".git");
    make_repository(&real);
    let plain = repositories.path().join("plain");
    std::fs::create_dir_all(&plain).expect("plain directory");
    let dotted = format!("{}/../real/.git", plain.display());
    let settings = RepositorySettings::default();
    let refused = [dotted, "relative/.git".to_owned(), plain.to_str().expect("utf-8").to_owned()];
    assert!(refused.len() >= 3);
    for identity in &refused {
        assert!(put_repository_settings(&store, identity, settings).is_err(), "{identity}");
        assert!(get_repository_settings(&store, identity).is_err(), "{identity}");
    }
    assert!(!plain.join("gitvane").exists());
    assert!(!real.join("gitvane").exists());
    assert!(!repositories.path().join("relative").exists());
}

#[test]
fn a_failing_staging_cleanup_is_reported_with_the_original_failure() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let blocker = root.path().join(format!("{SETTINGS_FILE_NAME}.{}.staging", std::process::id()));
    std::fs::create_dir(&blocker).expect("blocker");
    let error = put_app_settings(&store, &AppSettings::default()).expect_err("write must fail");
    assert!(error.to_string().contains("staging cleanup failed"), "{error}");
}

#[test]
fn a_newer_settings_file_is_not_overwritten() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let path = root.path().join(SETTINGS_FILE_NAME);
    let newer = "version = 99\n[general]\nfuture = true\n";
    std::fs::write(&path, newer).expect("newer file");
    assert!(matches!(
        put_app_settings(&store, &AppSettings::default()),
        Err(Error::SettingsFile { .. })
    ));
    assert_eq!(std::fs::read_to_string(&path).expect("reread"), newer);
}

#[test]
fn an_edited_file_wins_over_a_diverging_legacy_record_and_the_record_is_dropped() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    seed_legacy_app_settings(&store, &restoring_settings());
    close(&store);
    let edited = "version = 1\n[general]\nrestoreSessionOnLaunch = false\n";
    std::fs::write(root.path().join(SETTINGS_FILE_NAME), edited).expect("edited file");

    let reopened = open_app_sql_store(root.path()).expect("migrating open");
    assert!(reopened.settings_migration_report().failures.is_empty());
    assert!(!legacy_record_present(&reopened));
    assert_eq!(get_app_settings(&reopened).expect("read"), Some(AppSettings::default()));
    assert_eq!(
        std::fs::read_to_string(root.path().join(SETTINGS_FILE_NAME)).expect("reread"),
        edited
    );
}

#[test]
fn a_version_one_file_reads_unchanged_and_is_upgraded_on_write() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let path = root.path().join(SETTINGS_FILE_NAME);
    std::fs::write(&path, "version = 1\n[general]\nrestoreSessionOnLaunch = false\n")
        .expect("version one file");
    let read = get_app_settings(&store).expect("read").expect("settings");
    assert!(!read.general.restore_session_on_launch);
    put_app_settings(&store, &AppSettings::default()).expect("write");
    let rewritten = std::fs::read_to_string(&path).expect("reread");
    assert!(rewritten.starts_with("version = 4\n"), "{rewritten}");
}

#[test]
fn a_stored_offline_default_in_a_version_three_file_reads_as_online() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let path = root.path().join(SETTINGS_FILE_NAME);
    std::fs::write(&path, "version = 3\n[dependencyInsights]\nnetworkMode = \"offline\"\n")
        .expect("version three file");
    let read = get_app_settings(&store).expect("read").expect("settings");
    assert!(read.dependency_insights.network_mode.is_online());
    put_app_settings(&store, &read).expect("write");
    let rewritten = std::fs::read_to_string(&path).expect("reread");
    assert!(rewritten.starts_with("version = 4\n"), "{rewritten}");
}

#[test]
fn an_offline_choice_in_a_version_four_file_is_kept() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    std::fs::write(
        root.path().join(SETTINGS_FILE_NAME),
        "version = 4\n[dependencyInsights]\nnetworkMode = \"offline\"\n",
    )
    .expect("version four file");
    let read = get_app_settings(&store).expect("read").expect("settings");
    assert!(!read.dependency_insights.network_mode.is_online());
}

fn dependency_file(version: u8, body: &str) -> String {
    format!("version = {version}\n[dependencyInsights]\n{body}")
}

fn read_with_file(contents: &str) -> Result<Option<AppSettings>, Error> {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    std::fs::write(root.path().join(SETTINGS_FILE_NAME), contents).expect("settings file");
    get_app_settings(&store)
}

#[test]
fn legacy_flags_equal_to_the_old_default_read_online_and_explicit_offline_is_kept() {
    for version in [1, 2] {
        let default_pair =
            dependency_file(version, "offlineOnly = true\nonlineScanEnabled = false\n");
        let read = read_with_file(&default_pair).expect("read").expect("settings");
        assert!(read.dependency_insights.network_mode.is_online(), "{default_pair}");

        let enabled = dependency_file(version, "offlineOnly = false\nonlineScanEnabled = true\n");
        let read = read_with_file(&enabled).expect("read").expect("settings");
        assert!(read.dependency_insights.network_mode.is_online(), "{enabled}");

        let explicit = dependency_file(version, "offlineOnly = false\nonlineScanEnabled = false\n");
        let read = read_with_file(&explicit).expect("read").expect("settings");
        assert!(!read.dependency_insights.network_mode.is_online(), "{explicit}");
    }
}

#[test]
fn a_version_five_file_is_rejected() {
    let result = read_with_file(&dependency_file(5, "networkMode = \"online\"\n"));
    assert!(matches!(result, Err(Error::SettingsFile { .. })), "{result:?}");
}

#[test]
fn a_legacy_record_with_a_stored_offline_default_migrates_as_online() {
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let mut stored = AppSettings::default();
    stored.dependency_insights.network_mode = shared_types::DependencyNetworkMode::Offline;
    seed_legacy_app_settings(&store, &stored);
    close(&store);

    let migrated = open_app_sql_store(root.path()).expect("migrating open");
    assert!(migrated.settings_migration_report().app_settings_migrated);
    let read = get_app_settings(&migrated).expect("read").expect("settings");
    assert!(read.dependency_insights.network_mode.is_online());
}
