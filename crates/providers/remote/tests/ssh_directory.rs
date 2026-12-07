#![cfg(unix)]

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use providers_remote::{SshDirectoryConfig, list_remote_directory, user_known_hosts_at};
use shared_errors::SshDirectoryError;
use shared_types::remote_connect::{
    MAX_REMOTE_DIRECTORY_ENTRIES, MAX_REMOTE_DIRECTORY_PATH_BYTES, REMOTE_HOME_ALIAS,
    REMOTE_HOME_PREFIX, RemoteDirectoryListing, RemoteDirectoryRequest, RemoteEntryKind,
};

const SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-directory-shim.sh");
const NOT_EXECUTABLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/not-executable");
const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const PORT_TEXT: &str = "2222";
const DEADLINE: Duration = Duration::from_secs(15);
const SHORT_DEADLINE: Duration = Duration::from_secs(1);
const FLOOD_DEADLINE: Duration = Duration::from_secs(3);
const BASE: &str = "base";
const HOME: &str = "home";
const KNOWN_HOSTS: &str = "known_hosts";
const MODE_FILE: &str = "mode";
const ARGV_FILE: &str = "argv";
const GIT_DIRECTORY: &str = ".git";
const HEAD_FILE: &str = "HEAD";
const HEAD_CONTENT: &[u8] = b"ref: refs/heads/main\n";
const GITDIR_CONTENT: &[u8] = b"gitdir: ../plain/.git/modules/nested\n";
const FILE_CONTENT: &[u8] = b"contents\n";
const MARKER: &str = "INJECTED";
const HARDENED_OPTIONS: [&str; 13] = [
    "StrictHostKeyChecking=yes",
    "BatchMode=yes",
    "UpdateHostKeys=no",
    "ForwardAgent=no",
    "ForwardX11=no",
    "ControlMaster=no",
    "ControlPath=none",
    "PermitLocalCommand=no",
    "RemoteCommand=none",
    "ForkAfterAuthentication=no",
    "ConnectTimeout=10",
    "ServerAliveInterval=5",
    "ServerAliveCountMax=3",
];
const MINIMUM_ARGUMENTS: usize = 20;
const OVERSIZED_KNOWN_HOSTS_BYTES: usize = 1_048_577;
const EMPTY_KNOWN_HOSTS: &str = "/dev/null";
const BUSY_WRITE_HOLD: Duration = Duration::from_millis(15);

struct Fixture {
    root: tempfile::TempDir,
    known_hosts: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        std::os::unix::fs::symlink(SHIM, root.path().join("ssh-directory-shim.sh"))
            .expect("fixture ssh shim");
        let known_hosts = root.path().join(KNOWN_HOSTS);
        std::fs::write(&known_hosts, b"fixture key\n").expect("fixture known hosts");
        std::fs::create_dir_all(root.path().join(HOME)).expect("fixture home");
        Self { root, known_hosts }
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn home(&self) -> PathBuf {
        self.root.path().join(HOME)
    }

    fn mode(&self, mode: &str) {
        std::fs::write(self.root.path().join(MODE_FILE), mode).expect("fixture mode");
    }

    fn config(&self) -> SshDirectoryConfig {
        SshDirectoryConfig {
            ssh_binary: self.root.path().join("ssh-directory-shim.sh"),
            known_hosts: self.known_hosts.clone(),
            timeout: DEADLINE,
        }
    }

    fn spawned(&self) -> bool {
        self.root.path().join(ARGV_FILE).exists()
    }

    fn argv(&self) -> Vec<String> {
        let bytes = std::fs::read(self.root.path().join(ARGV_FILE)).expect("recorded argv");
        let arguments: Vec<String> = bytes
            .split(|byte| *byte == 0)
            .filter(|part| !part.is_empty())
            .map(|part| String::from_utf8(part.to_vec()).expect("utf-8 argv"))
            .collect();
        assert!(
            arguments.len() > MINIMUM_ARGUMENTS,
            "recorded argv population: {}",
            arguments.len()
        );
        arguments
    }

    fn base(&self) -> PathBuf {
        let base = self.root.path().join(BASE);
        std::fs::create_dir_all(&base).expect("fixture base");
        base
    }
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn text(path: &Path) -> &str {
    path.to_str().expect("utf-8 fixture path")
}

fn request(path: &str) -> RemoteDirectoryRequest {
    RemoteDirectoryRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT, path.to_owned())
        .expect("valid remote directory request")
}

async fn list(
    fixture: &Fixture,
    path: &str,
) -> std::result::Result<RemoteDirectoryListing, SshDirectoryError> {
    list_remote_directory(fixture.config(), &request(path)).await
}

