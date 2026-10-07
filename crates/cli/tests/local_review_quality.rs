use crate::common;

use serde_json::{Value, json};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};
use workspace_runtime::local_agent_review::LocalReviewer;

const REVIEW_ID: &str = "quality";
const THREAD_ID: &str = "quality-thread";
const COMMENT_ID: &str = "quality-comment";
const CHECK_NAME: &str = "fixture-check";
const SECOND_CONTENT: &str = "two\n";
const THIRD_CONTENT: &str = "three\n";
const FAKE_REVIEW: &str = r#"{"dependencyAudit":"No manifest changed.","apiAudit":"Changed tracked line.","suggestions":[{"filePath":"tracked.txt","side":"new","line":1,"body":"Check this change.","replacement":null}]}"#;
const FIXTURE_ADVISORY: &str = "GHSA-quality-fixture";
const FIXTURE_DIGEST_BYTE: &str = "a";
const FIXTURE_SUMMARY: &str = "fixture advisory";

struct FakeReviewer;

impl LocalReviewer for FakeReviewer {
    fn review<'a>(
        &'a self,
        _request: shared_types::agent_runtime::AgentRunRequest,
    ) -> Pin<Box<dyn Future<Output = shared_errors::Result<Option<String>>> + Send + 'a>> {
        Box::pin(async { Ok(Some(FAKE_REVIEW.to_owned())) })
    }
}

fn command(repo: &Path, data: &Path, args: &[&str], json_output: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repo).env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data);
    if json_output {
        command.arg("--json");
    }
    command.args(args).output().expect("gv invocation")
}

fn json_command(repo: &Path, data: &Path, args: &[&str]) -> (i32, Value) {
    let output = command(repo, data, args, true);
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    (
        output.status.code().expect("exit status"),
        serde_json::from_slice(&output.stdout).expect("JSON response"),
    )
}

fn detached_commit(fixture: &common::Fixture, parent: git2::Oid, content: &str) -> git2::Oid {
    std::fs::write(fixture.path.join(common::TRACKED), content).expect("fixture file");
    let mut index = fixture.repo.index().expect("index");
    index.add_path(Path::new(common::TRACKED)).expect("stage fixture");
    index.write().expect("write index");
    let tree = fixture.repo.find_tree(index.write_tree().expect("tree oid")).expect("tree");
    let parent = fixture.repo.find_commit(parent).expect("parent");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    fixture
        .repo
        .commit(None, &signature, &signature, "quality change", &tree, &[&parent])
        .expect("detached commit")
}

fn request(value: Value) -> String {
    serde_json::to_string(&value).expect("request JSON")
}

fn install_fixture_corpus(data: &Path) {
    let now =
        i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis())
            .expect("timestamp");
    let mut corpus = store::advisory::AdvisoryStore::open(data).expect("fixture corpus");
    corpus
        .replace_ecosystem(
            shared_types::Ecosystem::CratesIo,
            &FIXTURE_DIGEST_BYTE.repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH),
            now,
            [Ok(store::advisory::AdvisoryPackage {
                name: "unicode-width".to_owned(),
                finding: shared_types::AdvisoryFinding {
                    identifier: shared_types::AdvisoryIdentifier {
                        primary: FIXTURE_ADVISORY.to_owned(),
                        aliases: Vec::new(),
                    },
                    affected_versions: Vec::new(),
                    affected_ranges: vec![shared_types::AdvisoryVersionRange {
                        kind: shared_types::AdvisoryRangeKind::Semver,
                        last_affected: None,
                        limit: None,
                        introduced: "0".to_owned(),
                        fixed: Some("0.3".to_owned()),
                    }],
                    fixed_versions: vec!["0.3".to_owned()],
                    severity: shared_types::AdvisorySeverity::Unavailable,
                    summary: FIXTURE_SUMMARY.to_owned(),
                    links: Vec::new(),
                    source_licence: "CC0-1.0".to_owned(),
                    withdrawn: false,
                },
            })],
            &[],
        )
        .expect("install fixture advisory");
    let mut state =
        store::advisory::StateConnection::open(&data.join(store::SQL_DATABASE_FILE_NAME))
            .expect("fixture state");
    corpus.update_pointer(&mut state, now).expect("publish fixture corpus");
}

