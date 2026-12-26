#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use git_engine::{CredentialSource, GitCredential};
use providers::git_config_credentials::GitConfigCredentialSource;
use shared_errors::{CredentialHelperFailure, Error};

use crate::git_config_credentials::{isolated_test, request_for};

const HELPER_KEY: &str = "credential.helper";
const HOST_URL: &str = "https://example.test/r";
const OTHER_URL: &str = "https://other.test/r";
const SHORT_WAIT: Duration = Duration::from_millis(200);

struct Fixture {
    root: PathBuf,
    repository: git2::Repository,
}

impl Fixture {
    fn new(root: &Path) -> Self {
        let root = root.canonicalize().unwrap();
        let repository = git2::Repository::init(root.join("repository")).unwrap();
        Self { root, repository }
    }

    fn worktree(&self) -> &Path {
        self.repository.workdir().unwrap()
    }

    fn source(&self, helpers: &[&str]) -> GitConfigCredentialSource {
        let mut config = self.repository.config().unwrap();
        if config.get_entry(HELPER_KEY).is_ok() {
            config.remove_multivar(HELPER_KEY, ".*").unwrap();
        }
        for helper in helpers {
            config.set_multivar(HELPER_KEY, "^$", &escaped_config_value(helper)).unwrap();
        }
        GitConfigCredentialSource::with_interaction(self.worktree().to_path_buf(), false)
    }

    fn settle(&self, helper: &str, url: &str, login: &str, accepted: bool) -> Result<(), Error> {
        let (username, password) = login.split_once(':').unwrap();
        let answers = format!(
            "!f() {{ test \"$1\" != get || \
             printf 'username=%s\\npassword=%s\\n' '{username}' '{password}'; }}; f"
        );
        let source = self.source(&[&answers, helper]);
        source.credential(&request_for(url)).unwrap();
        source.finish(accepted)
    }

    fn save(&self, helper: &str, url: &str, login: &str) {
        self.settle(helper, url, login, true).unwrap();
    }

    fn refuse(&self, helper: &str, url: &str, login: &str) {
        self.settle(helper, url, login, false).unwrap();
    }

    fn login(&self, helper: &str, url: &str) -> Option<String> {
        login_of(self.source(&[helper]).credential(&request_for(url)))
    }

    fn git(&self, helper: &str, action: &str, url: &str, login: Option<&str>) -> Option<String> {
        let mut input = format!("url={url}\n");
        if let Some((username, password)) = login.and_then(|login| login.split_once(':')) {
            input.push_str(&format!("username={username}\npassword={password}\n"));
        }
        let mut child = test_support::git_command(self.worktree())
            .args(["-c", "credential.helper=", "-c", &format!("credential.helper={helper}")])
            .args(["credential", action])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        let answer = String::from_utf8_lossy(&output.stdout).into_owned();
        let field = |key: &str| answer.lines().find_map(|line| line.strip_prefix(key));
        Some(format!("{}:{}", field("username=")?, field("password=")?))
    }
}

fn login_of(credential: Result<GitCredential, Error>) -> Option<String> {
    let header = match credential {
        Ok(credential) => credential.basic_authorization().unwrap(),
        Err(Error::MissingCredential { .. }) => return None,
        Err(error) => panic!("the helper failed: {error}"),
    };
    let encoded = header.as_ascii().strip_prefix(b"Basic ").unwrap();
    let plain = base64::engine::general_purpose::STANDARD.decode(encoded).unwrap();
    Some(String::from_utf8(plain).unwrap())
}

fn failure_of(source: &GitConfigCredentialSource) -> CredentialHelperFailure {
    match source.credential(&request_for(HOST_URL)) {
        Err(Error::CredentialHelper { failure, .. }) => failure,
        Err(error) => panic!("another error: {error}"),
        Ok(_) => panic!("the helper answered"),
    }
}

// git2 stores a multivar value byte for byte, unlike git's own writer;
// escape it the way `git config` would, so it round-trips the same
// through either writer. NGG-4248.
fn escaped_config_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn mode(file: &Path) -> u32 {
    std::fs::metadata(file).unwrap().permissions().mode() & 0o777
}

