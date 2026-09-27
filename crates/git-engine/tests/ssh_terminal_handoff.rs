#![cfg(unix)]

#[path = "../src/ssh_transport/terminal_resume.rs"]
mod terminal_resume;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use git_engine::{
    fetch_remote_with_checkpoint, CredentialRequest, CredentialSource, GitCredential,
    GitEnvironmentPolicy, SshTransport,
};
use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};
use shared_errors::Error;
use shared_types::FetchRequest;
use terminal_resume::{
    handoff_process_group, resume_late_terminal_stops, resume_terminal_access_stop,
    resume_terminal_stops, terminal_stops, ChildResume,
};

const STAGE_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_STAGE";
const ROOT_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_ROOT";
const TEST_NAME: &str = "ssh_terminal_handoff::ssh_grandchild_terminal_access_handoff";
const DRIVE_LATE_SESSION: &str = "drive-late-session";
const DRIVE_LATE_READ: &str = "drive-late-read";
const DRIVE_LATE_STOPPED: &str = "drive-late-stopped";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const TIMEOUT: Duration = Duration::from_secs(5);
const CHILD_EXIT_TIMEOUT: Duration = Duration::from_secs(3);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const PTY_READ_BYTES: usize = 4096;
const INPUT: &[u8] = b"passphrase\n";
const FETCH_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
const TEST_REMOTE: &str = "git@example.test:repository.git";
static CONTINUE_COUNT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn count_continue(_: libc::c_int) {
    CONTINUE_COUNT.fetch_add(1, Ordering::SeqCst);
}

fn child_command(stage: &str, root: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg(TEST_NAME)
        .arg("--nocapture")
        .env(STAGE_ENV, stage)
        .env(ROOT_ENV, root)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    command
}

fn observed_continue_count() -> usize {
    let deadline = Instant::now() + TIMEOUT;
    while CONTINUE_COUNT.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "continue handler did not run");
        std::thread::sleep(POLL_INTERVAL);
    }
    CONTINUE_COUNT.load(Ordering::SeqCst)
}

fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + TIMEOUT;
    while !path.exists() {
        assert!(Instant::now() < deadline, "missing {}", path.display());
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn publish_pid(root: &Path, name: &str, pid: u32) {
    let destination = root.join(name);
    let pending = destination.with_extension("pending");
    std::fs::write(&pending, pid.to_string()).unwrap();
    std::fs::rename(pending, destination).unwrap();
}

fn ssh_grandchild(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    unsafe {
        libc::signal(
            libc::SIGCONT,
            count_continue as extern "C" fn(libc::c_int) as libc::sighandler_t,
        )
    };
    let mut terminal = File::open("/dev/tty").unwrap();
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert_eq!(observed_continue_count(), 1);
    std::fs::write(root.join("completed"), "ready").unwrap();
}

fn terminal_access_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    unsafe {
        libc::signal(
            libc::SIGCONT,
            count_continue as extern "C" fn(libc::c_int) as libc::sighandler_t,
        )
    };
    let mut grandchild = child_command("stopped-member", root).spawn().unwrap();
    wait_for_file(&root.join("member-ready"));
    let member = Pid::from_raw(grandchild.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = waitid(WaitId::Pid(member), options).unwrap() {
            assert_eq!(status.stopping_signal(), Some(libc::SIGSTOP));
            break;
        }
        assert!(Instant::now() < deadline, "group member did not stop");
        std::thread::yield_now();
    }
    std::fs::write(root.join("terminal-ready"), "ready").unwrap();
    let mut terminal = File::open("/dev/tty").unwrap();
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert!(grandchild.wait().unwrap().success());
    std::fs::write(root.join("continue-count"), CONTINUE_COUNT.load(Ordering::SeqCst).to_string())
        .unwrap();
}

fn stopped_member(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    unsafe {
        libc::signal(
            libc::SIGCONT,
            count_continue as extern "C" fn(libc::c_int) as libc::sighandler_t,
        )
    };
    publish_pid(root, "member-pid", std::process::id());
    std::fs::write(root.join("member-ready"), "ready").unwrap();
    assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) }, 0);
    assert_eq!(observed_continue_count(), 1);
    std::fs::write(root.join("member-resumed"), "ready").unwrap();
}