#[tokio::test]
async fn executable_busy_during_spawn_is_retried() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    let binary = fixture.path().join("busy-ssh");
    std::fs::copy(SHIM, &binary).expect("copy SSH fixture");
    let writer = OpenOptions::new().write(true).open(&binary).expect("hold executable write fd");
    let busy = std::process::Command::new(&binary).status().expect_err("executable is busy");
    assert_eq!(busy.kind(), std::io::ErrorKind::ExecutableFileBusy);
    let mut config = fixture.config();
    config.ssh_binary = binary;
    let request = request(text(&base));
    let listing = tokio::spawn(async move { list_remote_directory(config, &request).await });
    tokio::task::yield_now().await;
    tokio::time::sleep(BUSY_WRITE_HOLD).await;
    drop(writer);
    let listing = listing.await.expect("listing task").expect("retry after executable write");
    assert_eq!(listing.path, text(&base));
    assert_eq!(listing.entries.len(), population(&base));
}

fn population(path: &Path) -> usize {
    std::fs::read_dir(path).expect("read fixture directory").count()
}

fn label(error: &SshDirectoryError) -> &'static str {
    match error {
        SshDirectoryError::InvalidRequest { .. } => "invalid-request",
        SshDirectoryError::Io { .. } => "io",
        SshDirectoryError::HostUnreachable => "host-unreachable",
        SshDirectoryError::AuthenticationFailed => "authentication-failed",
        SshDirectoryError::HostKeyUnverified => "host-key-unverified",
        SshDirectoryError::HostTrustUnusable { .. } => "host-trust-unusable",
        SshDirectoryError::SessionFailed { .. } => "session-failed",
        SshDirectoryError::DirectoryMissing => "directory-missing",
        SshDirectoryError::PermissionDenied => "permission-denied",
        SshDirectoryError::PathRefused => "path-refused",
        SshDirectoryError::UnsupportedHost => "unsupported-host",
        SshDirectoryError::ListingIncomplete => "listing-incomplete",
        SshDirectoryError::Timeout => "timeout",
        SshDirectoryError::CleanupTimeout => "cleanup-timeout",
        SshDirectoryError::SupervisorStopped => "supervisor-stopped",
        SshDirectoryError::MalformedOutput => "malformed-output",
        SshDirectoryError::UnexpectedExit => "unexpected-exit",
    }
}

fn build_repository(base: &Path, name: &str) {
    let git = base.join(name).join(GIT_DIRECTORY);
    std::fs::create_dir_all(git.join("objects")).expect("repository objects");
    std::fs::create_dir_all(git.join("refs")).expect("repository refs");
    std::fs::write(git.join(HEAD_FILE), HEAD_CONTENT).expect("repository head");
}

fn build_base(fixture: &Fixture) -> PathBuf {
    let base = fixture.base();
    build_repository(&base, "repo");
    std::fs::create_dir_all(base.join("plain")).expect("plain directory");
    std::fs::create_dir_all(base.join("nested")).expect("nested directory");
    std::fs::write(base.join("nested").join(GIT_DIRECTORY), GITDIR_CONTENT)
        .expect("nested gitdir file");
    std::fs::write(base.join("notes.txt"), FILE_CONTENT).expect("plain file");
    std::os::unix::fs::symlink(base.join("notes.txt"), base.join("notes-link"))
        .expect("fixture symlink");
    base
}

#[tokio::test]
async fn listing_flags_repositories_and_classifies_every_entry_kind() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    let expected: [(&str, RemoteEntryKind, bool); 5] = [
        ("repo", RemoteEntryKind::Directory, true),
        ("nested", RemoteEntryKind::Directory, true),
        ("plain", RemoteEntryKind::Directory, false),
        ("notes.txt", RemoteEntryKind::File, false),
        ("notes-link", RemoteEntryKind::Symlink, false),
    ];
    let on_disk = population(&base);
    assert_eq!(on_disk, expected.len(), "fixture population before listing");
    assert!(base.join("repo").join(GIT_DIRECTORY).join(HEAD_FILE).is_file());
    assert!(base.join("nested").join(GIT_DIRECTORY).is_file());

    let listing = match list(&fixture, text(&base)).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing a plain fixture failed: {error:?}"),
    };
    assert_eq!(listing.entries.len(), on_disk, "listed entries vs on-disk population");
    assert!(!listing.truncated, "a five-entry directory is not truncated");
    assert_eq!(listing.path, text(&base), "the listed path is echoed back verbatim");
    let repositories = listing.entries.iter().filter(|entry| entry.is_git_repository).count();
    assert_eq!(repositories, 2, "flagged repositories: {:?}", listing.entries);
    for (name, kind, repository) in expected {
        let Some(entry) = listing.entries.iter().find(|entry| entry.name == name) else {
            panic!("{name} missing from {:?}", listing.entries);
        };
        assert_eq!(entry.kind, kind, "{name} kind");
        assert_eq!(entry.is_git_repository, repository, "{name} repository flag");
    }
}