fn files_beneath(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().unwrap() == ".git" {
            continue;
        }
        if path.is_dir() {
            files.extend(files_beneath(&path));
        } else {
            files.push(path);
        }
    }
    files.sort();
    files
}

const STORED: &[u8] = b"# a note\n\nhttps://ann:one@example.test\nhttps://bob:two@example.test\n\
https://port:p@example.test%3a8443\nhttps://plain:p@example.test:9443\n\
https://\xff:p@example.test\nnot a url\nhttps://nopassword@other.test\n\
https://at:p@path.test/a@b/c\nhttps://enc%40oded:p%3a%25@path.test/a%20b\n\
https://whole:p@whole.test\nhttps://slash:p@slash.test/r/\nhttps://two:p:q@colon.test\n\
https://crlf:p@crlf.test\r\nhttps://last:p@last.test";

#[test]
fn stored_logins_are_found_as_git_finds_them() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let file = fixture.root.join("logins");
    std::fs::write(&file, STORED).unwrap();
    let helper = format!("store --file {}", file.display());
    let urls = [
        "https://example.test/r",
        "https://example.test:8443/r",
        "https://example.test:9443/r",
        "https://example.test:7443/r",
        "https://other.test/r",
        "https://path.test/a@b/c",
        "https://path.test/a%20b",
        "https://path.test/elsewhere",
        "https://whole.test/r",
        "https://slash.test/r",
        "https://colon.test/r",
        "https://crlf.test/r",
        "https://last.test/r",
    ];
    for use_path in [false, true] {
        fixture.repository.config().unwrap().set_bool("credential.useHttpPath", use_path).unwrap();
        let found: Vec<_> = urls.iter().map(|url| fixture.login(&helper, url)).collect();
        let expected: Vec<_> =
            urls.iter().map(|url| fixture.git(&helper, "fill", url, None)).collect();
        assert_eq!(found, expected, "useHttpPath={use_path}");
        assert!(found.iter().any(Option::is_some) && found.iter().any(Option::is_none));
    }
}

#[test]
fn saved_logins_leave_a_file_that_git_reads_as_its_own() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let ours = fixture.root.join("ours");
    let reference = fixture.root.join("reference");
    let ours_helper = format!("store --file {}", ours.display());
    let reference_helper = format!("store --file {}", reference.display());
    let steps = [
        (HOST_URL, "cat:three"),
        (HOST_URL, "ann:changed"),
        ("https://example.test:8443/r", "port:new/pass word"),
        ("https://path.test/a@b/c", "at:changed"),
        ("https://path.test/x%20y", "u@home:p%:@?#"),
        ("https://slash.test/r", "slash:changed"),
    ];
    for use_path in [false, true] {
        fixture.repository.config().unwrap().set_bool("credential.useHttpPath", use_path).unwrap();
        std::fs::write(&ours, STORED).unwrap();
        std::fs::write(&reference, STORED).unwrap();
        for (url, login) in steps {
            fixture.save(&ours_helper, url, login);
            fixture.git(&reference_helper, "approve", url, Some(login));
            for (url, _) in steps {
                let read = fixture.git(&ours_helper, "fill", url, None);
                assert!(read.is_some() || use_path);
                assert_eq!(read, fixture.git(&reference_helper, "fill", url, None), "{url}");
            }
        }
        let [ours, reference] = [&ours, &reference].map(|file| std::fs::read(file).unwrap());
        let newlines = |file: &[u8]| file.iter().filter(|byte| **byte == b'\n').count();
        assert_eq!(newlines(&ours), newlines(&reference), "useHttpPath={use_path}");
    }
    assert_eq!(mode(&ours), 0o600);
}

#[test]
fn a_refused_login_is_erased_alone_and_unknown_lines_stay() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let file = fixture.root.join("logins");
    let helper = format!("store --file {}", file.display());
    std::fs::write(&file, STORED).unwrap();
    fixture.refuse(&helper, HOST_URL, "ann:another");
    assert_eq!(std::fs::read(&file).unwrap(), [STORED, b"\n"].concat());
    fixture.refuse(&helper, HOST_URL, "ann:one");
    let line = b"https://ann:one@example.test\n";
    let start = STORED.windows(line.len()).position(|part| part == line).unwrap();
    let rest = [&STORED[..start], &STORED[start + line.len()..], b"\n"].concat();
    assert_eq!(std::fs::read(&file).unwrap(), rest);

    fixture.repository.config().unwrap().set_bool("credential.useHttpPath", true).unwrap();
    fixture.refuse(&helper, "https://whole.test/r", "whole:p");
    assert_eq!(std::fs::read(&file).unwrap(), rest);
}