fn terminal_access_session(root: &Path) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("terminal-access", root);
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&root.join("terminal-ready"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTTIN) {
            break;
        }
        assert!(Instant::now() < deadline, "child did not stop on terminal access");
        std::thread::sleep(POLL_INTERVAL);
    }
    let member: i32 = std::fs::read_to_string(root.join("member-pid")).unwrap().parse().unwrap();
    handoff_process_group(pid, ChildResume::Always, || {
        assert!(process_stopped(member, libc::SIGSTOP));
        let stop = waitid(WaitId::Pid(pid), options).unwrap();
        assert_eq!(stop.and_then(|status| status.stopping_signal()), Some(libc::SIGTTIN));
        assert!(!root.join("member-resumed").exists());
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
        Ok(())
    })
    .unwrap();
    let deadline = Instant::now() + CHILD_EXIT_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "terminal child failed: {status}");
            break;
        }
        if Instant::now() >= deadline {
            assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
            child.wait().unwrap();
            panic!("terminal child did not resume");
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert_eq!(std::fs::read_to_string(root.join("continue-count")).unwrap(), "1");
    assert!(root.join("member-resumed").exists());
}

fn git_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    let mut grandchild = child_command("ssh", root).spawn().unwrap();
    publish_pid(root, "grandchild-pid", grandchild.id());
    let pid = Pid::from_raw(grandchild.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTTIN) {
            break;
        }
        assert!(Instant::now() < deadline, "SSH grandchild did not stop on the tty");
        std::thread::sleep(POLL_INTERVAL);
    }
    std::fs::write(root.join("stopped"), "ready").unwrap();
    assert!(grandchild.wait().unwrap().success());
}

fn session_child(root: &Path) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("git", root);
    command.process_group(0);
    let mut git = command.spawn().unwrap();
    wait_for_file(&root.join("stopped"));
    assert!(git.try_wait().unwrap().is_none());
    let pid = Pid::from_raw(git.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    assert!(waitid(WaitId::Pid(pid), options).unwrap().is_none());
    assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, original_group);
    handoff_process_group(pid, ChildResume::AfterTerminalAccessStop, || {
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), git.id() as i32) }, 0);
        Ok(())
    })
    .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = git.try_wait().unwrap() {
            assert!(status.success(), "git child failed: {status}");
            break;
        }
        if Instant::now() >= deadline {
            unsafe { libc::kill(-(git.id() as i32), libc::SIGKILL) };
            git.wait().unwrap();
            panic!("SSH grandchild stayed stopped after foreground handoff");
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert!(root.join("completed").exists());
}

fn handoff_window_session(root: &Path) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("idle", root);
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&root.join("idle"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    handoff_process_group(pid, ChildResume::Always, || {
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
        assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGTSTP) }, 0);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let status = waitid(WaitId::Pid(pid), options).unwrap();
            if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTSTP) {
                break;
            }
            assert!(Instant::now() < deadline, "child did not stop during handoff");
            std::thread::sleep(POLL_INTERVAL);
        }
        Ok(())
    })
    .unwrap();
    let stopped =
        waitid(WaitId::Pid(pid), options).unwrap().and_then(|status| status.stopping_signal());
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
    assert_eq!(stopped, Some(libc::SIGTSTP));
}

fn post_snapshot_stop_session(root: &Path) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("idle", root);
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&root.join("idle"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    let stops = terminal_stops(pid).unwrap();
    #[cfg(target_os = "macos")]
    assert!(stops.is_empty());
    #[cfg(not(target_os = "macos"))]
    assert!(!stops);
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGTSTP) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTSTP) {
            break;
        }
        assert!(Instant::now() < deadline, "child did not stop after snapshot");
        std::thread::sleep(POLL_INTERVAL);
    }
    resume_terminal_stops(pid, stops).unwrap();
    let stopped =
        waitid(WaitId::Pid(pid), options).unwrap().and_then(|status| status.stopping_signal());
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
    assert_eq!(stopped, Some(libc::SIGTSTP));
}