#[tokio::test]
async fn directory_listing_uses_only_portable_find_output() {
    let script = include_str!("../src/directory_list.sh");
    assert!(!script.contains("-printf"), "GNU-only find output is unsupported on macOS");

    let fixture = Fixture::new();
    let base = build_base(&fixture);
    let on_disk = population(&base);
    assert!(on_disk >= 2, "fixture must contain multiple entry kinds");
    let listing = list(&fixture, text(&base)).await.expect("portable directory listing");
    assert_eq!(listing.entries.len(), on_disk);
    assert!(listing.entries.iter().any(|entry| entry.is_git_repository));
    assert!(listing.entries.iter().any(|entry| entry.kind == RemoteEntryKind::Symlink));
}

#[tokio::test]
async fn listing_reports_non_utf8_entry_names_as_omitted() {
    let fixture = Fixture::new();
    let base = fixture.base();
    let invalid_name = std::ffi::OsString::from_vec(b"invalid-\xff".to_vec());
    std::fs::write(base.join(invalid_name), FILE_CONTENT).expect("non-utf8 entry");
    std::fs::write(base.join("visible.txt"), FILE_CONTENT).expect("visible entry");
    assert_eq!(population(&base), 2, "fixture population before listing");

    let listing = list(&fixture, text(&base)).await.expect("directory listing");

    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].name, "visible.txt");
    assert_eq!(listing.omitted_entries, 1);
    assert!(!listing.truncated);
}

#[tokio::test]
async fn the_listing_reuses_the_hardened_ssh_invocation_and_never_accepts_a_host_key() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    if let Err(error) = list(&fixture, text(&base)).await {
        panic!("the hardened invocation failed to list: {error:?}");
    }
    let arguments = fixture.argv();
    assert_eq!(arguments[0], "-T");
    assert!(!arguments.iter().any(|argument| argument == "-F"));
    assert_eq!(HARDENED_OPTIONS.len(), 13, "hardened option population");
    for option in HARDENED_OPTIONS {
        assert!(arguments.windows(2).any(|pair| pair == ["-o", option]), "{option}");
    }
    assert!(arguments.windows(2).any(|pair| pair == ["-p", PORT_TEXT]));
    assert!(arguments.windows(2).any(|pair| pair == ["-l", USER]));
    assert!(
        !arguments.iter().any(|argument| argument.starts_with("UserKnownHostsFile=")),
        "SSH must use the host's configured known-hosts file"
    );
    assert!(
        !arguments.iter().any(|argument| argument.starts_with("IdentityFile")),
        "authentication stays with the agent"
    );
    for forbidden in ["StrictHostKeyChecking=no", "StrictHostKeyChecking=accept-new"] {
        assert!(!arguments.iter().any(|argument| argument.as_str() == forbidden), "{forbidden}");
    }
    assert_eq!(arguments[arguments.len() - 3], "--");
    assert_eq!(arguments[arguments.len() - 2], HOST);
    let remote = arguments.last().expect("remote command");
    assert_eq!(remote.matches("sh -c '").count(), 1, "one remote shell only: {remote}");
    assert!(remote.ends_with(&format!(" sh {}", quote(text(&base)))), "{remote}");
}

#[tokio::test]
async fn configured_port_is_left_for_ssh_to_resolve() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    let request = RemoteDirectoryRequest::new(
        HOST.to_owned(),
        Some(USER.to_owned()),
        shared_types::remote_connect::SSH_CONFIG_PORT,
        text(&base).to_owned(),
    )
    .expect("configured port request");
    list_remote_directory(fixture.config(), &request).await.expect("directory listing");
    let arguments = fixture.argv();
    assert!(!arguments.iter().any(|argument| argument == "-p"));
    assert!(!arguments.iter().any(|argument| argument.starts_with("UserKnownHostsFile=")));
}