#[tokio::test]
async fn local_review_quality_advances_diffs_resolves_checks_and_merges() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    let first = detached_commit(&fixture, fixture.head, SECOND_CONTENT);
    let second = detached_commit(&fixture, first, THIRD_CONTENT);
    let base = fixture.repo.find_object(fixture.head, None).expect("base object");
    fixture.repo.reset(&base, git2::ResetType::Hard, None).expect("clean target");
    let path = fixture.path.to_str().expect("UTF-8 repository");
    let first_text = first.to_string();
    let second_text = second.to_string();
    let base_text = fixture.head.to_string();
    let (code, created) = json_command(
        &fixture.path,
        &data,
        &[
            "review",
            "create",
            REVIEW_ID,
            "--title",
            "Quality",
            "--base",
            &base_text,
            "--head",
            &first_text,
        ],
    );
    assert_eq!(code, 0, "{created}");
    let revision = created["result"]["data"]["revisionOid"].as_str().expect("revision");

    let advance = request(json!({
        "repository_path": path,
        "id": REVIEW_ID,
        "expected_revision_oid": revision,
        "head": {"kind":"Commit", "data":{"oid":second_text}},
    }));
    let (code, advanced) =
        json_command(&fixture.path, &data, &["review", "local", "advance", "--request", &advance]);
    assert_eq!(code, 0, "{advanced}");
    common::assert_success(&advanced, "review.local.advance", "advance");
    assert_eq!(advanced["result"]["data"]["kind"], "Advanced");
    let revision = advanced["result"]["data"]["data"]["record"]["revision_oid"]
        .as_str()
        .expect("advanced revision");

    let diff =
        request(json!({"repository_path":path,"id":REVIEW_ID,"expected_revision_oid":revision}));
    let (code, diffed) =
        json_command(&fixture.path, &data, &["review", "local", "diff", "--request", &diff]);
    assert_eq!(code, 0, "{diffed}");
    common::assert_success(&diffed, "review.local.diff", "diff");
    assert_eq!(diffed["result"]["data"]["kind"], "Found");
    assert_eq!(
        diffed["result"]["data"]["data"]["diff"]["files"].as_array().expect("diff files").len(),
        1
    );
    let alias = fixture.path.join(".");
    let alias_diff = request(json!({
        "repository_path":alias.to_str().expect("alias path"),
        "id":REVIEW_ID,
        "expected_revision_oid":revision,
    }));
    let (code, alias_result) =
        json_command(&fixture.path, &data, &["review", "local", "diff", "--request", &alias_diff]);
    assert_eq!(code, 0, "{alias_result}");
    assert_eq!(alias_result["result"]["data"]["kind"], "Found");

    let (code, commented) = json_command(
        &fixture.path,
        &data,
        &[
            "review",
            "comment",
            REVIEW_ID,
            "--revision",
            revision,
            "--thread",
            THREAD_ID,
            "--comment-id",
            COMMENT_ID,
            "--file",
            common::TRACKED,
            "--line",
            "1",
            "--body",
            "Please check",
        ],
    );
    assert_eq!(code, 0, "{commented}");
    let revision = commented["result"]["data"]["revisionOid"].as_str().expect("thread revision");
    let resolve = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":revision,"threadId":THREAD_ID,"resolved":true}),
    );
    let (code, resolved) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "thread-resolve", "--request", &resolve],
    );
    assert_eq!(code, 0, "{resolved}");
    common::assert_success(&resolved, "review.local.thread-resolve", "threadResolve");
    assert_eq!(resolved["result"]["data"]["kind"], "updated");

    let checks =
        request(json!({"repository_path":path,"id":REVIEW_ID,"expected_head_oid":second_text}));
    let (code, run) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "run", "--request", &checks],
    );
    assert_eq!(code, 0, "{run}");
    common::assert_success(&run, "review.local.check.run", "checkRun");
    assert_eq!(run["result"]["data"]["kind"], "Refused");
    assert_eq!(run["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");
    let missing_resources = command(
        &fixture.path,
        &data,
        &[
            "review",
            "local",
            "check",
            "run",
            "--request",
            &checks,
            "--resource-dir",
            fixture.path.to_str().expect("resource path"),
        ],
        true,
    );
    assert!(missing_resources.status.success());
    let unavailable: Value = serde_json::from_slice(&missing_resources.stdout).expect("VM refusal");
    assert_eq!(unavailable["result"]["data"]["data"]["reason"]["kind"], "VmUnavailable");

    let latest = request(json!({"repository_path":path,"id":REVIEW_ID,"head_oid":second_text}));
    let (code, absent) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
    );
    assert_eq!(code, 0, "{absent}");
    assert!(absent["result"]["data"].is_null());

    let sql = store::open_peer_sql_store(&data).expect("shared SQL store");
    let common = fixture.repo.path().canonicalize().expect("common repository");
    let run = shared_types::LocalCheckRun {
        head_oid: shared_types::LocalCommitOid::new(second_text.clone()),
        started_at: 1,
        finished_at: 2,
        checks: vec![shared_types::LocalCheckResult {
            name: CHECK_NAME.to_owned(),
            status: shared_types::LocalCheckStatus::Passed,
            output_excerpt: String::new(),
        }],
        verdict: shared_types::LocalCheckVerdict::Green,
    };
    sql.record_local_check_run(
        shared_types::LocalRepositoryIdentity::new(common.to_str().expect("common UTF-8")),
        shared_types::LocalPullRequestId::new(REVIEW_ID),
        run,
    )
    .await
    .expect("record green check");
    let (code, latest_run) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
    );
    assert_eq!(code, 0, "{latest_run}");
    assert_eq!(latest_run["result"]["data"]["verdict"]["kind"], "Green");

    let capability =
        json_command(&fixture.path, &data, &["review", "local", "agent", "capability"]);
    assert_eq!(capability.0, 0, "{}", capability.1);
    common::assert_success(&capability.1, "review.local.agent.capability", "agentCapability");
    let start = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":resolved["result"]["data"]["result"]["revisionOid"]}),
    );
    let (code, started) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "start", "--request", &start],
    );
    assert_eq!(code, 0, "{started}");
    assert_eq!(started["result"]["data"]["kind"], "unavailable");
    let review = workspace_runtime::local_agent_review::start_local_agent_review(
        &FakeReviewer,
        &sql,
        shared_types::local_agent_review::StartLocalAgentReviewRequest {
            repository_path: path.to_owned(),
            local_pull_request_id: shared_types::LocalPullRequestId::new(REVIEW_ID),
            expected_revision_oid: shared_types::LocalPullRequestRevisionOid::new(
                resolved["result"]["data"]["result"]["revisionOid"]
                    .as_str()
                    .expect("resolved revision"),
            ),
        },
    )
    .await
    .expect("fake review");
    let shared_types::local_agent_review::LocalAgentReviewOutcome::Available(report) = review
    else {
        panic!("fake reviewer must return a report")
    };
    assert_eq!(report.suggestions.len(), 1);
    let list = request(json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID}));
    let (code, listed) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "list", "--request", &list],
    );
    assert_eq!(code, 0, "{listed}");
    common::assert_success(&listed, "review.local.agent.list", "agentList");
    assert_eq!(listed["result"]["data"]["data"]["reports"].as_array().expect("reports").len(), 1);
    let settle = request(
        json!({"repositoryPath":path,"localPullRequestId":REVIEW_ID,"expectedRevisionOid":report.source_revision_oid.as_str(),"suggestionId":report.suggestions[0].id,"accept":false}),
    );
    let (code, settled) = json_command(
        &fixture.path,
        &data,
        &["review", "local", "agent", "settle", "--request", &settle],
    );
    assert_eq!(code, 0, "{settled}");
    common::assert_success(&settled, "review.local.agent.settle", "agentSettle");
    assert_eq!(settled["result"]["data"]["kind"], "rejected");

    let merge = request(json!({
        "repository_path":path,"id":REVIEW_ID,"strategy":"merge",
        "expected_head_oid":second_text,"expected_base_oid":base_text,
        "target_branch":fixture.repo.head().expect("HEAD").shorthand().expect("branch"),
        "squash_message":null,
    }));
    let (code, merged) =
        json_command(&fixture.path, &data, &["review", "local", "merge", "--request", &merge]);
    assert_eq!(code, 0, "{merged}");
    common::assert_success(&merged, "review.local.merge", "merge");
    assert_eq!(merged["result"]["data"]["kind"], "Merged");
    let human = command(
        &fixture.path,
        &data,
        &["review", "local", "check", "latest", "--request", &latest],
        false,
    );
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8_lossy(&human.stdout).contains(CHECK_NAME));
}

