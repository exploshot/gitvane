use std::time::Duration;

use store::{JobKind, MAINTENANCE_JOB_BUDGET, SqlStore, WRITE_JOB_BUDGET};

use crate::sql_support::{BASE_TIMESTAMP, repository, scratch};

const APP_DATA_CHILD: &str = "gitvane";
const OVERRUN_MARGIN: Duration = Duration::from_millis(150);
const READ_AFTER_WRITE_ROUNDS: i64 = 25;
const INTERACTIVE_OPERATION: &str = "hold_interactive_lane";
const MAINTENANCE_OPERATION: &str = "hold_maintenance_lane";
const READ_OPERATION: &str = "list_repositories";

struct OverrunCase {
    kind: JobKind,
    operation: &'static str,
    hold: Duration,
}

async fn seeded_store(directory: &std::path::Path) -> SqlStore {
    let store = store::open_app_sql_store(&directory.join(APP_DATA_CHILD)).expect("store opened");
    store.upsert_repository(repository()).await.expect("repository seeded");
    store
}

#[tokio::test]
async fn jobs_over_budget_are_logged_with_their_operation_and_jobs_within_budget_are_not() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let cases = [
        OverrunCase {
            kind: JobKind::Write,
            operation: INTERACTIVE_OPERATION,
            hold: WRITE_JOB_BUDGET + OVERRUN_MARGIN,
        },
        OverrunCase {
            kind: JobKind::Maintenance,
            operation: MAINTENANCE_OPERATION,
            hold: MAINTENANCE_JOB_BUDGET + OVERRUN_MARGIN,
        },
    ];
    let overrun_cases = cases.iter().filter(|case| case.hold > case.kind.budget()).count();
    assert!(overrun_cases >= 2, "only {overrun_cases} overrun cases");

    store.hold_interactive_lane(cases[0].hold).await.expect("interactive hold");
    store.hold_maintenance_lane(cases[1].hold).await.expect("maintenance hold");
    store.list_repositories().await.expect("read served");

    let logged = store.over_budget_jobs();
    assert_eq!(logged.len(), overrun_cases, "logged {logged:?}");
    for case in &cases {
        assert!(
            logged
                .iter()
                .any(|job| job.kind == case.kind && job.operation.contains(case.operation)),
            "{} not logged: {logged:?}",
            case.operation
        );
    }
    assert!(logged.iter().all(|job| !job.operation.contains(READ_OPERATION)));
}

#[tokio::test]
async fn a_read_after_an_awaited_write_sees_that_write() {
    let directory = scratch();
    let store = seeded_store(directory.path()).await;
    let mut observed = 0_i64;

    for round in 1..=READ_AFTER_WRITE_ROUNDS {
        let mut record = repository();
        record.last_opened_at = BASE_TIMESTAMP + round;
        store.upsert_repository(record.clone()).await.expect("write applied");
        let found = store.find_repository(record.id.clone()).await.expect("read served");
        let found = found.expect("repository present");
        assert_eq!(found.last_opened_at, BASE_TIMESTAMP + round);
        observed += 1;
    }

    assert_eq!(observed, READ_AFTER_WRITE_ROUNDS);
    assert!(observed >= 2);
}