#[tokio::test]
async fn hostile_paths_reach_the_remote_as_one_argument_and_never_execute_a_command() {
    let fixture = Fixture::new();
    let marker = fixture.path().join(MARKER);
    let marker_text = text(&marker);
    let base = fixture.base();
    std::fs::create_dir_all(base.join("victim")).expect("victim directory");
    std::fs::write(base.join("victim").join("witness"), FILE_CONTENT).expect("witness");
    let before = population(&base);
    assert_eq!(before, 1, "fixture population before hostile input");

    let hostile = [
        format!("victim;touch {marker_text}"),
        format!("victim$(touch {marker_text})"),
        format!("victim`touch {marker_text}`"),
        format!("victim' ; touch {marker_text} ; '"),
        format!("victim\" ; touch {marker_text} ; \""),
        format!("victim | touch {marker_text}"),
        format!("victim && touch {marker_text}"),
        format!("victim$IFS{marker_text}"),
        format!("victim\\;touch {marker_text}"),
        "victim*".to_owned(),
        "victim?".to_owned(),
        "victim[a-z]".to_owned(),
        "victim{a,b}".to_owned(),
    ];
    let mut exercised = 0usize;
    for suffix in &hostile {
        let target = base.join(suffix);
        let outcome = list(&fixture, text(&target)).await;
        let Err(error) = outcome else {
            panic!("hostile path produced a listing: {suffix:?}");
        };
        let SshDirectoryError::DirectoryMissing = error else {
            panic!("hostile path {suffix:?} produced {error:?}");
        };
        assert!(!marker.exists(), "a command was injected by {suffix:?}");
        assert_eq!(population(&base), before, "the fixture changed on {suffix:?}");
        let arguments = fixture.argv();
        let remote = arguments.last().expect("remote command");
        assert!(
            remote.ends_with(&format!(" sh {}", quote(text(&target)))),
            "{suffix:?} was not delivered as one quoted argument: {remote}"
        );
        exercised += 1;
    }
    assert_eq!(exercised, hostile.len(), "every hostile path was exercised");
    assert!(exercised >= 12, "hostile input population: {exercised}");
    assert!(!marker.exists(), "no hostile path may create {marker_text}");
}

#[tokio::test]
async fn a_directory_named_like_an_injection_is_listed_literally() {
    let fixture = Fixture::new();
    let marker = fixture.path().join(MARKER);
    let name = format!("weird;touch {}", text(&marker));
    let target = fixture.path().join(&name);
    std::fs::create_dir_all(target.join("inside")).expect("hostile directory");
    let on_disk = population(&target);
    assert_eq!(on_disk, 1, "hostile directory population");

    let listing = match list(&fixture, text(&target)).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing a hostile directory name failed: {error:?}"),
    };
    assert_eq!(listing.entries.len(), on_disk);
    assert_eq!(listing.path, text(&target), "the hostile name survived intact");
    let Some(entry) = listing.entries.first() else {
        panic!("no entry listed for {name:?}");
    };
    assert_eq!(entry.name, "inside");
    assert!(!marker.exists(), "the directory name executed as a command");
}

#[test]
fn structurally_invalid_paths_are_refused_before_any_ssh_process_exists() {
    let fixture = Fixture::new();
    let overlong = format!("/{}", "a".repeat(MAX_REMOTE_DIRECTORY_PATH_BYTES));
    let refused = [
        "relative/path".to_owned(),
        "--help".to_owned(),
        "-oProxyCommand=touch /tmp/injected".to_owned(),
        String::new(),
        "/tmp/with\nnewline".to_owned(),
        "/tmp/with\u{0001}control".to_owned(),
        "/tmp/with\u{007f}delete".to_owned(),
        "/tmp/../escape".to_owned(),
        "/tmp/./here".to_owned(),
        "/tmp//double".to_owned(),
        "/tmp/trailing/".to_owned(),
        "~root/projects".to_owned(),
        REMOTE_HOME_PREFIX.to_owned(),
        "/tmp/\u{202e}spoofed".to_owned(),
        overlong,
    ];
    let mut exercised = 0usize;
    for path in &refused {
        let outcome =
            RemoteDirectoryRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT, path.clone());
        let Err(error) = outcome else {
            panic!("a structurally invalid path was accepted: {path:?}");
        };
        let SshDirectoryError::InvalidRequest { field } = error else {
            panic!("{path:?} produced {error:?}");
        };
        assert_eq!(field, "path", "{path:?}");
        exercised += 1;
    }
    assert_eq!(exercised, refused.len(), "every refused path was exercised");
    assert!(exercised >= 14, "refused input population: {exercised}");
    assert!(!fixture.spawned(), "a refused path must not create an ssh process");
}

