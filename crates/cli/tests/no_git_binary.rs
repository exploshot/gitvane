use crate::common;

use common::{TRACKED, commit_path, configure_committer};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const PROGRAMS: [&str; 2] = ["git", "git-lfs"];
const EXECUTABLE: u32 = 0o700;
const FAKE_EXIT: i32 = 97;
const CONTROLLER_ENV: &str = "GITVANE_DAEMON_RUNTIME_DIR";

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
