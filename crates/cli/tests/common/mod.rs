#![allow(dead_code)]
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

pub const INTERNAL_EXIT: i32 = gitvane_cli::reply::EXIT_INTERNAL as i32;
pub const REFUSED_EXIT: i32 = gitvane_cli::reply::EXIT_REFUSED as i32;
pub const AUTHOR: &str = "CLI fixture";
pub const EMAIL: &str = "cli@example.invalid";
pub const TRACKED: &str = "tracked.txt";
pub const NESTED: &str = "dir/inner.txt";
const ISOLATED_DATA_DIR: &str = "gitvane-data";
const GITVANE_DATA_DIR: &str = "GITVANE_DATA_DIR";

#[cfg(unix)]
const GUI_OWNER_LOCK_SUFFIX: &str = "-gui.lock";

#[cfg(unix)]
pub fn gui_owner_lock_is_free(data_dir: &Path) -> bool {
    let lock_path =
        store::sidecar_path(&store::durable_engine_path(data_dir), GUI_OWNER_LOCK_SUFFIX);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .expect("GUI owner lock file");
    match rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::Unlock)
                .expect("release GUI owner probe");
            true
        }
        Err(rustix::io::Errno::WOULDBLOCK) => false,
        Err(error) => panic!("GUI owner probe failed: {error}"),
    }
}

pub fn close_gui_owner(sql: &store::SqlStore, data_dir: &Path) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(close_gui_owner_async(sql, data_dir));
}

pub async fn close_gui_owner_async(sql: &store::SqlStore, data_dir: &Path) {
    #[cfg(unix)]
    assert!(!gui_owner_lock_is_free(data_dir));
    sql.close().await.expect("close GUI owner");
    #[cfg(unix)]
    assert!(gui_owner_lock_is_free(data_dir));
    #[cfg(not(unix))]
    let _ = data_dir;
}

pub struct Fixture {
    pub temp: tempfile::TempDir,
    pub path: PathBuf,
    pub repo: git2::Repository,
    pub head: git2::Oid,
}

pub fn repository() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("repository");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join(TRACKED), "one\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let head = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    drop(tree);
    Fixture { temp, path, repo, head }
}

pub fn commit_file(fixture: &Fixture, relative: &str, content: impl AsRef<[u8]>) {
    let full = fixture.path.join(relative);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(&full, content).unwrap();
    let mut index = fixture.repo.index().unwrap();
    index.add_path(Path::new(relative)).unwrap();
    index.write().unwrap();
    let tree = fixture.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "add file", &tree, &[&parent])
        .unwrap();
}

pub fn commit_on(
    repo: &git2::Repository,
    reference: &str,
    parents: &[git2::Oid],
    message: &str,
) -> git2::Oid {
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let parents: Vec<_> = parents.iter().map(|parent| repo.find_commit(*parent).unwrap()).collect();
    let parent_refs: Vec<_> = parents.iter().collect();
    repo.commit(
        Some(reference),
        &signature,
        &signature,
        message,
        &parents[0].tree().unwrap(),
        &parent_refs,
    )
    .unwrap()
}

fn paths_of(items: &Value) -> Vec<String> {
    items.as_array().unwrap().iter().map(|item| item["path"].as_str().unwrap().to_owned()).collect()
}

pub fn paths(reply: &Value) -> Vec<String> {
    paths_of(&reply["result"]["data"])
}

pub fn matched(reply: &Value) -> Vec<String> {
    paths_of(&reply["result"]["data"]["matches"])
}

pub fn create_contained_branch(fixture: &Fixture, name: &str) {
    let parent = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now(AUTHOR, EMAIL).unwrap();
    let branch_tip = fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "branch work", &tree, &[&parent])
        .unwrap();
    let branch_commit = fixture.repo.find_commit(branch_tip).unwrap();
    fixture.repo.branch(name, &branch_commit, false).unwrap();
    fixture
        .repo
        .commit(Some("HEAD"), &signature, &signature, "base followup", &tree, &[&branch_commit])
        .unwrap();
}