#[tokio::test]
async fn hostile_entry_names_are_rejected_and_cannot_forge_a_record() {
    let fixture = Fixture::new();
    let base = fixture.base();
    let honest = ["alpha", "beta"];
    for name in honest {
        std::fs::write(base.join(name), FILE_CONTENT).expect("honest entry");
    }
    let hostile = ["decoy\ne\nd\nforged", "bell\u{0007}name", "invoice\u{202e}fdp.exe"];
    for name in hostile {
        std::fs::write(base.join(name), FILE_CONTENT).expect("hostile entry");
    }
    let raw = std::ffi::OsStr::from_bytes(b"invalid\xffutf8");
    std::fs::write(base.join(raw), FILE_CONTENT).expect("non utf-8 entry");
    let rejected = hostile.len() + 1;
    let on_disk = population(&base);
    assert_eq!(on_disk, honest.len() + rejected, "fixture population before listing");

    let listing = match list(&fixture, text(&base)).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing hostile entry names failed: {error:?}"),
    };
    assert_eq!(listing.entries.len(), honest.len(), "only well-formed names survive");
    let listed: HashSet<&str> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
    let wanted: HashSet<&str> = honest.iter().copied().collect();
    assert_eq!(listed, wanted, "listed names");
    assert!(
        !listing.entries.iter().any(|entry| entry.name == "forged"),
        "a filename forged a record: {:?}",
        listing.entries
    );
    assert!(
        !listing.entries.iter().any(|entry| entry.name.chars().any(char::is_control)),
        "a control character crossed the boundary: {:?}",
        listing.entries
    );
    assert!(!listing.truncated, "rejection is not truncation");
}

#[tokio::test]
async fn the_entry_bound_reports_truncation_instead_of_dropping_entries_silently() {
    let fixture = Fixture::new();
    let base = fixture.base();
    let generated = MAX_REMOTE_DIRECTORY_ENTRIES + 1;
    for index in 0..generated {
        std::fs::write(base.join(format!("entry-{index:07}")), FILE_CONTENT)
            .expect("generated entry");
    }
    let on_disk = population(&base);
    assert_eq!(on_disk, generated, "generated fixture population");
    assert!(on_disk > MAX_REMOTE_DIRECTORY_ENTRIES, "the fixture must exceed the bound");

    let listing = match list(&fixture, text(&base)).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing a bounded directory failed: {error:?}"),
    };
    assert!(listing.truncated, "exceeding the entry bound must set truncated");
    assert_eq!(listing.entries.len(), MAX_REMOTE_DIRECTORY_ENTRIES, "entries are bounded");
    let unique: HashSet<&str> = listing.entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(unique.len(), listing.entries.len(), "no entry is duplicated");
}

#[tokio::test]
async fn an_unbounded_remote_stream_is_capped_and_reported_as_truncated() {
    let fixture = Fixture::new();
    fixture.mode("overflow");
    let base = fixture.base();
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let listing = match list_remote_directory(config, &request(text(&base))).await {
        Ok(listing) => listing,
        Err(error) => panic!("a flooding remote failed instead of being capped: {error:?}"),
    };
    assert!(listing.truncated, "a capped read must report truncation");
    assert!(listing.entries.is_empty(), "a cut record must not become an entry");
    assert_eq!(listing.path, text(&base), "the framed prefix still parses");
}

#[tokio::test]
async fn capped_directory_output_preserves_remote_and_ssh_failures() {
    let cases = [
        ("overflow_exit74", "listing-incomplete"),
        ("overflow_ssh_failure", "host-key-unverified"),
    ];
    for (mode, expected) in cases {
        let fixture = Fixture::new();
        fixture.mode(mode);
        let base = fixture.base();
        let mut config = fixture.config();
        config.timeout = FLOOD_DEADLINE;
        let Err(error) = list_remote_directory(config, &request(text(&base))).await else {
            panic!("{mode} produced a capped listing instead of a failure");
        };
        assert_eq!(label(&error), expected, "{mode} produced {error:?}");
    }
}

#[tokio::test]
async fn oversized_listing_with_an_inherited_pipe_finishes_after_child_exit() {
    let fixture = Fixture::new();
    fixture.mode("inherited_overflow");
    let base = fixture.base();
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let listing = list_remote_directory(config, &request(text(&base)))
        .await
        .expect("inherited pipe must not turn capped listing into timeout");
    assert!(listing.truncated);
    assert_eq!(listing.path, text(&base));
}

#[tokio::test]
async fn oversized_stderr_is_drained_before_directory_listing_completes() {
    let fixture = Fixture::new();
    fixture.mode("overflow_stderr");
    let base = fixture.base();
    let mut config = fixture.config();
    config.timeout = FLOOD_DEADLINE;
    let listing = match list_remote_directory(config, &request(text(&base))).await {
        Ok(listing) => listing,
        Err(error) => panic!("a stderr flood prevented the directory listing: {error:?}"),
    };
    assert_eq!(listing.path, text(&base));
    assert!(listing.entries.is_empty());
    assert!(!listing.truncated);
}