fn late_terminal_stop_session(root: &Path) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("late-terminal-stop", root);
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&root.join("late-ready"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    handoff_process_group(pid, ChildResume::Always, || {
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
        Ok(())
    })
    .unwrap();
    assert!(!resume_late_terminal_stops(pid, || panic!("unexpected foreground handoff")).unwrap());
    std::fs::write(root.join("late-stop-now"), "ready").unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTTIN) {
            break;
        }
        assert!(Instant::now() < deadline, "late terminal stop was not observed");
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(resume_terminal_access_stop(pid, libc::SIGTTIN, || Ok(())).unwrap());
    let deadline = Instant::now() + CHILD_EXIT_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "late terminal child failed: {status}");
            break;
        }
        assert!(Instant::now() < deadline, "late terminal child stayed stopped");
        std::thread::sleep(POLL_INTERVAL);
    }
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert!(root.join("late-completed").exists());
}

fn late_terminal_stop_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    std::fs::write(root.join("late-ready"), "ready").unwrap();
    wait_for_file(&root.join("late-stop-now"));
    assert_eq!(unsafe { libc::raise(libc::SIGTTIN) }, 0);
    std::fs::write(root.join("late-completed"), "ready").unwrap();
}

struct InteractiveCredential;

impl CredentialSource for InteractiveCredential {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential, Error> {
        panic!("unexpected libgit2 credential request")
    }

    fn interactive_credentials(&self) -> bool {
        true
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport, Error> {
        Ok(SshTransport::UserConfig)
    }
}

fn drive_late_ssh_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    unsafe {
        libc::signal(
            libc::SIGCONT,
            count_continue as extern "C" fn(libc::c_int) as libc::sighandler_t,
        )
    };
    let mut terminal = File::open("/dev/tty").unwrap();
    std::fs::write(root.join("drive-late-pid"), std::process::id().to_string()).unwrap();
    std::fs::write(root.join("drive-late-ready"), "ready").unwrap();
    wait_for_file(&root.join(DRIVE_LATE_READ));
    let foreground_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
    assert_ne!(foreground_group, -1);
    assert_ne!(foreground_group, unsafe { libc::getpgrp() });
    assert_eq!(CONTINUE_COUNT.load(Ordering::SeqCst), 0);
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert_eq!(observed_continue_count(), 1);
    assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, unsafe { libc::getpgrp() });
    std::fs::write(root.join("drive-late-completed"), "ready").unwrap();
}

#[cfg(target_os = "macos")]
fn process_stopped(pid: i32, expected_signal: i32) -> bool {
    let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
    let bytes = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            std::mem::size_of::<libc::proc_bsdinfo>() as i32,
        )
    };
    assert_eq!(bytes, std::mem::size_of::<libc::proc_bsdinfo>() as i32);
    info.pbi_status == libc::SSTOP && info.pbi_xstatus == expected_signal as u32
}

#[cfg(target_os = "linux")]
fn process_stopped(pid: i32, expected_signal: i32) -> bool {
    const STOP_SIGNAL_INDEX: usize = 49;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let mut fields = stat.rsplit_once(") ").unwrap().1.split_whitespace();
    let state = fields.next().unwrap();
    let signal: i32 = fields.nth(STOP_SIGNAL_INDEX - 1).unwrap().parse().unwrap();
    state == "T" && signal == expected_signal
}