pub fn two_hunk_repository() -> (Fixture, usize) {
    let fixture = repository();
    let base = (0..30).map(|line| format!("line {line}\n")).collect::<String>();
    commit_file(&fixture, TRACKED, &base);
    let modified = base.replace("line 2\n", "changed 2\n").replace("line 25\n", "changed 25\n");
    std::fs::write(fixture.path.join(TRACKED), &modified).unwrap();
    let changed_lines =
        base.lines().zip(modified.lines()).filter(|(before, after)| before != after).count();
    assert!(changed_lines > 0);
    (fixture, changed_lines)
}

pub fn gv<I, S>(arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_gv")).args(arguments).output().unwrap()
}

pub fn isolated_data_dir(repository: &Path) -> PathBuf {
    repository.parent().unwrap().join(ISOLATED_DATA_DIR)
}

pub fn gv_in<I, S>(repository: &Path, arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    gv_command(repository, arguments).output().unwrap()
}

pub fn gv_in_isolated<I, S>(repository: &Path, arguments: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = gv_command(repository, arguments);
    command.env(GITVANE_DATA_DIR, isolated_data_dir(repository));
    command.output().unwrap()
}

fn gv_command<I, S>(repository: &Path, arguments: I) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository).args(arguments);
    command
}

pub fn json_in<I, S>(repository: &Path, arguments: I) -> (i32, Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    json_output(repository, arguments, None)
}

pub fn json_in_isolated<I, S>(repository: &Path, arguments: I) -> (i32, Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    json_output(repository, arguments, Some(isolated_data_dir(repository)))
}

fn json_output<I, S>(repository: &Path, arguments: I, data_dir: Option<PathBuf>) -> (i32, Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arguments: Vec<OsString> =
        arguments.into_iter().map(|argument| argument.as_ref().to_os_string()).collect();
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.arg("--repo").arg(repository).arg("--json").args(&arguments);
    if let Some(data_dir) = data_dir {
        command.env(GITVANE_DATA_DIR, data_dir);
    }
    let output = command.output().unwrap();
    let diff = arguments
        .first()
        .is_some_and(|argument| matches!(argument.to_str(), Some("diff" | "show" | "stash")));
    // see NGG-1925
    assert_json_stderr(&output.stderr, diff);
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

pub fn json_in_with_git_location<I, S>(
    repository: &Path,
    other: &Path,
    arguments: I,
) -> (i32, Value)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .env("GIT_DIR", other.join(".git"))
        .env("GIT_WORK_TREE", other)
        .env("GIT_INDEX_FILE", other.join(".git/index"))
        .output()
        .unwrap();
    assert_json_stderr(&output.stderr, false);
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn assert_json_stderr(stderr: &[u8], diff: bool) {
    if !diff {
        assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(stderr));
        return;
    }
    let text = std::str::from_utf8(stderr).expect("UTF-8 stderr");
    for line in text.lines() {
        let progress = line.strip_prefix("Diff progress: ").expect("unexpected JSON stderr");
        let (completed, total) = progress.split_once('/').expect("diff progress fraction");
        let completed: u32 = completed.parse().expect("completed diff units");
        let total: u32 = total.parse().expect("total diff units");
        assert!(completed <= total, "{line}");
    }
}

#[cfg(unix)]
pub fn install_noisy_failing_hook(repo: &git2::Repository, name: &str) {
    let hooks = repo.workdir().unwrap().join("test-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join(name);
    std::fs::write(
        &hook,
        "#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 5000 ]; do printf x >&2; i=$((i+1)); done\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.config().unwrap().set_str("core.hooksPath", hooks.to_str().unwrap()).unwrap();
}

pub fn assert_success(reply: &Value, command: &str, operation: &str) {
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], command);
    assert_eq!(reply["result"]["operation"], operation);
}

pub fn assert_failure(reply: &Value, code: &str, class: &str) {
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["code"], code);
    assert_eq!(reply["class"], class);
    assert!(!reply["message"].as_str().unwrap().is_empty());
    assert!(reply.get("result").is_none());
}

pub struct Held {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    pub reply: Value,
}

fn read_reply(stdout: &mut BufReader<ChildStdout>) -> Value {
    let mut line = String::new();
    stdout
        .read_line(&mut line)
        .unwrap_or_else(|error| panic!("read gv lease take stdout: {error}"));
    serde_json::from_str(line.trim_end())
        .unwrap_or_else(|error| panic!("parse gv lease take stdout {line:?}: {error}"))
}