#[tokio::test]
async fn a_tilde_path_is_expanded_by_the_remote_and_never_by_the_client() {
    let fixture = Fixture::new();
    let home = fixture.home();
    std::fs::create_dir_all(home.join("projects")).expect("home projects");
    std::fs::write(home.join("readme.md"), FILE_CONTENT).expect("home file");
    let on_disk = population(&home);
    assert_eq!(on_disk, 2, "fixture home population");

    let listing = match list(&fixture, REMOTE_HOME_ALIAS).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing the remote home failed: {error:?}"),
    };
    assert_eq!(listing.entries.len(), on_disk, "listed entries vs on-disk population");
    assert_eq!(listing.path, text(&home), "the remote resolved the home directory");
    let arguments = fixture.argv();
    let remote = arguments.last().expect("remote command");
    assert!(
        remote.ends_with(&format!(" sh {}", quote(REMOTE_HOME_ALIAS))),
        "the tilde must travel unexpanded: {remote}"
    );
    assert!(
        !remote.contains(text(&home)),
        "the client expanded the tilde before sending it: {remote}"
    );

    let nested = format!("{REMOTE_HOME_PREFIX}projects");
    let listing = match list(&fixture, &nested).await {
        Ok(listing) => listing,
        Err(error) => panic!("listing {nested} failed: {error:?}"),
    };
    assert_eq!(listing.path, text(&home.join("projects")));
    assert!(listing.entries.is_empty(), "an empty remote directory lists nothing");
}

#[tokio::test]
async fn typed_failures_stay_distinguishable_across_transport_and_remote_causes() {
    let cases = [
        ("unreachable", "host-unreachable"),
        ("authentication", "authentication-failed"),
        ("hostkey", "host-key-unverified"),
        ("opaque", "session-failed"),
        ("malformed", "malformed-output"),
        ("exit70", "malformed-output"),
        ("exit71", "path-refused"),
        ("exit72", "directory-missing"),
        ("exit73", "permission-denied"),
        ("exit74", "listing-incomplete"),
        ("exit75", "unsupported-host"),
        ("exit9", "unexpected-exit"),
    ];
    let mut observed: HashSet<&str> = HashSet::new();
    let mut exercised = 0usize;
    for (mode, expected) in cases {
        let fixture = Fixture::new();
        fixture.mode(mode);
        let base = fixture.base();
        let Err(error) = list(&fixture, text(&base)).await else {
            panic!("{mode} produced a listing instead of a failure");
        };
        assert_eq!(label(&error), expected, "{mode} produced {error:?}");
        observed.insert(expected);
        exercised += 1;
    }
    assert_eq!(exercised, cases.len(), "every failure case was exercised");
    assert!(observed.len() >= 11, "distinct typed failures: {}", observed.len());
}

#[tokio::test]
async fn the_headline_failures_each_bind_to_their_own_variant() {
    let fixture = Fixture::new();
    fixture.mode("unreachable");
    let base = fixture.base();
    let Err(unreachable) = list(&fixture, text(&base)).await else {
        panic!("an unreachable host produced a listing");
    };
    let SshDirectoryError::HostUnreachable = unreachable else {
        panic!("an unreachable host collapsed into {unreachable:?}");
    };

    let fixture = Fixture::new();
    fixture.mode("authentication");
    let base = fixture.base();
    let Err(authentication) = list(&fixture, text(&base)).await else {
        panic!("an authentication failure produced a listing");
    };
    let SshDirectoryError::AuthenticationFailed = authentication else {
        panic!("an authentication failure collapsed into {authentication:?}");
    };

    let fixture = Fixture::new();
    let absent = fixture.path().join("absent");
    let Err(missing) = list(&fixture, text(&absent)).await else {
        panic!("an absent directory produced a listing");
    };
    let SshDirectoryError::DirectoryMissing = missing else {
        panic!("an absent directory collapsed into {missing:?}");
    };

    let fixture = Fixture::new();
    let file = fixture.path().join("notes.txt");
    std::fs::write(&file, FILE_CONTENT).expect("plain file");
    let Err(not_a_directory) = list(&fixture, text(&file)).await else {
        panic!("a plain file produced a listing");
    };
    let SshDirectoryError::DirectoryMissing = not_a_directory else {
        panic!("a plain file collapsed into {not_a_directory:?}");
    };
}