#[test]
fn both_default_files_are_read_and_erased() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    unsafe { std::env::set_var("XDG_CONFIG_HOME", "") };
    let fixture = Fixture::new(temp.path());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let (first, second) = (home.join(".git-credentials"), home.join(".config/git/credentials"));
    std::fs::create_dir_all(second.parent().unwrap()).unwrap();
    std::fs::write(&second, "https://ann:one@example.test\n").unwrap();
    fixture.save("store", OTHER_URL, "bob:two");
    assert!(!first.exists());
    assert_eq!(fixture.login("store", OTHER_URL).as_deref(), Some("bob:two"));
    std::fs::write(&first, "https://cat:three@third.test\nhttps://ann:one@example.test\n").unwrap();
    for url in [HOST_URL, OTHER_URL, "https://third.test/r"] {
        let found = fixture.login("store", url);
        assert!(found.is_some());
        assert_eq!(found, fixture.git("store", "fill", url, None));
    }
    fixture.refuse("store", HOST_URL, "ann:one");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "https://cat:three@third.test\n");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "https://bob:two@other.test\n");
}

#[test]
fn a_linked_file_stays_a_link_and_a_held_lock_is_waited_for() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let (target, link) = (fixture.root.join("target"), fixture.root.join("link"));
    let lock = fixture.root.join("target.lock");
    symlink("target", &link).unwrap();
    let helper = format!("store --file {}", link.display());
    fixture.save(&helper, HOST_URL, "ann:one");
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert_eq!(mode(&target), 0o600);

    std::fs::write(&lock, "").unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(SHORT_WAIT);
            std::fs::remove_file(&lock).unwrap();
        });
        fixture.save(&helper, HOST_URL, "bob:two");
    });
    let saved = std::fs::read(&target).unwrap();
    assert!(!lock.exists());

    std::fs::write(&lock, "").unwrap();
    let error = fixture.settle(&helper, HOST_URL, "cat:three", true).unwrap_err();
    assert!(matches!(
        error,
        Error::CredentialHelper { failure: CredentialHelperFailure::TimedOut, .. }
    ));
    assert!(lock.exists());
    assert_eq!(std::fs::read(&target).unwrap(), saved);
    std::fs::remove_file(&lock).unwrap();
    assert_eq!(fixture.login(&helper, HOST_URL).as_deref(), Some("bob:two"));

    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();
    fixture.save(&helper, HOST_URL, "ann:one");
    assert!(!lock.exists());
    assert_eq!(failure_of(&fixture.source(&[&helper])), CredentialHelperFailure::Failed);
}

#[test]
fn an_unreadable_store_does_not_hide_the_next_helper() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let file = fixture.root.join("logins");
    std::fs::write(&file, "https://ann:one@example.test\n").unwrap();
    let broken = format!("store --file {}", fixture.root.display());
    let working = format!("store --file {}", file.display());
    let source = fixture.source(&[&broken, "store --file $(true)", &working]);
    assert_eq!(login_of(source.credential(&request_for(HOST_URL))).as_deref(), Some("ann:one"));
}

