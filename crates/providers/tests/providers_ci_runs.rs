use super::support::{ScriptedTransport, client, cloud_scope, response};

use std::collections::BTreeMap;
use std::sync::Arc;

use providers::contract::{auth::AuthScheme, identity::*};
use providers::forgejo::ForgejoAdapter;
use providers::github::GithubAdapter;
use providers::gitlab::GitlabAdapter;
use providers::transport::conditional::ConditionalFetch;
use providers::transport::{ApiClient, HttpResponse, TransportResult};
use reqwest::{StatusCode, header::HeaderMap};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::ci_runs::{CiRunFilter, CiRunState};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET: &str = "fixture-token-never-live";
const STARTED: &str = "2026-09-06T12:00:00Z";
const FINISHED: &str = "2026-09-06T12:05:00Z";

fn connected(kind: ProviderKind, transport: &Arc<ScriptedTransport>) -> ApiClient {
    let scope = cloud_scope(kind, "1");
    client(&scope, transport.clone(), AuthScheme::default_for(kind), SECRET)
}

fn identity(kind: ProviderKind) -> RepositoryIdentity {
    RepositoryIdentity::new(
        cloud_scope(kind, "1"),
        RemoteRepositoryId::from_number(42),
        RepositoryLocator::parse("group/project").unwrap(),
    )
}

fn repository(web: &str) -> Value {
    json!({"id":42,"full_name":"group/project","fork":false,"default_branch":"main",
        "permissions":{"pull":true,"push":true,"admin":false},
        "html_url":format!("{web}/group/project")})
}

fn status(status: StatusCode) -> TransportResult {
    Ok(HttpResponse { status, headers: HeaderMap::new(), body: b"{}".to_vec() })
}

fn pipeline() -> Value {
    json!({"id":7,"iid":3,"ref":"main","sha":HEAD,"status":"success",
        "created_at":STARTED,"started_at":STARTED,"finished_at":FINISHED,
        "user":{"username":"author"}})
}

fn jobs(count: u64) -> Value {
    Value::Array(
        (1..=count)
            .map(|id| {
                json!({"id":id,"name":format!("unit ({id})"),"stage":"test","status":"failed",
                    "started_at":STARTED,"finished_at":FINISHED})
            })
            .collect(),
    )
}

fn graph() -> Value {
    json!({"data":{"project":{"pipeline":{
        "stages":{"nodes":[{"name":"test"}]},
        "jobs":{"nodes":[{"name":"unit (2)","needs":{"nodes":[{"name":"unit (1)"}]}}],
            "pageInfo":{"hasNextPage":false}}}}}})
}