fn drive_late_terminal_session(root: &Path) {
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    repository.remote("origin", TEST_REMOTE).unwrap();
    let script = root.join("drive-ssh");
    let executable = std::env::current_exe().unwrap();
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n{STAGE_ENV}=drive-late-ssh exec '{}' --exact {TEST_NAME} --nocapture 3>&1 1>&2\n",
            executable.display()
        ),
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&script, permissions).unwrap();
    std::env::set_var("GIT_SSH_COMMAND", &script);
    std::env::set_var("GIT_SSH_VARIANT", "ssh");
    let terminal = File::open("/dev/tty").unwrap();
    let own_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let triggered = std::cell::Cell::new(false);
    let result = fetch_remote_with_checkpoint(
        repository.workdir().unwrap().to_str().unwrap(),
        &FetchRequest {
            remote_name: "origin".to_owned(),
            refspecs: vec![FETCH_REFSPEC.to_owned()],
            prune: false,
            download_tags: false,
        },
        &InteractiveCredential,
        &|_| {
            let git_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
            assert_ne!(git_group, -1);
            if git_group == own_group || triggered.get() {
                return Ok(());
            }
            wait_for_file(&root.join("drive-late-ready"));
            let ssh_pid: i32 =
                std::fs::read_to_string(root.join("drive-late-pid")).unwrap().parse().unwrap();
            assert_eq!(unsafe { libc::getpgid(ssh_pid) }, git_group);
            assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), own_group) }, 0);
            assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, own_group);
            std::fs::write(root.join(DRIVE_LATE_READ), "ready").unwrap();
            let deadline = Instant::now() + TIMEOUT;
            while !process_stopped(ssh_pid, libc::SIGTTIN) {
                assert!(Instant::now() < deadline, "SSH did not stop on late SIGTTIN");
                std::thread::yield_now();
            }
            std::fs::write(root.join(DRIVE_LATE_STOPPED), "ready").unwrap();
            assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, own_group);
            assert!(!root.join("drive-late-completed").exists());
            triggered.set(true);
            Ok(())
        },
        GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(triggered.get());
    assert!(result.is_err());
    assert!(root.join("drive-late-completed").exists());
    assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, own_group);
}

fn drain_pty_output(terminal: &mut File, output: &mut Vec<u8>) {
    let mut buffer = [0; PTY_READ_BYTES];
    loop {
        match terminal.read(&mut buffer) {
            Ok(0) => return,
            Ok(bytes) => output.extend_from_slice(&buffer[..bytes]),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return,
            Err(error) if error.raw_os_error() == Some(libc::EIO) => return,
            Err(error) => panic!("PTY output unreadable: {error}"),
        }
    }
}

