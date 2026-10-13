use diesel::prelude::*;
use diesel::sql_types::{Binary, Text};
use diesel_migrations::MigrationHarness;
use shared_types::{TrackerConnection, TrackerSource};
use store::{MIGRATIONS, TRACKER_ENCODING_VERSION, get_tracker_connection, open_app_sql_store};

use crate::sql_support::{open_in, revert_after, scratch};

const PREVIOUS_VERSION: &str = "00000000000118";
const JIRA_TRACKER_SOURCE_VERSION: &str = "00000000000119";
const LEGACY_RECORD_KEY: &str = "legacy-tracker";
const LEGACY_JSON: &str = r#"{"connectionId":"legacy-tracker","baseUrl":"https://tracker.example/youtrack/","label":"Work tracker"}"#;
const EXPECTED_TRACKER_RECORDS: usize = 1;

#[derive(QueryableByName)]
struct StoredPayload {
    #[diesel(sql_type = Binary)]
    payload: Vec<u8>,
}

fn tracker_payloads(connection: &mut SqliteConnection) -> Vec<StoredPayload> {
    diesel::sql_query("SELECT payload FROM durable_tracker_connections WHERE record_key = ?")
        .bind::<Text, _>(LEGACY_RECORD_KEY)
        .load(connection)
        .expect("tracker payloads")
}

#[test]
fn jira_source_migration_rewrites_a_legacy_tracker_and_keeps_it_readable() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_VERSION);
    let mut legacy_payload = vec![TRACKER_ENCODING_VERSION];
    legacy_payload.extend_from_slice(LEGACY_JSON.as_bytes());
    diesel::sql_query(
        "INSERT INTO durable_tracker_connections (record_key, payload) VALUES (?, ?)",
    )
    .bind::<Text, _>(LEGACY_RECORD_KEY)
    .bind::<Binary, _>(legacy_payload.as_slice())
    .execute(&mut connection)
    .expect("legacy tracker inserted");
    let before = tracker_payloads(&mut connection);
    assert_eq!(before.len(), EXPECTED_TRACKER_RECORDS);
    assert_eq!(before[0].payload, legacy_payload);

    let applied = connection.run_next_migration(MIGRATIONS).expect("Jira migration applied");
    assert_eq!(applied.to_string(), JIRA_TRACKER_SOURCE_VERSION);
    let after = tracker_payloads(&mut connection);
    assert_eq!(after.len(), EXPECTED_TRACKER_RECORDS);
    let (version, json_bytes) = after[0].payload.split_first().expect("versioned tracker");
    assert_eq!(*version, TRACKER_ENCODING_VERSION);
    let migrated: serde_json::Value = serde_json::from_slice(json_bytes).expect("migrated JSON");
    assert_eq!(migrated["source"], "youTrack");
    assert_eq!(migrated["connectionId"], LEGACY_RECORD_KEY);
    assert_eq!(migrated["baseUrl"], "https://tracker.example/youtrack/");
    assert_eq!(migrated["label"], "Work tracker");
    drop(connection);

    let sql = open_app_sql_store(directory.path()).expect("upgraded store");
    let expected = TrackerConnection {
        connection_id: LEGACY_RECORD_KEY.to_owned(),
        base_url: "https://tracker.example/youtrack/".to_owned(),
        label: "Work tracker".to_owned(),
        source: TrackerSource::YouTrack,
    };
    assert_eq!(
        get_tracker_connection(&sql, LEGACY_RECORD_KEY).expect("upgraded tracker lookup"),
        Some(expected)
    );
}
