use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use git2::{ObjectType, Oid, Repository, Signature, Time};
use tempfile::TempDir;

use super::*;

const BASE_REF: &str = "refs/heads/base";
const HEAD_REF: &str = "refs/heads/head";
const FILE_NAME: &str = "fixture.txt";
const FILE_MODE: i32 = 0o100644;
const ID: &str = "review-1";
const TITLE: &str = "Review one";
const WAIT: Duration = Duration::from_secs(10);

struct Fixture {
    _directory: TempDir,
    repository: Repository,
    path: PathBuf,
    base: Oid,
    head: Oid,
}

fn signature() -> Signature<'static> {
    Signature::new("Fixture", "fixture@example.test", &Time::new(1, 0)).unwrap()
}

fn commit(repository: &Repository, reference: &str, parents: &[Oid], content: &str) -> Oid {
    let blob = repository.blob(content.as_bytes()).unwrap();
    let mut builder = repository.treebuilder(None).unwrap();
    builder.insert(FILE_NAME, blob, FILE_MODE).unwrap();
    let tree = repository.find_tree(builder.write().unwrap()).unwrap();
    let parents =
        parents.iter().map(|oid| repository.find_commit(*oid).unwrap()).collect::<Vec<_>>();
    let parents = parents.iter().collect::<Vec<_>>();
    let signature = signature();
    repository.commit(Some(reference), &signature, &signature, content, &tree, &parents).unwrap()
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("repository");
    let repository = Repository::init(&path).unwrap();
    let root = commit(&repository, "refs/heads/root", &[], "root\n");
    let base = commit(&repository, BASE_REF, &[root], "base\n");
    let head = commit(&repository, HEAD_REF, &[base], "head\n");
    repository.set_head(HEAD_REF).unwrap();
    Fixture { _directory: directory, repository, path, base, head }
}