#[test]
fn helper_options_name_the_file_the_shell_names() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    unsafe { std::env::set_var("GV_SPACED", "my logins") };
    unsafe { std::env::set_var("GV_OPTIONS", "--file split") };
    unsafe { std::env::remove_var("GV_UNSET") };
    std::fs::create_dir(home.join("my logins")).unwrap();
    let created = || {
        let files = [files_beneath(&home), files_beneath(&fixture.root)].concat();
        for file in &files {
            std::fs::remove_file(file).unwrap();
        }
        files
    };
    let naming = [
        "store",
        "store $GV_UNSET",
        "store --file ~/logins",
        "store --file=${HOME}/logins",
        "store --file \"$HOME/my logins/one\"",
        "store --file ~/\"$GV_SPACED\"/one",
        "store --file '$HOME'",
        "store --file two\\ words",
        "store --file \"a\\\"b\\$c\\d%s\"",
        "store --file \"$PWD/here\"",
        "store --file $(echo named)",
        "store --file $((1 + 2))",
        "store --file ${GV_UNSET:-other}",
        "store --fi relative",
        "store $GV_OPTIONS",
        "store --file first --file second",
        "store --file a~b#c=d!",
    ];
    let naming_none = [
        "store --file",
        "store --file one two",
        "store --file one # two",
        "store --unknown one",
        "store --file one && touch ran",
        "store --file=~/logins",
        "store --file 'one",
    ];
    for (helpers, count) in [(naming.as_slice(), 1), (naming_none.as_slice(), 0)] {
        for helper in helpers {
            fixture.save(helper, HOST_URL, "ann:one");
            let ours = created();
            fixture.git(helper, "approve", HOST_URL, Some("ann:one"));
            assert_eq!(ours, created(), "{helper}");
            assert_eq!(ours.len(), count, "{helper}");
        }
    }
}

#[test]
fn parallel_saves_keep_every_login() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let root = temp.path().canonicalize().unwrap();
    let helper = format!("store --file {}", root.join("logins").display());
    let users = ["ann", "bob", "cat", "dan"];
    let start = std::sync::Barrier::new(users.len());
    std::thread::scope(|scope| {
        for user in users {
            let (helper, start, directory) = (&helper, &start, root.join(user));
            scope.spawn(move || {
                std::fs::create_dir(&directory).unwrap();
                let fixture = Fixture::new(&directory);
                start.wait();
                fixture.save(helper, HOST_URL, &format!("{user}:one"));
            });
        }
    });
    let contents = std::fs::read_to_string(root.join("logins")).unwrap();
    let mut lines: Vec<_> = contents.lines().collect();
    lines.sort_unstable();
    assert_eq!(lines, users.map(|user| format!("https://{user}:one@example.test")));
}

fn break_the_cache_program(directory: &Path) {
    let program = directory.join("git-credential-cache");
    std::fs::write(&program, "#!/bin/sh\nexit 128\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("GIT_EXEC_PATH", directory) };
}

#[test]
fn a_running_cache_daemon_is_spoken_to_without_git() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    break_the_cache_program(&fixture.root);
    std::fs::set_permissions(&fixture.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = fixture.root.join("socket");
    let listener = UnixListener::bind(&socket).unwrap();
    let daemon = std::thread::spawn(move || {
        ["username=ann\npassword=one\n", ""].map(|answer| {
            let (mut client, _) = listener.accept().unwrap();
            let mut request = String::new();
            client.read_to_string(&mut request).unwrap();
            client.write_all(answer.as_bytes()).unwrap();
            request
        })
    });
    let helper = format!("cache --timeout 1k --socket {}", socket.display());
    let source = fixture.source(&[&helper]);
    let found = login_of(source.credential(&request_for(HOST_URL)));
    assert_eq!(found.as_deref(), Some("ann:one"));
    source.finish(true).unwrap();
    let [get, store] = daemon.join().unwrap();
    assert!(get.starts_with("action=get\ntimeout=1024\n"), "{get}");
    assert!(get.contains("host=example.test\n"), "{get}");
    assert!(store.starts_with("action=store\n"), "{store}");
    assert!(store.contains("password=one\n"), "{store}");
}

#[test]
fn a_cache_helper_that_cannot_start_leaves_the_login_in_memory_until_the_timeout() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let programs = fixture.root.join("programs");
    std::fs::create_dir(&programs).unwrap();
    std::fs::write(programs.join("git-credential-cache"), "").unwrap();
    unsafe { std::env::set_var("GIT_EXEC_PATH", &programs) };
    let long = format!("cache --timeout 1k --socket {}", fixture.root.join("absent").display());
    fixture.save(&long, HOST_URL, "ann:one");
    fixture.save(&long, HOST_URL, "bob:two");
    assert_eq!(fixture.login(&long, HOST_URL).as_deref(), Some("ann:one"));
    assert_eq!(fixture.login("cache", HOST_URL), None);
    fixture.refuse(&long, HOST_URL, "ann:another");
    assert_eq!(fixture.login(&long, HOST_URL).as_deref(), Some("ann:one"));
    fixture.refuse(&long, HOST_URL, "ann:one");
    assert_eq!(fixture.login(&long, HOST_URL).as_deref(), Some("bob:two"));

    fixture.save("cache --timeout 0", HOST_URL, "ann:one");
    assert_eq!(fixture.login("cache", HOST_URL), None);
    fixture.save("cache --timeout 1", HOST_URL, "ann:one");
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(fixture.login("cache", HOST_URL), None);
}

