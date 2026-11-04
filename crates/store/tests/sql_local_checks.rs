use diesel::RunQueryDsl;
use diesel::deserialize::QueryableByName;
use shared_errors::microvm::ResidueKind;
use shared_errors::{MicroVmSessionId, TeardownResidue};
use shared_types::{
    LocalCheckDefinition, LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict,
    LocalCommitOid, LocalPullRequestId, LocalRepositoryIdentity, MAX_LOCAL_CHECK_DEFINITIONS,
    MAX_LOCAL_CHECK_NAME_BYTES, MAX_LOCAL_CHECK_RUN_RESULTS,
};
use store::{
    MAX_LOCAL_CHECK_RUNS_PER_HEAD, latest_local_check_run, latest_local_check_verdict,
    list_local_check_definitions, put_local_check_definition, record_local_check_run,
    remove_local_check_definition,
};

use crate::sql_support::{open_in, scratch};

const REPOSITORY: &str = "repository";
const PULL_REQUEST: &str = "local-pr";
const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RUNS_TO_RECORD: i64 = MAX_LOCAL_CHECK_RUNS_PER_HEAD + 3;
const CHECK_SESSION_ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHECK_SUCCESS_EXIT: i32 = 0;
const CHECK_RESULT_FLOOR: usize = 1;
const TEARDOWN_RUN_START: i64 = 40;

#[derive(QueryableByName)]
struct RunPopulation {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    population: i64,
}

fn definition(name: &str, program: &str) -> LocalCheckDefinition {
    LocalCheckDefinition {
        name: name.to_owned(),
        program: program.to_owned(),
        args: vec!["--version".to_owned()],
        timeout_secs: 30,
    }
}

fn run(head_oid: &str, started_at: i64, verdict: LocalCheckVerdict) -> LocalCheckRun {
    let checks = match &verdict {
        LocalCheckVerdict::NotRun => Vec::new(),
        LocalCheckVerdict::Green => vec![LocalCheckResult {
            name: "test".to_owned(),
            status: LocalCheckStatus::Passed,
            output_excerpt: String::new(),
        }],
        LocalCheckVerdict::Red { failed } => failed
            .iter()
            .map(|name| LocalCheckResult {
                name: name.clone(),
                status: LocalCheckStatus::Failed { exit_code: 1 },
                output_excerpt: String::new(),
            })
            .collect(),
    };
    LocalCheckRun {
        head_oid: LocalCommitOid::new(head_oid),
        started_at,
        finished_at: started_at + 1,
        checks,
        verdict,
    }
}

#[test]
fn run_with_verdict_disagreeing_with_checks_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let pull_request = LocalPullRequestId::new(PULL_REQUEST);
    let mut inconsistent = run(HEAD_A, 10, LocalCheckVerdict::Green);
    assert_eq!(inconsistent.checks.len(), 1, "check population");
    inconsistent.verdict = LocalCheckVerdict::Red { failed: vec!["test".to_owned()] };

    assert!(matches!(
        record_local_check_run(&mut connection, &repository, &pull_request, &inconsistent),
        Err(shared_errors::Error::Validation { .. })
    ));
}

#[test]
fn passed_command_with_teardown_residue_persists_red_and_refuses_green() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let pull_request = LocalPullRequestId::new(PULL_REQUEST);
    let mut report = run(HEAD_A, TEARDOWN_RUN_START, LocalCheckVerdict::Green);
    report.checks.first_mut().expect("check result").status = LocalCheckStatus::TeardownFailed {
        exit_code: CHECK_SUCCESS_EXIT,
        session_id: MicroVmSessionId::try_from(CHECK_SESSION_ID.to_owned()).expect("session id"),
        residue: vec![TeardownResidue {
            kind: ResidueKind::VmProcess,
            identifier: CHECK_SESSION_ID.to_owned(),
        }],
    };
    assert!(matches!(
        record_local_check_run(&mut connection, &repository, &pull_request, &report),
        Err(shared_errors::Error::Validation { .. })
    ));
    report.verdict = LocalCheckVerdict::Red { failed: vec!["test".to_owned()] };
    record_local_check_run(&mut connection, &repository, &pull_request, &report)
        .expect("record red teardown refusal");
    drop(connection);
    let mut connection = open_in(directory.path());
    let stored = latest_local_check_run(
        &mut connection,
        &repository,
        &pull_request,
        &LocalCommitOid::new(HEAD_A),
    )
    .expect("latest run")
    .expect("persisted teardown refusal");
    assert!(stored.checks.len() >= CHECK_RESULT_FLOOR);
    let LocalCheckStatus::TeardownFailed { residue, .. } = &stored.checks[0].status else {
        panic!("persisted typed teardown refusal expected");
    };
    assert!(residue.len() >= CHECK_RESULT_FLOOR);
    let LocalCheckVerdict::Red { failed } = &stored.verdict else {
        panic!("teardown residue must remain red");
    };
    assert!(failed.len() >= CHECK_RESULT_FLOOR);
    assert_eq!(stored, report);
}

