use crate::common;
use crate::subprojects::{remote_repository, submodule_repository};
use crate::tls_server::{identity, read_request, tls_acceptor};

use common::{TRACKED, commit_path, configure_committer};
use std::ffi::OsString;
use std::io::Write;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const PROGRAMS: [&str; 2] = ["git", "git-lfs"];
const EXECUTABLE: u32 = 0o700;
const FAKE_EXIT: i32 = 97;
const CONTROLLER_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";
const SUBMODULE_PATH: &str = "vendor/lib";
const PREFIX: &str = "vendor/tree";
const HOOKS: [&str; 5] = ["pre-commit", "commit-msg", "post-commit", "pre-push", "post-checkout"];
const LFS_CONTENT: &[u8] = b"large file content\n";
const LFS_POINTER_START: &[u8] = b"version https://git-lfs";
const BASIC_ANN_ONE: &str = "Basic YW5uOm9uZQ==";
const SERVER_WAIT: Duration = Duration::from_secs(5);

struct Sandbox {
    root: PathBuf,
    mark: PathBuf,
    path: OsString,
}

impl Sandbox {
    fn new(root: &Path) -> Self {
        let programs = root.join("programs");
        let mark = root.join("started");
        std::fs::create_dir(&programs).unwrap();
        let script = format!("#!/bin/sh\n: > '{}'\nexit {FAKE_EXIT}\n", mark.display());
        for name in PROGRAMS {
            let program = programs.join(name);
            std::fs::write(&program, &script).unwrap();
            let mode = std::fs::Permissions::from_mode(EXECUTABLE);
            std::fs::set_permissions(&program, mode).unwrap();
        }
        let inherited = std::env::var_os("PATH").unwrap();
        let paths = std::iter::once(programs).chain(std::env::split_paths(&inherited));
        let path = std::env::join_paths(paths).unwrap();
        Self { root: root.to_path_buf(), mark, path }
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env("PATH", &self.path)
            .env("HOME", &self.root)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GIT_EXEC_PATH")
            .env_remove(CONTROLLER_ENV)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, self.root.join("app-data"));
        command
    }

    fn gv(&self, repository: &Path, arguments: &[&str]) {
        let output = self
            .command(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(repository)
            .args(arguments)
            .arg("--json")
            .output()
            .unwrap();
        let reply = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{arguments:?}: {reply}");
        assert!(!self.mark.exists(), "{arguments:?} started git or git-lfs");
    }
}

#[test]
fn everyday_work_over_a_local_path_starts_no_git_program() {
    let fixture = common::repository();
    let sandbox = Sandbox::new(&fixture.temp.path().canonicalize().unwrap());
    for name in PROGRAMS {
        let status = sandbox.command(name).status().unwrap();
        assert_eq!(status.code(), Some(FAKE_EXIT));
        std::fs::remove_file(&sandbox.mark).unwrap();
    }
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = sandbox.root.join("remote.git");
    let bare = git2::Repository::init_bare(&bare_path).unwrap();
    bare.set_head(&format!("refs/heads/{branch}")).unwrap();
    fixture.repo.remote("origin", bare_path.to_str().unwrap()).unwrap();
    sandbox.gv(&fixture.path, &["push", "origin", &branch]);

    let clone = sandbox.root.join("clone");
    let cloned = sandbox
        .command(env!("CARGO_BIN_EXE_gv"))
        .args(["clone", "local"])
        .arg(format!("file://{}", bare_path.display()))
        .arg(&clone)
        .args(["--yes", "--json"])
        .output()
        .unwrap();
    assert_eq!(cloned.status.code(), Some(0), "{}", String::from_utf8_lossy(&cloned.stdout));
    let repository = git2::Repository::open(&clone).unwrap();
    configure_committer(&repository);
    let upstream = format!("origin/{branch}");
    let diverge = |name: &str| {
        commit_path(&fixture.repo, &format!("{name}-theirs.txt"), "theirs\n", name);
        sandbox.gv(&fixture.path, &["push", "origin", &branch]);
        std::fs::write(clone.join(format!("{name}-ours.txt")), "ours\n").unwrap();
        sandbox.gv(&clone, &["stage", &format!("{name}-ours.txt")]);
        sandbox.gv(&clone, &["commit", "-m", name]);
        sandbox.gv(&clone, &["fetch", "origin"]);
    };

    diverge("rebased");
    sandbox.gv(&clone, &["status"]);
    sandbox.gv(&clone, &["rebase", "run", &upstream, "--yes"]);
    diverge("merged");
    sandbox.gv(&clone, &["merge", "start", &upstream]);
    std::fs::write(clone.join(TRACKED), "stashed\n").unwrap();
    sandbox.gv(&clone, &["stash", "save"]);
    sandbox.gv(&clone, &["push", "origin", &branch]);

    assert_eq!(std::fs::read(clone.join(TRACKED)).unwrap(), b"one\n");
    assert_eq!(bare.head().unwrap().target(), repository.head().unwrap().target());
    assert!(!sandbox.mark.exists());
}