fn run_pty_session(root: &Path, stage: &str, ready: &str, input: Option<&[u8]>) {
    let mut master = -1;
    let mut slave = -1;
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        0
    );
    let output = unsafe { libc::dup(slave) };
    let error = unsafe { libc::dup(slave) };
    assert!(output >= 0 && error >= 0);
    let mut command = child_command(stage, root);
    command
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut session = command.spawn().unwrap();
    let mut terminal = unsafe { File::from_raw_fd(master) };
    let flags = unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_GETFL) };
    assert_ne!(flags, -1);
    assert_ne!(
        unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
        -1
    );
    wait_for_file(&root.join(ready));
    if let Some(input) = input {
        if stage == DRIVE_LATE_SESSION {
            wait_for_file(&root.join(DRIVE_LATE_READ));
            wait_for_file(&root.join(DRIVE_LATE_STOPPED));
        }
        terminal.write_all(input).unwrap();
    }
    let mut output = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        drain_pty_output(&mut terminal, &mut output);
        if let Some(status) = session.try_wait().unwrap() {
            drain_pty_output(&mut terminal, &mut output);
            assert!(
                status.success(),
                "session child failed: {status}; PTY output: {}",
                String::from_utf8_lossy(&output)
            );
            break;
        }
        if Instant::now() >= deadline {
            unsafe { libc::kill(-(session.id() as i32), libc::SIGKILL) };
            session.wait().unwrap();
            panic!("session child did not finish");
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

#[test]
fn ssh_grandchild_terminal_access_handoff() {
    match std::env::var(STAGE_ENV).as_deref() {
        Ok("ssh") => {
            ssh_grandchild(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("git") => {
            git_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("session") => {
            session_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("handoff-window") => {
            handoff_window_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("post-snapshot-stop") => {
            post_snapshot_stop_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("late-terminal-session") => {
            late_terminal_stop_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("late-terminal-stop") => {
            late_terminal_stop_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok(DRIVE_LATE_SESSION) => {
            drive_late_terminal_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("drive-late-ssh") => {
            drive_late_ssh_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("terminal-access-session") => {
            terminal_access_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("terminal-access") => {
            terminal_access_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("stopped-member") => {
            stopped_member(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("idle") => {
            unsafe { libc::signal(libc::SIGTSTP, libc::SIG_DFL) };
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            std::fs::write(root.join("idle"), "ready").unwrap();
            std::thread::sleep(IDLE_TIMEOUT);
            return;
        }
        Ok("holder") => {
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            let mut grandchild = child_command("idle", &root).spawn().unwrap();
            wait_for_file(&root.join("idle"));
            publish_pid(&root, "grandchild-pid", grandchild.id());
            grandchild.wait().unwrap();
            return;
        }
        _ => {}
    }

    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "session", "stopped", Some(INPUT));
}

#[test]
fn ctrl_z_during_foreground_handoff_stays_stopped() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "handoff-window", "idle", None);
}

#[test]
fn ctrl_z_after_stop_snapshot_stays_stopped() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "post-snapshot-stop", "idle", None);
}

#[test]
fn late_terminal_access_stop_after_handoff_resumes() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "late-terminal-session", "late-ready", None);
}

#[test]
fn late_terminal_access_stop_during_drive_resumes() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), DRIVE_LATE_SESSION, "drive-late-ready", Some(INPUT));
}

#[test]
fn terminal_access_stop_before_handoff_resumes_entire_group_once() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "terminal-access-session", "terminal-ready", Some(INPUT));
}

fn explicitly_stopped_grandchild_stays_stopped(signal: i32) {
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("holder", temp.path());
    command.process_group(0);
    let mut holder = command.spawn().unwrap();
    let pid_file = temp.path().join("grandchild-pid");
    wait_for_file(&pid_file);
    let raw_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(raw_pid, signal) }, 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        #[cfg(target_os = "macos")]
        let stopped = {
            let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
            let bytes = unsafe {
                libc::proc_pidinfo(
                    raw_pid,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    std::mem::size_of::<libc::proc_bsdinfo>() as i32,
                )
            };
            assert_eq!(bytes, std::mem::size_of::<libc::proc_bsdinfo>() as i32);
            info.pbi_status == libc::SSTOP && info.pbi_xstatus == signal as u32
        };
        #[cfg(target_os = "linux")]
        let stopped = proc_state(raw_pid) == "T";
        if stopped {
            break;
        }
        assert!(Instant::now() < deadline, "grandchild did not stop");
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(holder.try_wait().unwrap().is_none());
    let group = Pid::from_raw(holder.id() as i32).unwrap();
    handoff_process_group(group, ChildResume::AfterTerminalAccessStop, || Ok(())).unwrap();
    std::thread::sleep(POLL_INTERVAL);
    #[cfg(target_os = "macos")]
    {
        let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
        let bytes = unsafe {
            libc::proc_pidinfo(
                raw_pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                std::mem::size_of::<libc::proc_bsdinfo>() as i32,
            )
        };
        assert_eq!(bytes, std::mem::size_of::<libc::proc_bsdinfo>() as i32);
        assert_eq!(info.pbi_status, libc::SSTOP);
        assert_eq!(info.pbi_xstatus, signal as u32);
    }
    #[cfg(target_os = "linux")]
    assert_eq!(proc_state(raw_pid), "T");
    assert_eq!(unsafe { libc::kill(raw_pid, libc::SIGCONT) }, 0);
    assert_eq!(unsafe { libc::kill(-(holder.id() as i32), libc::SIGKILL) }, 0);
    holder.wait().unwrap();
}

fn direct_terminal_stop_does_not_resume_explicitly_stopped_grandchild(signal: i32) {
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("holder", temp.path());
    command.process_group(0);
    let mut holder = command.spawn().unwrap();
    let pid_file = temp.path().join("grandchild-pid");
    wait_for_file(&pid_file);
    let member: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(member, signal) }, 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
        #[cfg(target_os = "macos")]
        let stopped = {
            let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
            let bytes = unsafe {
                libc::proc_pidinfo(
                    member,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    (&mut info as *mut libc::proc_bsdinfo).cast(),
                    std::mem::size_of::<libc::proc_bsdinfo>() as i32,
                )
            };
            assert_eq!(bytes, std::mem::size_of::<libc::proc_bsdinfo>() as i32);
            info.pbi_status == libc::SSTOP && info.pbi_xstatus == signal as u32
        };
        #[cfg(target_os = "linux")]
        let stopped = proc_state(member) == "T";
        if stopped {
            break;
        }
        assert!(Instant::now() < deadline, "grandchild did not stop");
        std::thread::sleep(POLL_INTERVAL);
    }
    let direct = Pid::from_raw(holder.id() as i32).unwrap();
    assert_eq!(unsafe { libc::kill(holder.id() as i32, libc::SIGTTIN) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(direct), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTTIN) {
            break;
        }
        assert!(Instant::now() < deadline, "direct child did not stop on SIGTTIN");
        std::thread::sleep(POLL_INTERVAL);
    }
    let resumed = resume_terminal_access_stop(direct, libc::SIGTTIN, || {
        panic!("explicit stop must veto foreground handoff")
    })
    .unwrap();
    let direct_stop =
        waitid(WaitId::Pid(direct), options).unwrap().and_then(|status| status.stopping_signal());
    #[cfg(target_os = "linux")]
    let member_stopped = proc_state(member) == "T";
    #[cfg(target_os = "macos")]
    let member_stopped = {
        let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };
        let bytes = unsafe {
            libc::proc_pidinfo(
                member,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                std::mem::size_of::<libc::proc_bsdinfo>() as i32,
            )
        };
        assert_eq!(bytes, std::mem::size_of::<libc::proc_bsdinfo>() as i32);
        info.pbi_status == libc::SSTOP && info.pbi_xstatus == signal as u32
    };
    assert_eq!(unsafe { libc::kill(-(holder.id() as i32), libc::SIGKILL) }, 0);
    holder.wait().unwrap();
    assert!(!resumed);
    assert_eq!(direct_stop, Some(libc::SIGTTIN));
    assert!(member_stopped);
}