#[test]
fn a_cache_helper_without_its_daemon_leaves_the_login_in_memory() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    let program = fixture.root.join("git-credential-cache");
    std::fs::write(&program, "#!/bin/sh\ntest \"$1\" != store || exit 128\n").unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("GIT_EXEC_PATH", &fixture.root) };
    fixture.save("cache", HOST_URL, "ann:one");
    assert_eq!(fixture.login("cache", HOST_URL).as_deref(), Some("ann:one"));
    fixture.refuse("cache", HOST_URL, "ann:one");
    assert_eq!(fixture.login("cache", HOST_URL), None);
}

#[test]
fn a_socket_in_a_folder_others_can_write_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    break_the_cache_program(&fixture.root);
    let folder = fixture.root.join("open");
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o777)).unwrap();
    let socket = folder.join("socket");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let helper = format!("cache --socket {}", socket.display());
    assert_eq!(failure_of(&fixture.source(&[&helper])), CredentialHelperFailure::Failed);
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn cancelling_ends_the_wait_for_a_cache_daemon_at_once() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    break_the_cache_program(&fixture.root);
    std::fs::set_permissions(&fixture.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = fixture.root.join("socket");
    let listener = UnixListener::bind(&socket).unwrap();
    let helper = format!("cache --socket {}", socket.display());
    let source = fixture.source(&[&helper]);
    let guard = source.operation_guard();
    let silent = std::thread::spawn(move || {
        let (client, _) = listener.accept().unwrap();
        drop(guard);
        client
    });
    let started = std::time::Instant::now();
    assert!(source.credential(&request_for(HOST_URL)).is_err());
    assert!(started.elapsed() < Duration::from_secs(3));
    drop(silent.join().unwrap());
}

#[test]
fn a_cache_daemon_that_dribbles_its_answer_has_one_time_limit() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    break_the_cache_program(&fixture.root);
    std::fs::set_permissions(&fixture.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = fixture.root.join("socket");
    let listener = UnixListener::bind(&socket).unwrap();
    std::thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        while client.write_all(b"x").is_ok() {
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    let helper = format!("cache --socket {}", socket.display());
    let started = std::time::Instant::now();
    assert_eq!(failure_of(&fixture.source(&[&helper])), CredentialHelperFailure::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(20));
}

struct CacheDaemon<'a>(&'a Fixture);

impl Drop for CacheDaemon<'_> {
    fn drop(&mut self) {
        test_support::git_output(self.0.worktree(), &["credential-cache", "exit"]);
    }
}

#[test]
fn the_cache_of_git_is_shared() {
    let temp = tempfile::tempdir().unwrap();
    if !isolated_test(temp.path()) {
        return;
    }
    let fixture = Fixture::new(temp.path());
    unsafe { std::env::set_var("XDG_CACHE_HOME", fixture.root.join("cache")) };
    let helper = "cache --timeout 30";
    let daemon = CacheDaemon(&fixture);
    fixture.save(helper, HOST_URL, "ann:one");
    assert_eq!(fixture.git(helper, "fill", HOST_URL, None).as_deref(), Some("ann:one"));
    fixture.git(helper, "approve", OTHER_URL, Some("bob:two"));
    assert_eq!(fixture.login(helper, OTHER_URL).as_deref(), Some("bob:two"));
    fixture.refuse(helper, HOST_URL, "ann:one");
    assert_eq!(fixture.git(helper, "fill", HOST_URL, None), None);
    drop(daemon);
    assert_eq!(fixture.login(helper, OTHER_URL), None);
}
