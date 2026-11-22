use redb::{Database, TableDefinition};
use serde::Serialize;
use shared_errors::Error;
use shared_types::{DependencyCooldown, DependencyPolicyState, Ecosystem, PolicyKind, PolicyScope};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, DEPENDENCY_POLICIES, Engine, MigrationBackup, RecordKey,
};

const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const PREVIOUS_ENGINE_FORMAT: u32 = 3;
const LEGACY_VALUE_FORMAT: u8 = 1;
const RECORD_VERSION: u64 = 9;
const REPOSITORY: &str = "/repo/one/.git";
const COLLIDING_GROUP: &str = "defer:cratesIo:a:b";
const MALFORMED_GROUP: &str = "defer";

#[derive(Serialize)]
struct LegacyPolicy {
    id: String,
    group: String,
    kind: PolicyKind,
    ecosystem: Ecosystem,
    package: String,
    manifest: Option<String>,
    version: String,
    until_day: Option<i64>,
    reason: String,
    scope: PolicyScope,
    set_by: String,
    set_at_day: i64,
    next_version: Option<String>,
    advisory: Option<String>,
}

#[derive(Serialize)]
struct LegacyState {
    policies: Vec<LegacyPolicy>,
    cooldown: DependencyCooldown,
}

fn legacy(
    id: &str,
    group: &str,
    kind: PolicyKind,
    package: &str,
    manifest: Option<&str>,
    advisory: Option<&str>,
) -> LegacyPolicy {
    LegacyPolicy {
        id: id.to_owned(),
        group: group.to_owned(),
        kind,
        ecosystem: Ecosystem::CratesIo,
        package: package.to_owned(),
        manifest: manifest.map(str::to_owned),
        version: "1.0.0".to_owned(),
        until_day: Some(20_000),
        reason: "pinned".to_owned(),
        scope: PolicyScope::Manifest,
        set_by: "tester".to_owned(),
        set_at_day: 19_990,
        next_version: None,
        advisory: advisory.map(str::to_owned),
    }
}

fn migrate(policies: Vec<LegacyPolicy>) -> Result<DependencyPolicyState, Error> {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("engine.redb");
    Engine::open_at(
        &path,
        DEFAULT_COMMIT_LIMITS,
        PREVIOUS_ENGINE_FORMAT,
        &[],
        MigrationBackup::Skip,
    )
    .expect("create previous engine")
    .close()
    .expect("close");
    let payload =
        postcard::to_allocvec(&LegacyState { policies, cooldown: DependencyCooldown::default() })
            .expect("encode legacy");
    let key =
        [DEPENDENCY_POLICIES.prefix().bytes, RecordKey::new().text(REPOSITORY).as_bytes()].concat();
    let stored =
        [RECORD_VERSION.to_be_bytes().as_slice(), &[LEGACY_VALUE_FORMAT], &payload].concat();
    {
        let database = Database::create(&path).expect("raw open");
        let transaction = database.begin_write().expect("raw write");
        transaction
            .open_table(RAW_RECORDS)
            .expect("raw table")
            .insert(key.as_slice(), stored.as_slice())
            .expect("raw insert");
        transaction.commit().expect("raw commit");
    }
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS)?;
    let record = engine
        .snapshot()?
        .get(&DEPENDENCY_POLICIES, &RecordKey::new().text(REPOSITORY))?
        .expect("record kept");
    assert_eq!(record.version.get(), RECORD_VERSION);
    Ok(record.value)
}

#[test]
fn legacy_policy_groups_are_rewritten_to_the_typed_group_key() {
    let state = migrate(vec![
        legacy(COLLIDING_GROUP, COLLIDING_GROUP, PolicyKind::Defer, "a", Some("b"), None),
        legacy(
            "defer:cratesIo:a:b:RUSTSEC-1",
            COLLIDING_GROUP,
            PolicyKind::Waiver,
            "a",
            Some("b"),
            Some("RUSTSEC-1"),
        ),
    ])
    .expect("migrate");

    assert_eq!(state.policies.len(), 2);
    assert!(state.policies.iter().all(|policy| policy.head_kind == PolicyKind::Defer));
    assert_eq!(state.policies[1].kind, PolicyKind::Waiver);
    assert_eq!(state.cooldown, DependencyCooldown::default());
}

#[test]
fn keys_that_collided_under_separator_joining_become_distinct_groups() {
    let state = migrate(vec![
        legacy("first", COLLIDING_GROUP, PolicyKind::Defer, "a", Some("b"), None),
        legacy("second", COLLIDING_GROUP, PolicyKind::Defer, "a:b", None, None),
    ])
    .expect("migrate");

    assert_eq!(state.policies.len(), 2);
    assert_ne!(state.policies[0].group(), state.policies[1].group());
}

#[test]
fn a_group_key_without_a_separator_fails_with_a_typed_error() {
    let outcome = migrate(vec![legacy(
        MALFORMED_GROUP,
        MALFORMED_GROUP,
        PolicyKind::Defer,
        "a",
        Some("b"),
        None,
    )]);

    assert!(matches!(outcome, Err(Error::Store { operation: "migrate", .. })));
}

#[test]
fn a_group_key_disagreeing_with_its_record_fails_with_a_typed_error() {
    let outcome = migrate(vec![legacy(
        COLLIDING_GROUP,
        COLLIDING_GROUP,
        PolicyKind::Defer,
        "other",
        Some("b"),
        None,
    )]);

    assert!(matches!(outcome, Err(Error::Store { operation: "migrate", .. })));
}