#[test]
fn direct_terminal_stop_keeps_sigstop_grandchild_stopped() {
    direct_terminal_stop_does_not_resume_explicitly_stopped_grandchild(libc::SIGSTOP);
}

#[test]
fn direct_terminal_stop_keeps_sigtstp_grandchild_stopped() {
    direct_terminal_stop_does_not_resume_explicitly_stopped_grandchild(libc::SIGTSTP);
}

#[test]
fn explicitly_sigstop_stopped_grandchild_stays_stopped() {
    explicitly_stopped_grandchild_stays_stopped(libc::SIGSTOP);
}

#[test]
fn explicitly_sigtstp_stopped_grandchild_stays_stopped() {
    explicitly_stopped_grandchild_stays_stopped(libc::SIGTSTP);
}

#[cfg(target_os = "linux")]
fn proc_state(pid: i32) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    stat.rsplit_once(") ").unwrap().1.split_whitespace().next().unwrap().to_owned()
}

#[test]
fn explicitly_stopped_direct_child_stays_stopped() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("idle", temp.path());
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&temp.path().join("idle"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGSTOP) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGSTOP) {
            break;
        }
        assert!(Instant::now() < deadline, "child did not stop on SIGSTOP");
        std::thread::sleep(POLL_INTERVAL);
    }
    handoff_process_group(pid, ChildResume::AfterTerminalAccessStop, || Ok(())).unwrap();
    let status = waitid(WaitId::Pid(pid), options).unwrap().unwrap();
    assert_eq!(status.stopping_signal(), Some(libc::SIGSTOP));
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
}

#[test]
fn explicit_job_control_stop_waits_for_shell_resume() {
    if std::env::var(STAGE_ENV).as_deref() == Ok("idle") {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("idle", temp.path());
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    wait_for_file(&temp.path().join("idle"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGTSTP) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let status = waitid(WaitId::Pid(pid), options).unwrap();
        if status.as_ref().and_then(|status| status.stopping_signal()) == Some(libc::SIGTSTP) {
            break;
        }
        assert!(Instant::now() < deadline, "child did not stop on SIGTSTP");
        std::thread::sleep(POLL_INTERVAL);
    }
    handoff_process_group(pid, ChildResume::AfterTerminalAccessStop, || Ok(())).unwrap();
    let status = waitid(WaitId::Pid(pid), options).unwrap().unwrap();
    assert_eq!(status.stopping_signal(), Some(libc::SIGTSTP));
    handoff_process_group(pid, ChildResume::Always, || Ok(())).unwrap();
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
}