#[test]
fn definitions_round_trip_replace_and_remove_per_repository() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let initial = definition("lint", "true");
    let replacement = definition("lint", "false");

    put_local_check_definition(&mut connection, &repository, &initial).expect("store definition");
    put_local_check_definition(&mut connection, &repository, &replacement)
        .expect("replace definition");
    let listed = list_local_check_definitions(&mut connection, &repository).expect("list");
    assert_eq!(listed.len(), 1, "definition population");
    assert_eq!(listed, vec![replacement]);
    assert!(remove_local_check_definition(&mut connection, &repository, "lint").expect("remove"));
    let empty = list_local_check_definitions(&mut connection, &repository).expect("empty list");
    assert_eq!(empty.len(), 0, "removed definition population");
}

#[test]
fn definition_bounds_are_refused_before_sql_write() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let oversized = definition(&"x".repeat(MAX_LOCAL_CHECK_NAME_BYTES + 1), "true");

    assert!(put_local_check_definition(&mut connection, &repository, &oversized).is_err());
    let listed = list_local_check_definitions(&mut connection, &repository).expect("list");
    assert_eq!(listed.len(), 0, "refused definition population");
}

#[test]
fn maximum_definitions_and_review_results_round_trip() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let pull_request = LocalPullRequestId::new(PULL_REQUEST);
    for index in 0..MAX_LOCAL_CHECK_DEFINITIONS {
        put_local_check_definition(
            &mut connection,
            &repository,
            &definition(&format!("check-{index}"), "true"),
        )
        .expect("definition within limit");
    }
    let stored = list_local_check_definitions(&mut connection, &repository).expect("list");
    assert_eq!(stored.len(), MAX_LOCAL_CHECK_DEFINITIONS);
    let mut report = run(HEAD_A, 10, LocalCheckVerdict::Green);
    report.checks = (0..MAX_LOCAL_CHECK_RUN_RESULTS)
        .map(|index| LocalCheckResult {
            name: format!("result-{index}"),
            status: LocalCheckStatus::Passed,
            output_excerpt: String::new(),
        })
        .collect();
    record_local_check_run(&mut connection, &repository, &pull_request, &report)
        .expect("record full review");
    assert_eq!(
        latest_local_check_run(
            &mut connection,
            &repository,
            &pull_request,
            &LocalCommitOid::new(HEAD_A),
        )
        .expect("latest"),
        Some(report),
    );
}

#[test]
fn latest_run_is_selected_per_exact_head_and_missing_is_not_run() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let pull_request = LocalPullRequestId::new(PULL_REQUEST);
    let older = run(HEAD_A, 10, LocalCheckVerdict::Red { failed: vec!["test".to_owned()] });
    let latest = run(HEAD_A, 20, LocalCheckVerdict::Green);
    let other = run(HEAD_B, 30, LocalCheckVerdict::Green);

    record_local_check_run(&mut connection, &repository, &pull_request, &older).expect("older");
    record_local_check_run(&mut connection, &repository, &pull_request, &latest).expect("latest");
    record_local_check_run(&mut connection, &repository, &pull_request, &other).expect("other");

    assert_eq!(
        latest_local_check_run(
            &mut connection,
            &repository,
            &pull_request,
            &LocalCommitOid::new(HEAD_A),
        )
        .expect("latest run"),
        Some(latest)
    );
    assert_eq!(
        latest_local_check_verdict(
            &mut connection,
            &repository,
            &pull_request,
            &LocalCommitOid::new("cccccccccccccccccccccccccccccccccccccccc"),
        )
        .expect("missing verdict"),
        LocalCheckVerdict::NotRun
    );
}

#[test]
fn recording_runs_prunes_superseded_rows_per_pull_request_and_head() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let repository = LocalRepositoryIdentity::new(REPOSITORY);
    let pull_request = LocalPullRequestId::new(PULL_REQUEST);
    let latest = run(HEAD_A, RUNS_TO_RECORD - 1, LocalCheckVerdict::Green);

    for started_at in 0..RUNS_TO_RECORD {
        let recorded = run(HEAD_A, started_at, LocalCheckVerdict::Green);
        record_local_check_run(&mut connection, &repository, &pull_request, &recorded)
            .expect("record check run");
    }

    let population = diesel::sql_query(
        "SELECT COUNT(*) AS population FROM local_check_runs WHERE repository_identity = ? AND local_pull_request_id = ? AND head_oid = ?",
    )
    .bind::<diesel::sql_types::Text, _>(REPOSITORY)
    .bind::<diesel::sql_types::Text, _>(PULL_REQUEST)
    .bind::<diesel::sql_types::Text, _>(HEAD_A)
    .get_result::<RunPopulation>(&mut connection)
    .expect("run population")
    .population;

    assert!(population >= MAX_LOCAL_CHECK_RUNS_PER_HEAD, "retained run population");
    assert_eq!(population, MAX_LOCAL_CHECK_RUNS_PER_HEAD);
    assert_eq!(
        latest_local_check_run(
            &mut connection,
            &repository,
            &pull_request,
            &LocalCommitOid::new(HEAD_A),
        )
        .expect("latest retained run"),
        Some(latest)
    );
}