pub fn spawn_take(repository: &Path, owner: &str, task: &str) -> Held {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(["lease", "take", "--owner", owner, "--task", task])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("spawn gv lease take: {error}"));
    let stdin = child.stdin.take().unwrap_or_else(|| panic!("gv lease take: no stdin"));
    let mut stdout =
        BufReader::new(child.stdout.take().unwrap_or_else(|| panic!("gv lease take: no stdout")));
    let reply = read_reply(&mut stdout);
    Held { child, stdin, stdout, reply }
}

pub fn close_and_wait(held: Held) -> Value {
    let Held { mut child, stdin, mut stdout, .. } = held;
    drop(stdin);
    let released = read_reply(&mut stdout);
    let mut trailing = String::new();
    let trailing_bytes = stdout
        .read_line(&mut trailing)
        .unwrap_or_else(|error| panic!("read gv lease take trailing stdout: {error}"));
    assert_eq!(trailing_bytes, 0, "unexpected trailing stdout {trailing:?}");
    let status = child.wait().unwrap_or_else(|error| panic!("wait gv lease take: {error}"));
    assert!(status.success(), "{status:?}");
    released
}

pub fn write_stdin(held: &mut Held, bytes: &[u8]) {
    held.stdin.write_all(bytes).unwrap();
    held.stdin.flush().unwrap();
}

pub fn close_broken_and_wait(held: Held) -> Value {
    let Held { mut child, stdin, mut stdout, .. } = held;
    drop(stdin);
    let failed = read_reply(&mut stdout);
    let status = child.wait().unwrap_or_else(|error| panic!("wait broken gv lease take: {error}"));
    assert!(!status.success(), "{status:?}");
    failed
}

pub const GITHUB_HOST: &str = "github.com";
pub const GITHUB_ORIGIN: &str = "https://github.com:443";

pub fn github_cache_registration(
    remote_account_id: &str,
    remote_repository_id: &str,
    full_path: &str,
) -> store::PullRequestCacheRegistration {
    store::PullRequestCacheRegistration {
        provider_kind: store::StoredProviderKind::GitHub,
        deployment: store::StoredDeployment::Cloud,
        host: store::ProviderHost::parse(GITHUB_HOST).expect("provider host"),
        origin: GITHUB_ORIGIN.to_owned(),
        remote_account_id: remote_account_id.to_owned(),
        credential_reference: store::CredentialReference::parse(&format!(
            "keychain:{GITHUB_HOST}/{remote_account_id}"
        ))
        .expect("credential reference"),
        login: Some(remote_account_id.to_owned()),
        remote_repository_id: remote_repository_id.to_owned(),
        display_name: full_path.to_owned(),
        full_path: full_path.to_owned(),
    }
}

pub fn pull_request_observation(
    number: i32,
    state: store::PullRequestState,
    head: char,
    facts: store::PullRequestFacts,
) -> store::PullRequestObservation {
    store::PullRequestObservation {
        remote_pull_request_id: number.to_string(),
        number,
        title: format!("Pull request {number}"),
        state,
        head_oid: store::CommitOid::parse(&String::from(head).repeat(40)).expect("head oid"),
        base_oid: None,
        author: None,
        labels: None,
        review_decision: None,
        provider_updated_at: None,
        reviewers: None,
        facts,
        display: Default::default(),
    }
}

pub async fn ingest_pull_requests(
    sql: &store::SqlStore,
    registered: &store::RegisteredPullRequestCache,
    items: Vec<store::PullRequestObservation>,
    started_at: i64,
) {
    let scope = store::PullRequestSyncScope {
        provider_account_id: registered.account.id.clone(),
        provider_repository_id: registered.repository.id.clone(),
    };
    let refresh = sql
        .begin_pull_request_refresh(scope.clone(), started_at)
        .await
        .expect("pull request refresh");
    sql.ingest_pull_request_page(store::PullRequestPage {
        scope,
        generation: refresh.generation,
        expected_revision: refresh.revision,
        items,
        next_cursor: None,
        observed_at: started_at + 1,
    })
    .await
    .expect("pull request page");
}