fn install_hooks(repository: &Path, log: &Path) {
    let hooks = repository.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for name in HOOKS {
        let hook = hooks.join(name);
        let script = format!("#!/bin/sh\necho {name} >> '{}'\n", log.display());
        std::fs::write(&hook, script).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(EXECUTABLE)).unwrap();
    }
}

fn head(repository: &git2::Repository) -> git2::Oid {
    repository.head().unwrap().target().unwrap()
}

#[test]
fn submodules_subtrees_worktrees_tags_undo_and_hooks_start_no_git_program() {
    let fixture = common::repository();
    configure_committer(&fixture.repo);
    let sandbox = Sandbox::new(&fixture.temp.path().canonicalize().unwrap());
    let library = remote_repository();
    let parent = submodule_repository(&library);
    configure_committer(&parent.repo);
    std::fs::remove_dir_all(parent.path.join(SUBMODULE_PATH)).unwrap();
    sandbox.gv(&parent.path, &["submodule", "init", SUBMODULE_PATH]);
    sandbox.gv(&parent.path, &["submodule", "update", SUBMODULE_PATH]);
    assert!(parent.path.join(SUBMODULE_PATH).join(".git").exists());

    let hook_log = sandbox.root.join("hooks-run");
    install_hooks(&fixture.path, &hook_log);
    let bare_path = sandbox.root.join("remote.git");
    git2::Repository::init_bare(&bare_path).unwrap();
    fixture.repo.remote("origin", bare_path.to_str().unwrap()).unwrap();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    let url = library.path.to_str().unwrap();
    sandbox.gv(&fixture.path, &["subtree", "add", PREFIX, url, "HEAD"]);
    commit_path(&library.repo, "added.txt", "added\n", "more library");
    sandbox.gv(&fixture.path, &["subtree", "pull", PREFIX, url, "HEAD"]);
    std::fs::write(fixture.path.join(PREFIX).join("added.txt"), "changed\n").unwrap();
    sandbox.gv(&fixture.path, &["stage", &format!("{PREFIX}/added.txt")]);
    sandbox.gv(&fixture.path, &["commit", "-m", "change the subtree"]);
    let split = sandbox.root.join("split.git");
    git2::Repository::init_bare(&split).unwrap();
    let split = split.to_str().unwrap();
    sandbox.gv(&fixture.path, &["subtree", "push", "--prefix", PREFIX, split, "--branch", "split"]);

    let linked = sandbox.root.join("linked");
    let linked_text = linked.to_str().unwrap();
    sandbox.gv(&fixture.path, &["worktree", "add", linked_text, "-b", "linked"]);
    assert!(linked.join(TRACKED).exists());
    sandbox.gv(&fixture.path, &["worktree", "remove", linked_text]);
    assert!(!linked.exists());

    sandbox.gv(&fixture.path, &["push", "origin", &branch]);
    sandbox.gv(&fixture.path, &["tag", "create", "v1", "-m", "first"]);
    sandbox.gv(&fixture.path, &["push", "origin", "v1"]);
    sandbox.gv(&fixture.path, &["tag", "delete", "v1", "--remote-name", "origin"]);

    let before = head(&fixture.repo);
    std::fs::write(fixture.path.join(TRACKED), "undone\n").unwrap();
    sandbox.gv(&fixture.path, &["stage", TRACKED]);
    sandbox.gv(&fixture.path, &["commit", "-m", "to be undone"]);
    sandbox.gv(&fixture.path, &["undo", "--yes"]);
    assert_eq!(head(&fixture.repo), before);

    let run = std::fs::read_to_string(&hook_log).unwrap();
    for name in HOOKS {
        assert!(run.lines().any(|line| line == name), "{name} did not run: {run}");
    }
}