#[tokio::test]
async fn gitlab_run_lists_a_matrix_of_sixty_jobs() {
    let transport = ScriptedTransport::new(vec![
        response(pipeline()),
        response(jobs(60)),
        response(json!([])),
        response(graph()),
    ]);
    let adapter = GitlabAdapter::new(connected(ProviderKind::GitLab, &transport)).unwrap();
    let fetched = adapter.ci_run(&identity(ProviderKind::GitLab), "7", None).await.unwrap();
    let value = fetched.unwrap().detail;
    assert_eq!(value.jobs.len(), 60);
    assert_eq!(value.run.state, CiRunState::Success);
    assert_eq!(value.run.actor.as_deref(), Some("author"));
    assert_eq!(value.run.duration_seconds(), Some(300));
    assert!(value.jobs.iter().all(|job| job.stage.as_deref() == Some("test")));
    assert_eq!(value.jobs[1].needs, vec!["1".to_owned()]);
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn a_run_deleted_at_the_provider_is_not_found() {
    let transport = ScriptedTransport::new(vec![status(StatusCode::NOT_FOUND)]);
    let adapter = GitlabAdapter::new(connected(ProviderKind::GitLab, &transport)).unwrap();
    let error = adapter.ci_run(&identity(ProviderKind::GitLab), "7", None).await.unwrap_err();
    assert!(matches!(error, Error::ProviderResponse { status_code: 404, .. }), "{error:?}");
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_token_without_rights_cannot_cancel() {
    let transport = ScriptedTransport::new(vec![status(StatusCode::FORBIDDEN)]);
    let adapter = GitlabAdapter::new(connected(ProviderKind::GitLab, &transport)).unwrap();
    let error = adapter.ci_cancel(&identity(ProviderKind::GitLab), "7").await.unwrap_err();
    let Error::Dispatch { source, .. } = error else {
        panic!("expected a dispatched refusal, got {error:?}");
    };
    assert!(matches!(*source, Error::ProviderPermissionDenied { .. }), "{source:?}");
    transport.assert_exhausted(1);
}

#[tokio::test]
async fn a_token_without_rights_cannot_start() {
    let transport = ScriptedTransport::new(vec![
        response(repository("https://github.com")),
        status(StatusCode::FORBIDDEN),
    ]);
    let adapter = GithubAdapter::new(connected(ProviderKind::GitHub, &transport)).unwrap();
    let identity = identity(ProviderKind::GitHub);
    let error = adapter.ci_start(&identity, "ci.yml", "main", &BTreeMap::new()).await.unwrap_err();
    let Error::Dispatch { source, .. } = error else {
        panic!("expected a dispatched refusal, got {error:?}");
    };
    assert!(matches!(*source, Error::ProviderPermissionDenied { .. }), "{source:?}");
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn a_run_id_that_is_not_a_number_is_never_requested() {
    let transport = ScriptedTransport::new(Vec::new());
    let adapter = GitlabAdapter::new(connected(ProviderKind::GitLab, &transport)).unwrap();
    assert!(adapter.ci_cancel(&identity(ProviderKind::GitLab), "7/../8").await.is_err());
    transport.assert_zero_requests();
}

#[tokio::test]
async fn github_lists_runs_with_the_chosen_filter() {
    let runs = json!({"total_count":1,"workflow_runs":[{"id":9,"name":"CI","run_number":4,
        "head_branch":"main","head_sha":HEAD,"status":"completed","conclusion":"failure",
        "run_started_at":STARTED,"updated_at":FINISHED,"run_attempt":2,
        "path":".github/workflows/ci.yml@main","actor":{"login":"author"}}]});
    let transport =
        ScriptedTransport::new(vec![response(repository("https://github.com")), response(runs)]);
    let adapter = GithubAdapter::new(connected(ProviderKind::GitHub, &transport)).unwrap();
    let filter = CiRunFilter {
        branch: Some("main".into()),
        state: Some(CiRunState::Failure),
        ..CiRunFilter::default()
    };
    let fetched = adapter.ci_runs(&identity(ProviderKind::GitHub), &filter, 1, None).await.unwrap();
    let ConditionalFetch::Fresh { value, .. } = fetched else {
        panic!("expected a fresh page");
    };
    assert_eq!(value.runs.len(), 1);
    assert_eq!(value.next_page, None);
    assert_eq!(value.runs[0].state, CiRunState::Failure);
    assert_eq!(value.runs[0].workflow_path.as_deref(), Some(".github/workflows/ci.yml"));
    let request = transport.path_and_query(1);
    assert!(request.contains("/actions/runs?"), "{request}");
    assert!(request.contains("branch=main") && request.contains("status=failure"), "{request}");
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn github_generated_workflow_paths_name_no_repository_file() {
    let run = |id: u64, path: &str| json!({"id":id,"name":"CodeQL","head_sha":HEAD,"status":"queued","path":path});
    let runs = json!({"total_count":2,"workflow_runs":[
        run(9, "dynamic/github-code-scanning/codeql"),
        run(10, ".github/workflows/ci.yml")]});
    let transport =
        ScriptedTransport::new(vec![response(repository("https://github.com")), response(runs)]);
    let adapter = GithubAdapter::new(connected(ProviderKind::GitHub, &transport)).unwrap();
    let identity = identity(ProviderKind::GitHub);
    let filter = CiRunFilter::default();
    let fetched = adapter.ci_runs(&identity, &filter, 1, None).await.unwrap();
    let ConditionalFetch::Fresh { value, .. } = fetched else {
        panic!("expected a fresh page");
    };
    let paths: Vec<_> = value.runs.iter().map(|run| run.workflow_path.as_deref()).collect();
    assert_eq!(paths, [None, Some(".github/workflows/ci.yml")]);
}

#[tokio::test]
async fn forgejo_lists_runs_of_a_branch() {
    let runs = json!({"total_count":1,"workflow_runs":[{"id":9,"title":"change",
        "workflow_id":"ci.yml","index_in_repo":4,"prettyref":"main","commit_sha":HEAD,
        "status":"running","started":STARTED}]});
    let transport =
        ScriptedTransport::new(vec![response(repository("https://codeberg.org")), response(runs)]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let filter = CiRunFilter { branch: Some("main".into()), ..CiRunFilter::default() };
    let fetched =
        adapter.ci_runs(&identity(ProviderKind::Forgejo), &filter, 1, None).await.unwrap();
    let ConditionalFetch::Fresh { value, .. } = fetched else {
        panic!("expected a fresh page");
    };
    assert_eq!(value.runs.len(), 1);
    assert_eq!(value.runs[0].state, CiRunState::Running);
    assert_eq!(value.runs[0].finished_at, None);
    assert!(transport.path_and_query(1).contains("ref=refs%2Fheads%2Fmain"));
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn forgejo_jobs_take_their_times_from_the_task_list() {
    let transport = ScriptedTransport::new(vec![
        response(repository("https://codeberg.org")),
        response(json!({"id":5,"workflow_id":"ci.yml","status":"success","commit_sha":HEAD})),
        response(json!([{"id":9,"name":"unit","status":"success","task_id":77,
            "needs":["build"]}])),
        response(repository("https://codeberg.org")),
        response(json!({"total_count":1,"workflow_runs":[{"id":77,"status":"success",
            "run_started_at":STARTED,"updated_at":FINISHED}]})),
    ]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let snapshot =
        adapter.ci_run(&identity(ProviderKind::Forgejo), "5", None).await.unwrap().unwrap();
    let job = &snapshot.detail.jobs[0];
    assert_eq!(job.finished_at.zip(job.started_at).map(|(end, start)| end - start), Some(300));
    assert!(job.needs.is_empty());
    transport.assert_exhausted(5);
}

fn forgejo_run(started: &str) -> Value {
    json!({"id":5,"workflow_id":"ci.yml","status":"success","commit_sha":HEAD,"started":started})
}

#[tokio::test]
async fn forgejo_run_stays_readable_without_the_task_list() {
    let jobs = json!([{"id":9,"run_id":5,"attempt":1,"name":"unit","needs":null,
        "runs_on":["docker"],"task_id":77,"status":"success"}]);
    let transport = ScriptedTransport::new(vec![
        response(repository("https://codeberg.org")),
        response(forgejo_run(STARTED)),
        response(jobs),
        response(repository("https://codeberg.org")),
        status(StatusCode::NOT_FOUND),
    ]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let snapshot =
        adapter.ci_run(&identity(ProviderKind::Forgejo), "5", None).await.unwrap().unwrap();
    assert_eq!(snapshot.detail.jobs.len(), 1);
    assert_eq!(snapshot.detail.jobs[0].started_at, None);
    assert!(snapshot.detail.problem.is_some());
    assert_eq!(snapshot.jobs_validator, None);
    transport.assert_exhausted(5);
}

#[tokio::test]
async fn forgejo_zero_time_west_of_utc_means_not_started() {
    let transport = ScriptedTransport::new(vec![
        response(repository("https://codeberg.org")),
        response(forgejo_run("1969-12-31T19:00:00-05:00")),
        response(json!([])),
    ]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let snapshot =
        adapter.ci_run(&identity(ProviderKind::Forgejo), "5", None).await.unwrap().unwrap();
    assert_eq!(snapshot.detail.run.started_at, None);
    transport.assert_exhausted(3);
}

#[tokio::test]
async fn forgejo_without_a_single_job_route_has_no_steps() {
    let transport = ScriptedTransport::new(vec![
        response(repository("https://codeberg.org")),
        status(StatusCode::NOT_FOUND),
    ]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let steps = adapter.ci_job_steps(&identity(ProviderKind::Forgejo), "9").await.unwrap();
    assert!(steps.is_empty());
    transport.assert_exhausted(2);
}

#[tokio::test]
async fn gitlab_run_stays_readable_without_trigger_jobs_and_graph() {
    let transport = ScriptedTransport::new(vec![
        response(pipeline()),
        response(jobs(2)),
        status(StatusCode::FORBIDDEN),
        status(StatusCode::NOT_FOUND),
    ]);
    let adapter = GitlabAdapter::new(connected(ProviderKind::GitLab, &transport)).unwrap();
    let snapshot =
        adapter.ci_run(&identity(ProviderKind::GitLab), "7", None).await.unwrap().unwrap();
    assert_eq!(snapshot.detail.jobs.len(), 2);
    assert!(snapshot.detail.problem.is_some());
    assert_eq!(snapshot.jobs_validator, None);
    transport.assert_exhausted(4);
}

#[tokio::test]
async fn forgejo_rerun_of_failed_checks_reruns_the_failed_runs_of_the_head() {
    let listed = || response(repository("https://codeberg.org"));
    let branch = |name: &str| json!({"repo": {"id": 42, "full_name": "group/project"}, "ref": name, "sha": HEAD});
    let pull = json!({"id": 900, "number": 7, "title": "Review", "body": "", "state": "open",
        "user": {"login": "author"}, "head": branch("topic"), "base": branch("main"),
        "html_url": "https://codeberg.org/group/project/pulls/7",
        "created_at": STARTED, "updated_at": STARTED});
    let run = |id: u64| {
        json!({"id":id,"workflow_id":"ci.yml","commit_sha":HEAD,"status":"failure",
            "started":STARTED,"stopped":FINISHED})
    };
    let runs = json!({"total_count":2,"workflow_runs":[run(9), run(10)]});
    let transport = ScriptedTransport::new(vec![
        listed(),
        response(pull),
        listed(),
        listed(),
        response(runs),
        listed(),
        response(json!({})),
        listed(),
        status(StatusCode::FORBIDDEN),
    ]);
    let adapter = ForgejoAdapter::new(connected(ProviderKind::Forgejo, &transport)).unwrap();
    let action = shared_types::provider::ProviderPullRequestAction::RerunFailedChecks;
    let outcome = adapter
        .pull_request_action(&identity(ProviderKind::Forgejo), 7, HEAD, &action)
        .await
        .unwrap();
    let providers::contract::dto::WriteOutcome::Uncertain { detail } = outcome else {
        panic!("a half restarted set of runs is not confirmed");
    };
    assert!(detail.contains("1 of 2"), "{detail}");
    assert!(transport.path_and_query(4).contains("status=failure"));
    assert!(transport.path_and_query(6).contains("/actions/runs/9/rerun?"));
    transport.assert_exhausted(9);
}