fn create(fixture: &Fixture) -> LocalPullRequest {
    let request = CreateLocalPullRequestRequest {
        id: LocalPullRequestId::parse(ID).unwrap(),
        title: TITLE.to_string(),
        base: fixture.base.to_string(),
        head: fixture.head.to_string(),
    };
    match create_local_pull_request(
        fixture.path.to_str().unwrap(),
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap()
    {
        CreateLocalPullRequestOutcome::Created(record) => record,
        other => panic!("unexpected create outcome: {other:?}"),
    }
}

fn candidate_oid(base: Oid, head: Oid, expected: &str) -> Oid {
    let manifest = format!(
        "{{\"schema_version\":2,\"id\":\"{ID}\",\"title\":\"{TITLE}\",\"state\":\"open\",\"base_oid\":\"{base}\",\"head_oid\":\"{head}\",\"revision\":1,\"threads\":[]}}"
    );
    let blob = Oid::hash_object(ObjectType::Blob, manifest.as_bytes()).unwrap();
    let mut tree = b"100644 manifest.json\0".to_vec();
    tree.extend_from_slice(blob.as_bytes());
    let tree = Oid::hash_object(ObjectType::Tree, &tree).unwrap();
    let commit = format!(
        "tree {tree}\nparent {expected}\nparent {base}\nparent {head}\nauthor {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\ncommitter {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\n\n{METADATA_MESSAGE}"
    );
    Oid::hash_object(ObjectType::Commit, commit.as_bytes()).unwrap()
}

fn wait_for(paths: &[&Path]) {
    let deadline = Instant::now() + WAIT;
    while !paths.iter().all(|path| path.exists()) {
        assert!(Instant::now() < deadline, "CAS rendezvous timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn wait_for_go(ready: &Path, go: &Path) {
    fs::write(ready, b"ready").unwrap();
    wait_for(&[go]);
}

fn wait_for_child(mut child: std::process::Child) -> std::process::Output {
    let deadline = Instant::now() + WAIT;
    loop {
        match child.try_wait().unwrap() {
            Some(_) => return child.wait_with_output().unwrap(),
            None if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            None => {
                let _ = child.kill();
                let output = child.wait_with_output().unwrap();
                panic!(
                    "child exit timed out\nstdout:\n{}\nstderr:\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr),
                );
            }
        }
    }
}

fn worker(path: &str, expected: String, head: String, ready: PathBuf, go: PathBuf) -> String {
    let request = AdvanceLocalPullRequestHeadRequest {
        id: LocalPullRequestId::parse(ID).unwrap(),
        expected_revision_oid: expected,
        head: head.clone(),
    };
    match advance_local_pull_request_head_with_rendezvous(
        path,
        &request,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || {
            wait_for_go(&ready, &go);
            Ok(())
        },
    )
    .unwrap()
    {
        AdvanceLocalPullRequestHeadOutcome::Advanced(_) => format!("advanced:{head}"),
        AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Changed {
            ..
        }) => "changed".to_string(),
        AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Busy) => {
            "busy".to_string()
        }
        other => panic!("unexpected advance outcome: {other:?}"),
    }
}

fn spawn_worker(
    path: &str,
    expected: &str,
    head: Oid,
    ready: &Path,
    go: &Path,
    result: &Path,
) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "local_pull_request::local_pull_request_tests::local_pr_advance_worker",
            "--nocapture",
        ])
        .env("NGG_LOCAL_PR_TEST_REPO", path)
        .env("NGG_LOCAL_PR_TEST_EXPECTED", expected)
        .env("NGG_LOCAL_PR_TEST_HEAD", head.to_string())
        .env("NGG_LOCAL_PR_TEST_READY", ready)
        .env("NGG_LOCAL_PR_TEST_GO", go)
        .env("NGG_LOCAL_PR_TEST_RESULT", result)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn expire_and_prune(path: &Path) {
    for args in [
        vec!["reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all"],
        vec!["-c", "gc.cruftPacks=false", "prune", "--expire=now"],
    ] {
        let output = Command::new("git")
            .args(args)
            .current_dir(path)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn local_pr_advance_worker() {
    let Ok(path) = std::env::var("NGG_LOCAL_PR_TEST_REPO") else {
        return;
    };
    let result = worker(
        &path,
        std::env::var("NGG_LOCAL_PR_TEST_EXPECTED").unwrap(),
        std::env::var("NGG_LOCAL_PR_TEST_HEAD").unwrap(),
        PathBuf::from(std::env::var("NGG_LOCAL_PR_TEST_READY").unwrap()),
        PathBuf::from(std::env::var("NGG_LOCAL_PR_TEST_GO").unwrap()),
    );
    fs::write(std::env::var("NGG_LOCAL_PR_TEST_RESULT").unwrap(), result).unwrap();
}

#[test]
fn concurrent_process_head_advances_have_exactly_one_winner() {
    let fixture = fixture();
    let initial = create(&fixture);
    let head_a = commit(&fixture.repository, "refs/heads/a", &[fixture.head], "a\n");
    let head_b = commit(&fixture.repository, "refs/heads/b", &[fixture.head], "b\n");
    let rendezvous = tempfile::tempdir().unwrap();
    let ready_a = rendezvous.path().join("ready-a");
    let ready_b = rendezvous.path().join("ready-b");
    let go = rendezvous.path().join("go");
    let result_a = rendezvous.path().join("result-a");
    let result_b = rendezvous.path().join("result-b");
    let candidate_a = candidate_oid(fixture.base, head_a, &initial.revision_oid);
    let candidate_b = candidate_oid(fixture.base, head_b, &initial.revision_oid);
    assert!(!fixture.repository.odb().unwrap().exists(candidate_a));
    assert!(!fixture.repository.odb().unwrap().exists(candidate_b));
    let child_a = spawn_worker(
        fixture.path.to_str().unwrap(),
        &initial.revision_oid,
        head_a,
        &ready_a,
        &go,
        &result_a,
    );
    let child_b = spawn_worker(
        fixture.path.to_str().unwrap(),
        &initial.revision_oid,
        head_b,
        &ready_b,
        &go,
        &result_b,
    );
    wait_for(&[&ready_a, &ready_b]);
    assert!(fixture.repository.odb().unwrap().exists(candidate_a));
    assert!(fixture.repository.odb().unwrap().exists(candidate_b));
    fs::write(&go, b"go").unwrap();
    let output_a = wait_for_child(child_a);
    let output_b = wait_for_child(child_b);
    assert!(
        output_a.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output_a.stdout),
        String::from_utf8_lossy(&output_a.stderr),
    );
    assert!(
        output_b.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output_b.stdout),
        String::from_utf8_lossy(&output_b.stderr),
    );
    let outcomes = [fs::read_to_string(result_a).unwrap(), fs::read_to_string(result_b).unwrap()];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.starts_with("advanced:")).count(), 1);
    assert_eq!(
        outcomes.iter().filter(|outcome| *outcome == "changed" || *outcome == "busy").count(),
        1
    );
    let (winner, winner_head, loser) = if outcomes[0].starts_with("advanced:") {
        (candidate_a, head_a, candidate_b)
    } else {
        (candidate_b, head_b, candidate_a)
    };
    assert_eq!(
        fixture
            .repository
            .refname_to_id(&ref_name(&LocalPullRequestId::parse(ID).unwrap()))
            .unwrap(),
        winner
    );
    let record = match open_local_pull_request(
        fixture.path.to_str().unwrap(),
        &LocalPullRequestId::parse(ID).unwrap(),
    )
    .unwrap()
    {
        OpenLocalPullRequestOutcome::Found(record) => record,
        other => panic!("unexpected final open outcome: {other:?}"),
    };
    assert_eq!(record.revision, 1);
    assert_eq!(record.revision_oid, winner.to_string());
    assert_eq!(record.head_oid, winner_head.to_string());
    let metadata = fixture.repository.find_commit(winner).unwrap();
    let tree = metadata.tree().unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(tree.get_name(MANIFEST_NAME).unwrap().filemode(), MANIFEST_MODE);
    let stale = AdvanceLocalPullRequestHeadRequest {
        id: LocalPullRequestId::parse(ID).unwrap(),
        expected_revision_oid: initial.revision_oid.clone(),
        head: winner_head.to_string(),
    };
    assert_eq!(
        advance_local_pull_request_head(
            fixture.path.to_str().unwrap(),
            &stale,
            git_engine::GitEnvironmentPolicy::ScrubInherited
        )
        .unwrap(),
        AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Changed {
            expected_revision_oid: initial.revision_oid,
            observed_revision_oid: Some(winner.to_string()),
        })
    );
    assert!(fixture.repository.odb().unwrap().exists(loser));
    fixture.repository.find_reference("refs/heads/a").unwrap().delete().unwrap();
    fixture.repository.find_reference("refs/heads/b").unwrap().delete().unwrap();
    expire_and_prune(&fixture.path);
    assert!(!fixture.repository.odb().unwrap().exists(loser));
}