#[test]
fn dependency_analyze_compare_and_online_refusal_have_typed_json_and_human_reports() {
    let fixture = common::repository();
    let data = fixture.temp.path().join("data");
    std::fs::write(
        fixture.path.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.2'\n",
    )
    .expect("base manifest");
    let mut index = fixture.repo.index().expect("index");
    index.add_path(Path::new("Cargo.toml")).expect("base staged");
    index.write().expect("index written");
    let tree =
        fixture.repo.find_tree(index.write_tree().expect("base tree")).expect("base tree found");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let parent = fixture.repo.find_commit(fixture.head).expect("parent");
    let base = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "base manifest", &tree, &[&parent])
        .expect("base committed");
    std::fs::write(
        fixture.path.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[dependencies]\nunicode-width='0.3'\n",
    )
    .expect("head manifest");
    index.add_path(Path::new("Cargo.toml")).expect("head staged");
    index.write().expect("head index written");
    let head_tree =
        fixture.repo.find_tree(index.write_tree().expect("head tree")).expect("head tree found");
    let base_commit = fixture.repo.find_commit(base).expect("base commit");
    let head = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "head manifest", &head_tree, &[&base_commit])
        .expect("head committed");
    install_fixture_corpus(&data);
    let scope = request(
        json!({"selectionId":"quality","generation":1,"headRevision":head.to_string(),"baseRevision":base.to_string(),"ecosystems":["cratesIo"]}),
    );
    let (code, analyzed) =
        json_command(&fixture.path, &data, &["dependency", "analyze", "--scope", &scope]);
    assert_eq!(code, 0, "{analyzed}");
    common::assert_success(&analyzed, "dependency.analyze", "analyze");
    assert_eq!(analyzed["result"]["data"]["insights"].as_array().expect("insights").len(), 1);
    assert_eq!(
        analyzed["result"]["data"]["provenance"][0]["provenance"]["bundleRevisionSha256"],
        FIXTURE_DIGEST_BYTE.repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)
    );
    let selector = request(json!({
        "identity": analyzed["result"]["data"]["insights"][0]["identity"],
        "version": null,
    }));
    let (code, insight) = json_command(
        &fixture.path,
        &data,
        &["dependency", "insight", "--scope", &scope, "--selector", &selector],
    );
    assert_eq!(code, 0, "{insight}");
    common::assert_success(&insight, "dependency.insight", "insight");
    assert_eq!(insight["result"]["data"]["identity"]["name"], "unicode-width");
    let (code, compared) =
        json_command(&fixture.path, &data, &["dependency", "compare", "--scope", &scope]);
    assert_eq!(code, 0, "{compared}");
    common::assert_success(&compared, "dependency.compare", "compare");
    assert_eq!(compared["result"]["data"]["fixed"].as_array().expect("fixed advisories").len(), 1);
    let (code, refused) = json_command(
        &fixture.path,
        &data,
        &["dependency", "corpus", "scan", "--scope", &scope, "--visible", "[]"],
    );
    assert_ne!(code, 0, "{refused}");
    assert!(refused.to_string().contains("online_scan_disabled"), "{refused}");
    let (code, status) = json_command(&fixture.path, &data, &["dependency", "corpus", "status"]);
    assert_eq!(code, 0, "{status}");
    common::assert_success(&status, "dependency.corpus.status", "status");
    let (code, scheduled) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "scheduled"]);
    assert_eq!(code, 0, "{scheduled}");
    assert_eq!(scheduled["result"]["data"]["kind"], "unavailable");
    let sync = request(
        json!({"ecosystems":["cratesIo"],"budget_bytes":shared_types::DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,"force":false}),
    );
    let (code, denied) =
        json_command(&fixture.path, &data, &["dependency", "corpus", "sync", "--request", &sync]);
    assert_ne!(code, 0, "{denied}");
    assert!(denied.to_string().contains("network"), "{denied}");
    let human = command(&fixture.path, &data, &["dependency", "analyze", "--scope", &scope], false);
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(String::from_utf8_lossy(&human.stdout).contains("unicode-width"));
}
