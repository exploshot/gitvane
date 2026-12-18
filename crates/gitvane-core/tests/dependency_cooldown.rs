#![cfg(unix)]

use gitvane_core::dependency_policy::{read, set_cooldown};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{COOLDOWN_MAX_DAYS, DependencyCooldown};

const REPOSITORY_DIRECTORY: &str = "repository.git";
const SAVED_GLOBAL_DAYS: u32 = 14;
const SAVED_NPM_DAYS: u32 = 30;
const SAVED_CRATES_DAYS: u32 = 3;
const REJECTED_FIELD_COUNT: usize = 3;

fn saved() -> DependencyCooldown {
    DependencyCooldown {
        global_days: SAVED_GLOBAL_DAYS,
        npm_days: Some(SAVED_NPM_DAYS),
        crates_io_days: Some(SAVED_CRATES_DAYS),
        security_bypass: false,
    }
}

#[test]
fn set_cooldown_round_trips_through_the_policy_state() {
    let root = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(root.path()).unwrap();
    let common = root.path().join(REPOSITORY_DIRECTORY);
    let expected = saved();
    assert!(expected.is_valid());
    assert_ne!(read(&store, &common).unwrap().cooldown, expected);
    set_cooldown(&store, &common, expected).unwrap();
    assert_eq!(read(&store, &common).unwrap().cooldown, expected);
}

#[test]
fn set_cooldown_rejects_each_out_of_range_field_and_keeps_the_stored_value() {
    let root = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(root.path()).unwrap();
    let common = root.path().join(REPOSITORY_DIRECTORY);
    let over = COOLDOWN_MAX_DAYS + 1;
    let candidates = [
        DependencyCooldown { global_days: over, ..saved() },
        DependencyCooldown { npm_days: Some(over), ..saved() },
        DependencyCooldown { crates_io_days: Some(over), ..saved() },
    ];
    assert_eq!(candidates.len(), REJECTED_FIELD_COUNT);
    let before = read(&store, &common).unwrap().cooldown;
    for candidate in candidates {
        let error = set_cooldown(&store, &common, candidate).unwrap_err();
        assert!(matches!(
            error,
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::CooldownOutOfRange {
                    days,
                    maximum: COOLDOWN_MAX_DAYS,
                },
            } if days == over
        ));
    }
    assert_eq!(read(&store, &common).unwrap().cooldown, before);
}