#[test]
fn an_lfs_file_round_trips_through_the_local_store_without_a_git_program() {
    let fixture = common::repository();
    configure_committer(&fixture.repo);
    let sandbox = Sandbox::new(&fixture.temp.path().canonicalize().unwrap());
    let mut config = fixture.repo.config().unwrap();
    config.set_str("filter.lfs.clean", "git-lfs clean -- %f").unwrap();
    config.set_str("filter.lfs.smudge", "git-lfs smudge -- %f").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let branch = fixture.repo.head().unwrap().shorthand().unwrap().to_owned();
    std::fs::write(fixture.path.join(".gitattributes"), "*.bin filter=lfs -text\n").unwrap();
    sandbox.gv(&fixture.path, &["stage", ".gitattributes"]);
    sandbox.gv(&fixture.path, &["commit", "-m", "track large files"]);
    let start = fixture.repo.head().unwrap().peel_to_commit().unwrap();
    fixture.repo.branch("without", &start, false).unwrap();
    std::fs::write(fixture.path.join("asset.bin"), LFS_CONTENT).unwrap();
    sandbox.gv(&fixture.path, &["stage", "asset.bin"]);
    sandbox.gv(&fixture.path, &["commit", "-m", "add an asset"]);
    let tree = fixture.repo.head().unwrap().peel_to_tree().unwrap();
    let blob = fixture.repo.find_blob(tree.get_name("asset.bin").unwrap().id()).unwrap();
    assert!(blob.content().starts_with(LFS_POINTER_START));
    sandbox.gv(&fixture.path, &["switch", "without"]);
    assert!(!fixture.path.join("asset.bin").exists());
    sandbox.gv(&fixture.path, &["switch", &branch]);
    assert_eq!(std::fs::read(fixture.path.join("asset.bin")).unwrap(), LFS_CONTENT);
}

#[test]
fn a_credential_helper_answers_an_https_fetch_without_a_git_program() {
    let fixture = common::repository();
    let sandbox = Sandbox::new(&fixture.temp.path().canonicalize().unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://localhost:{}/repository.git", listener.local_addr().unwrap().port());
    let (certificate, key) = identity();
    let authority = sandbox.root.join("authority.pem");
    std::fs::write(&authority, certificate.to_pem().unwrap()).unwrap();
    let acceptor = tls_acceptor(&certificate, &key);
    fixture.repo.remote("origin", &url).unwrap();
    let asked = sandbox.root.join("helper-asked");
    let helper = sandbox.root.join("helper");
    let script = format!(
        "#!/bin/sh\ntest \"$1\" = get || exit 0\n: > '{}'\necho username=ann\necho password=one\n",
        asked.display()
    );
    std::fs::write(&helper, script).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(EXECUTABLE)).unwrap();
    let mut config = fixture.repo.config().unwrap();
    config.set_str("credential.helper", helper.to_str().unwrap()).unwrap();
    config.set_str("http.sslCAInfo", authority.to_str().unwrap()).unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = acceptor.accept(stream.unwrap()).unwrap();
            let request = String::from_utf8_lossy(&read_request(&mut stream)).into_owned();
            let signed_in = request.lines().any(|line| line.ends_with(BASIC_ANN_ONE));
            let status = if signed_in {
                sent.send(()).unwrap();
                "404 Not Found"
            } else {
                "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"fixture\""
            };
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    let output = sandbox
        .command(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["fetch", "origin", "--json"])
        .output()
        .unwrap();
    let reply = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success(), "{reply}");
    assert!(
        received.recv_timeout(SERVER_WAIT).is_ok(),
        "the sign-in never reached the server: {reply}"
    );
    assert!(asked.exists());
    assert!(!sandbox.mark.exists());
}
