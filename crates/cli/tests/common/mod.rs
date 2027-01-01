#![allow(dead_code)]
use serde_json::Value;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

#[cfg(unix)]
pub mod scripted_remote;

pub fn cli_settings_keys() -> impl Iterator<Item = String> {
    use shared_types::settings_id::SettingId;
    use shared_types::settings_schema::{SETTING_DESCRIPTORS, SettingScope};

    SETTING_DESCRIPTORS
        .iter()
        .filter(|descriptor| {
            !matches!(descriptor.id, SettingId::FeedbackIdentified | SettingId::KeyboardBindings)
        })
        .map(|descriptor| {
            let scope = match descriptor.scope {
                SettingScope::Repository => "repository",
                SettingScope::Global => "app",
            };
            format!("{scope}.{}", descriptor.id.key())
        })
        .chain(
            [
                "keyboard.repo-fetch",
                "keyboard.resetAll",
                "signing.format",
                "signing.key",
                "signing.commitSign",
                "signing.tagSign",
                "signing.gpgProgram",
                "signing.sshProgram",
                "agents.runs",
            ]
            .into_iter()
            .map(str::to_owned),
        )
}

pub const INTERNAL_EXIT: i32 = gitvane_cli::reply::EXIT_INTERNAL as i32;
pub const REFUSED_EXIT: i32 = gitvane_cli::reply::EXIT_REFUSED as i32;
pub const AUTHOR: &str = "CLI fixture";
pub const EMAIL: &str = "cli@example.invalid";
pub const TRACKED: &str = "tracked.txt";
pub const NESTED: &str = "dir/inner.txt";
const ISOLATED_DATA_DIR: &str = "gitvane-data";
pub const GITVANE_DATA_DIR: &str = "GITVANE_DATA_DIR";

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
    let head = commit_path(&repo, TRACKED, "one\n", "fixture");
    Fixture { temp, path, repo, head }
}

pub fn signature() -> git2::Signature<'static> {
    test_support::signature(AUTHOR, EMAIL)
}

pub fn commit_path(
    repo: &git2::Repository,
    relative: &str,
    content: impl AsRef<[u8]>,
    message: &str,
) -> git2::Oid {
    test_support::commit_path(repo, relative, content, message, &signature())
}

pub fn configure_identity(repo: &git2::Repository) {
    test_support::configure_identity(repo, AUTHOR, EMAIL);
}

pub fn configure_committer(repo: &git2::Repository) {
    configure_identity(repo);
    repo.config().unwrap().set_bool("commit.gpgsign", false).unwrap();
}

pub fn configure_noninteractive(repo: &git2::Repository) {
    configure_committer(repo);
    repo.config().unwrap().set_str("core.editor", "true").unwrap();
}

pub fn commit_file(fixture: &Fixture, relative: &str, content: impl AsRef<[u8]>) {
    commit_path(&fixture.repo, relative, content, "add file");
}

pub fn commit_index(repo: &git2::Repository, message: &str) -> git2::Oid {
    let parents = [repo.head().unwrap().target().unwrap()];
    test_support::commit_staged_to(repo, Some("HEAD"), &parents, message, &signature())
}

pub fn create_topic_branch(fixture: &Fixture, content: &str) -> git2::Oid {
    test_support::write_and_stage(&fixture.repo, TRACKED, content);
    let (repo, head) = (&fixture.repo, [fixture.head]);
    let topic = test_support::commit_staged_to(repo, None, &head, "topic", &signature());
    repo.branch("topic", &repo.find_commit(topic).unwrap(), false).unwrap();
    let head_commit = repo.find_object(fixture.head, None).unwrap();
    repo.reset(&head_commit, git2::ResetType::Hard, None).unwrap();
    topic
}

#[cfg(unix)]
pub fn serve_private<H>(
    server: std::sync::Arc<providers_remote::RemoteServer<H>>,
    socket: impl AsRef<Path>,
) -> tokio::task::JoinHandle<()>
where
    H: providers_remote::ReadHandler<
            Operation = workspace_runtime::repository_operation::RepositoryOperation,
            Output = workspace_runtime::repository_operation::RepositoryResult,
        >,
{
    let listener = tokio::net::UnixListener::bind(socket).unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = std::sync::Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    })
}

pub fn commit_on(
    repo: &git2::Repository,
    reference: &str,
    parents: &[git2::Oid],
    message: &str,
) -> git2::Oid {
    let signature = signature();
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
    let signature = signature();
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

fn data_command(data_dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
    command.env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir);
    command
}

pub fn json_command(data_dir: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = data_command(data_dir).arg("--json").args(arguments).output().unwrap();
    json_reply(&output)
}

pub fn json_data(data_dir: &Path, repository: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = data_command(data_dir)
        .args(arguments)
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .output()
        .unwrap();
    json_reply(&output)
}

fn json_reply(output: &Output) -> (i32, Value) {
    assert_json_stderr(&output.stderr);
    (
        output.status.code().expect("gv exit code"),
        serde_json::from_slice(&output.stdout).expect("gv JSON reply"),
    )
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

pub fn gv_command<I, S>(repository: &Path, arguments: I) -> Command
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
    assert_json_stderr(&output.stderr);
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn assert_json_stderr(stderr: &[u8]) {
    assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(stderr));
}

#[track_caller]
pub fn json_ok<I, S>(repository: &Path, arguments: I, command: &str, operation: &str) -> Value
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (exit, reply) = json_in(repository, arguments);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, command, operation);
    reply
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

pub fn github_profile(
    connection_id: &str,
    account_id: &str,
    login: &str,
) -> shared_types::provider::ProviderProfile {
    use shared_types::provider::{
        ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
    };

    ProviderProfile {
        account: ProviderAccount {
            connection_id: connection_id.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: account_id.to_owned(),
            login: login.to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

pub fn repository_summary(
    remote_id: providers::contract::identity::RemoteRepositoryId,
    full_path: &str,
    web_url: &str,
) -> providers::contract::dto::RepositorySummary {
    providers::contract::dto::RepositorySummary {
        remote_id,
        full_path: full_path.to_owned(),
        default_branch: None,
        is_fork: false,
        upstream: None,
        upstream_full_path: None,
        permissions: providers::contract::dto::RepositoryPermissions::default(),
        web_url: web_url.to_owned(),
    }
}