#[tokio::test]
async fn an_unreadable_directory_is_reported_as_permission_denied() {
    let fixture = Fixture::new();
    let denied = fixture.path().join("denied");
    std::fs::create_dir_all(denied.join("hidden")).expect("denied directory");
    std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o000))
        .expect("remove directory permissions");
    let enforced = std::fs::read_dir(&denied).is_err();
    let outcome = list(&fixture, text(&denied)).await;
    std::fs::set_permissions(&denied, std::fs::Permissions::from_mode(0o755))
        .expect("restore directory permissions");
    match (enforced, outcome) {
        (true, Err(error)) => {
            let SshDirectoryError::PermissionDenied = error else {
                panic!("an unreadable directory produced {error:?}");
            };
        }
        (true, Ok(listing)) => panic!("an unreadable directory listed {:?}", listing.entries),
        (false, Ok(listing)) => {
            assert_eq!(listing.entries.len(), 1, "a privileged uid still enumerates the directory");
        }
        (false, Err(error)) => panic!("a privileged listing failed with {error:?}"),
    }
}

#[tokio::test]
async fn a_stalled_session_times_out_within_its_deadline() {
    let fixture = Fixture::new();
    fixture.mode("stall");
    let base = fixture.base();
    let mut config = fixture.config();
    config.timeout = SHORT_DEADLINE;
    let started = std::time::Instant::now();
    let outcome = list_remote_directory(config, &request(text(&base))).await;
    let Err(error) = outcome else {
        panic!("a stalled session produced a listing");
    };
    let SshDirectoryError::Timeout = error else {
        panic!("a stalled session produced {error:?}");
    };
    assert!(started.elapsed() < DEADLINE, "the deadline did not bound the wait");
}

#[test]
fn invalid_host_coordinates_are_refused_at_the_request_boundary() {
    let refusals: [(&str, &str, Option<&str>, u16); 4] = [
        ("host", "-oProxyCommand=touch /tmp/injected", Some(USER), PORT),
        ("host", "host with spaces", Some(USER), PORT),
        ("host", "", Some(USER), PORT),
        ("user", HOST, Some("bad user"), PORT),
    ];
    let mut exercised = 0usize;
    for (field, host, user, port) in refusals {
        let outcome = RemoteDirectoryRequest::new(
            host.to_owned(),
            user.map(str::to_owned),
            port,
            "/tmp".to_owned(),
        );
        let Err(error) = outcome else {
            panic!("{field}={host:?} was accepted");
        };
        let SshDirectoryError::InvalidRequest { field: actual } = error else {
            panic!("{field}={host:?} produced {error:?}");
        };
        assert_eq!(actual, field, "{host:?}");
        exercised += 1;
    }
    assert_eq!(exercised, refusals.len(), "every coordinate refusal was exercised");
    assert!(exercised >= 4, "refusal population: {exercised}");
}

#[tokio::test]
async fn unsafe_trust_material_is_refused_before_a_process_is_created() {
    let fields = ["timeout", "ssh_binary"];
    let mut exercised = 0usize;
    for field in fields {
        let fixture = Fixture::new();
        let base = fixture.base();
        let mut config = fixture.config();
        match field {
            "timeout" => config.timeout = Duration::ZERO,
            "ssh_binary" => config.ssh_binary = PathBuf::from(NOT_EXECUTABLE),
            other => panic!("unhandled trust field: {other}"),
        }
        let outcome = list_remote_directory(config, &request(text(&base))).await;
        let Err(error) = outcome else {
            panic!("{field} was accepted");
        };
        let SshDirectoryError::InvalidRequest { field: actual } = error else {
            panic!("{field} produced {error:?}");
        };
        assert_eq!(actual, field);
        assert!(!fixture.spawned(), "{field} created an ssh process");
        exercised += 1;
    }
    assert_eq!(exercised, fields.len(), "every trust field was exercised");
}

#[tokio::test]
async fn unusable_host_trust_is_its_own_state_and_is_never_an_invalid_request() {
    let cases: [(&str, &str); 3] = [
        ("directory", "host-trust-unusable"),
        ("whitespace", "host-trust-unusable"),
        ("oversized", "host-trust-unusable"),
    ];
    let mut observed: HashSet<&str> = HashSet::new();
    let mut exercised = 0usize;
    for (shape, expected) in cases {
        let fixture = Fixture::new();
        let base = fixture.base();
        let mut config = fixture.config();
        match shape {
            "directory" => {
                let directory = fixture.path().join("known_hosts_directory");
                std::fs::create_dir_all(&directory).expect("known hosts directory");
                config.known_hosts = directory;
            }
            "whitespace" => {
                let spaced = fixture.path().join("Application Support");
                std::fs::create_dir_all(&spaced).expect("spaced directory");
                let anchor = spaced.join(KNOWN_HOSTS);
                std::fs::write(&anchor, b"fixture key\n").expect("spaced known hosts");
                config.known_hosts = anchor;
            }
            "oversized" => {
                let anchor = fixture.path().join("oversized_known_hosts");
                std::fs::write(&anchor, vec![b'k'; OVERSIZED_KNOWN_HOSTS_BYTES])
                    .expect("oversized known hosts");
                config.known_hosts = anchor;
            }
            other => panic!("unhandled trust shape: {other}"),
        }
        let outcome = list_remote_directory(config, &request(text(&base))).await;
        let Err(error) = outcome else {
            panic!("{shape} host trust produced a listing");
        };
        assert_eq!(label(&error), expected, "{shape} produced {error:?}");
        assert_ne!(
            label(&error),
            "invalid-request",
            "{shape} must never surface as an invalid request field: {error:?}"
        );
        assert!(!fixture.spawned(), "{shape} created an ssh process");
        observed.insert(expected);
        exercised += 1;
    }
    assert_eq!(exercised, cases.len(), "every trust shape was exercised");
    assert_eq!(observed.len(), 1, "unusable trust is one distinct state: {observed:?}");
}

#[tokio::test]
async fn an_absent_personal_known_hosts_file_does_not_refuse_the_listing() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    let absent = fixture.path().join("no_such_known_hosts");
    assert!(!absent.exists(), "the fixture anchor must not exist");
    let mut config = fixture.config();
    config.known_hosts = absent;
    let listing = match list_remote_directory(config, &request(text(&base))).await {
        Ok(listing) => listing,
        Err(error) => panic!("an absent personal known-hosts file refused the listing: {error:?}"),
    };
    assert_eq!(listing.entries.len(), population(&base), "listing proceeded to the remote");
}

#[tokio::test]
async fn an_absent_known_hosts_file_in_a_shared_directory_is_refused_before_spawn() {
    let fixture = Fixture::new();
    let shared = fixture.path().join("shared");
    std::fs::create_dir(&shared).expect("shared directory");
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o1777))
        .expect("sticky permissions");
    let mut config = fixture.config();
    config.known_hosts = shared.join(KNOWN_HOSTS);
    let base = build_base(&fixture);
    let outcome = list_remote_directory(config, &request(text(&base))).await;
    assert!(matches!(outcome, Err(SshDirectoryError::HostTrustUnusable { .. })));
    assert!(!fixture.spawned(), "untrusted path created an ssh process");
}

#[tokio::test]
async fn the_system_known_hosts_store_is_never_overridden() {
    let fixture = Fixture::new();
    let base = build_base(&fixture);
    if let Err(error) = list(&fixture, text(&base)).await {
        panic!("the hardened invocation failed to list: {error:?}");
    }
    let arguments = fixture.argv();
    assert!(
        !arguments.iter().any(|argument| argument.starts_with("GlobalKnownHostsFile")),
        "the system trust store must keep its default: {arguments:?}"
    );
    let anchors =
        arguments.iter().filter(|argument| argument.starts_with("UserKnownHostsFile=")).count();
    assert_eq!(anchors, 0, "configured personal anchors must remain active: {arguments:?}");
}

#[test]
fn the_browse_anchor_is_the_users_own_openssh_known_hosts() {
    let root = tempfile::tempdir().expect("home root");
    let home = root.path().join("marc");
    let ssh = home.join(".ssh");
    std::fs::create_dir_all(&ssh).expect("ssh directory");

    let anchor = ssh.join(KNOWN_HOSTS);
    let absent = match user_known_hosts_at(&home) {
        Ok(absent) => absent,
        Err(error) => panic!("an absent known-hosts file refused resolution: {error:?}"),
    };
    assert_eq!(absent, anchor, "an absent anchor still names the user's own path");

    std::fs::write(&anchor, b"internal-host.example ssh-ed25519 AAAA\n")
        .expect("user known hosts");
    let resolved = match user_known_hosts_at(&home) {
        Ok(resolved) => resolved,
        Err(error) => panic!("a present known-hosts file failed to resolve: {error:?}"),
    };
    assert_eq!(resolved, anchor, "browsing anchors on the user's own trust store");

    let unresolved = match user_known_hosts_at(Path::new("relative/home")) {
        Ok(unresolved) => unresolved,
        Err(error) => panic!("an unresolved home refused resolution: {error:?}"),
    };
    assert_eq!(
        unresolved,
        Path::new(EMPTY_KNOWN_HOSTS),
        "an unresolved home falls back to an empty personal store, not to acceptance"
    );

    std::fs::remove_file(&anchor).expect("remove anchor");
    std::fs::create_dir_all(&anchor).expect("anchor as a directory");
    let Err(unusable) = user_known_hosts_at(&home) else {
        panic!("a directory anchor resolved successfully");
    };
    let SshDirectoryError::HostTrustUnusable { reason } = unusable else {
        panic!("a directory anchor produced {unusable:?}");
    };
    assert!(!reason.is_empty(), "the refusal must carry an actionable reason");
}
