#![cfg(unix)]

#[path = "../src/ssh_session/terminal_resume.rs"]
mod terminal_resume;

use crate::common::terminal_sync::{
    publish, wait_child, wait_child_until, wait_for_file, wait_for_file_until, wait_stopped,
};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, GitEnvironmentPolicy, SshTransport,
    fetch_remote_with_checkpoint,
};
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use shared_errors::Error;
use shared_types::FetchRequest;
use terminal_resume::{
    ChildResume, child_stopped, handoff_process_group, resume_late_terminal_stops,
    resume_terminal_access_stop, resume_terminal_stops, terminal_stops,
};

fn transport_failed() -> Error {
    Error::RemoteTransport { reason: "SSH transport command failed" }
}

const STAGE_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_STAGE";
const ROOT_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_ROOT";
const TEST_NAME: &str = "ssh_terminal_handoff::ssh_grandchild_terminal_access_handoff";
const DRIVE_LATE_SESSION: &str = "drive-late-session";
const DRIVE_LATE_READ: &str = "drive-late-read";
const DRIVE_LATE_STOPPED: &str = "drive-late-stopped";
const TIMEOUT: Duration = Duration::from_secs(5);
const PTY_READ_BYTES: usize = 4096;
const INPUT: &[u8] = b"passphrase\n";
const FETCH_REFSPEC: &str = "+refs/heads/main:refs/remotes/origin/main";
const TEST_REMOTE: &str = "git@example.test:repository.git";
static CONTINUE_EVENT: AtomicI32 = AtomicI32::new(-1);
static CONTINUE_COUNT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn count_continue(_: libc::c_int) {
    CONTINUE_COUNT.fetch_add(1, Ordering::SeqCst);
    let event = [1_u8];
    if unsafe {
        libc::write(CONTINUE_EVENT.load(Ordering::SeqCst), event.as_ptr().cast(), event.len())
    } != 1
    {
        unsafe { libc::_exit(1) };
    }
}

struct ContinueNotification {
    reader: UnixStream,
    _writer: UnixStream,
}

impl ContinueNotification {
    fn new() -> Self {
        let (reader, writer) = UnixStream::pair().unwrap();
        CONTINUE_EVENT.store(writer.as_raw_fd(), Ordering::SeqCst);
        assert_ne!(
            unsafe {
                libc::signal(
                    libc::SIGCONT,
                    count_continue as extern "C" fn(libc::c_int) as libc::sighandler_t,
                )
            },
            libc::SIG_ERR
        );
        Self { reader, _writer: writer }
    }

    fn count(&mut self) -> usize {
        self.reader.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut event = [0_u8];
        self.reader.read_exact(&mut event).unwrap();
        assert_eq!(event, [1]);
        CONTINUE_COUNT.load(Ordering::SeqCst)
    }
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

fn publish_pid(root: &Path, name: &str, pid: u32) {
    publish(&root.join(name), pid.to_string().as_bytes());
}

fn ssh_grandchild(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    let mut continued = ContinueNotification::new();
    let mut terminal = File::open("/dev/tty").unwrap();
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert_eq!(continued.count(), 1);
    publish(&root.join("completed"), b"ready");
}

fn terminal_access_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    let mut continued = ContinueNotification::new();
    let mut grandchild = child_command("stopped-member", root).spawn().unwrap();
    wait_for_file(&root.join("member-ready"));
    let member = Pid::from_raw(grandchild.id() as i32).unwrap();
    wait_stopped(member.as_raw_nonzero().get(), libc::SIGSTOP, false);
    publish(&root.join("terminal-ready"), b"ready");
    let mut terminal = File::open("/dev/tty").unwrap();
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert!(grandchild.wait().unwrap().success());
    std::fs::write(root.join("continue-count"), continued.count().to_string()).unwrap();
}

fn stopped_member(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    let mut continued = ContinueNotification::new();
    publish_pid(root, "member-pid", std::process::id());
    publish(&root.join("member-ready"), b"ready");
    assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) }, 0);
    assert_eq!(continued.count(), 1);
    publish(&root.join("member-resumed"), b"ready");
}

fn terminal_access_session(root: &Path, consume_stop: bool) {
    let terminal = File::open("/dev/tty").unwrap();
    let original_group = unsafe { libc::getpgrp() };
    unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
    let mut command = child_command("terminal-access", root);
    command.process_group(0);
    let child = command.spawn().unwrap();
    wait_for_file(&root.join("terminal-ready"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTTIN, false);
    publish(&root.join("input-ready"), b"ready");
    let member: i32 = std::fs::read_to_string(root.join("member-pid")).unwrap().parse().unwrap();
    let resume = if consume_stop {
        let signal =
            child_stopped(Pid::from_raw(child.id().try_into().unwrap()).unwrap()).unwrap().unwrap();
        assert_eq!(signal, libc::SIGTTIN);
        assert!(waitid(WaitId::Pid(pid), options).unwrap().is_none());
        ChildResume::ObservedStop(signal)
    } else {
        ChildResume::Always
    };
    handoff_process_group(pid, resume, || {
        assert!(process_stopped(member, libc::SIGSTOP));
        let stop = waitid(WaitId::Pid(pid), options).unwrap();
        if consume_stop {
            assert!(stop.is_none());
            let continued = WaitIdOptions::CONTINUED | WaitIdOptions::NOHANG;
            assert!(waitid(WaitId::Pid(pid), continued).unwrap().is_none());
            assert!(process_stop_signal(child.id() as i32).is_some());
        } else {
            assert_eq!(stop.and_then(|status| status.stopping_signal()), Some(libc::SIGTTIN));
        }
        assert!(!root.join("member-resumed").exists());
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
        Ok(())
    })
    .unwrap();
    assert!(wait_child(child).success());
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert_eq!(std::fs::read_to_string(root.join("continue-count")).unwrap(), "1");
    assert!(root.join("member-resumed").exists());
}

fn git_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    let mut grandchild = child_command("ssh", root).spawn().unwrap();
    publish_pid(root, "grandchild-pid", grandchild.id());
    let pid = Pid::from_raw(grandchild.id() as i32).unwrap();
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTTIN, false);
    publish(&root.join("stopped"), b"ready");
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
    assert!(wait_child(git).success());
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
        wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTSTP, false);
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
    assert!(child.try_wait().unwrap().is_none());
    #[cfg(target_os = "macos")]
    assert!(stops.is_empty());
    #[cfg(not(target_os = "macos"))]
    assert!(!stops);
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGTSTP) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTSTP, false);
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
    let child = command.spawn().unwrap();
    wait_for_file(&root.join("late-ready"));
    let pid = Pid::from_raw(child.id() as i32).unwrap();
    handoff_process_group(pid, ChildResume::Always, || {
        assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), child.id() as i32) }, 0);
        Ok(())
    })
    .unwrap();
    assert!(!resume_late_terminal_stops(pid, || panic!("unexpected foreground handoff")).unwrap());
    publish(&root.join("late-stop-now"), b"ready");
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTTIN, true);
    assert!(resume_terminal_access_stop(pid, libc::SIGTTIN, || Ok(())).unwrap());
    assert!(wait_child(child).success());
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), original_group) }, 0);
    assert!(root.join("late-completed").exists());
}

fn late_terminal_stop_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    publish(&root.join("late-ready"), b"ready");
    wait_for_file(&root.join("late-stop-now"));
    assert_eq!(unsafe { libc::raise(libc::SIGTTIN) }, 0);
    publish(&root.join("late-completed"), b"ready");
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
    let mut continued = ContinueNotification::new();
    let mut terminal = File::open("/dev/tty").unwrap();
    publish_pid(root, "drive-late-pid", std::process::id());
    publish(&root.join("drive-late-ready"), b"ready");
    wait_for_file(&root.join(DRIVE_LATE_READ));
    let foreground_group = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
    assert_ne!(foreground_group, -1);
    assert_ne!(foreground_group, unsafe { libc::getpgrp() });
    assert_eq!(CONTINUE_COUNT.load(Ordering::SeqCst), 0);
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    assert_eq!(continued.count(), 1);
    assert_eq!(unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) }, unsafe { libc::getpgrp() });
    publish(&root.join("drive-late-completed"), b"ready");
}

#[cfg(target_os = "macos")]
fn process_stop_signal(pid: i32) -> Option<i32> {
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
    (info.pbi_status == libc::SSTOP).then_some(info.pbi_xstatus as i32)
}

#[cfg(target_os = "linux")]
fn process_stop_signal(pid: i32) -> Option<i32> {
    const STOP_SIGNAL_INDEX: usize = 49;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let mut fields = stat.rsplit_once(") ").unwrap().1.split_whitespace();
    let state = fields.next().unwrap();
    let signal: i32 = fields.nth(STOP_SIGNAL_INDEX - 1).unwrap().parse().unwrap();
    (state == "T").then_some(signal)
}

fn process_stopped(pid: i32, expected_signal: i32) -> bool {
    process_stop_signal(pid) == Some(expected_signal)
}

fn drive_late_terminal_session(root: &Path) {
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    repository.remote("origin", TEST_REMOTE).unwrap();
    let script = root.join("drive-ssh");
    let executable = std::env::current_exe().unwrap();
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n{STAGE_ENV}=drive-late-observer exec '{}' --exact {TEST_NAME} --nocapture 3>&1 1>&2\n",
            executable.display()
        ),
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&script, permissions).unwrap();
    unsafe { std::env::set_var("GIT_SSH_COMMAND", &script) };
    unsafe { std::env::set_var("GIT_SSH_VARIANT", "ssh") };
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
            publish(&root.join(DRIVE_LATE_READ), b"ready");
            wait_for_file(&root.join(DRIVE_LATE_STOPPED));
            assert!(process_stopped(ssh_pid, libc::SIGTTIN));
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
    assert_eq!(unsafe { libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
    assert_eq!(unsafe { libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
    let output = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    let error = unsafe { libc::fcntl(slave, libc::F_DUPFD_CLOEXEC, 0) };
    assert!(output >= 0 && error >= 0);
    let mut command = child_command(stage, root);
    command
        .stdin(unsafe { Stdio::from(File::from_raw_fd(slave)) })
        .stdout(unsafe { Stdio::from(File::from_raw_fd(output)) })
        .stderr(unsafe { Stdio::from(File::from_raw_fd(error)) });
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            rustix::process::ioctl_tiocsctty(std::os::fd::BorrowedFd::borrow_raw(0))?;
            Ok(())
        });
    }
    let deadline = Instant::now() + crate::common::terminal_sync::TIMEOUT;
    let session = command.spawn().unwrap();
    let mut terminal = unsafe { File::from_raw_fd(master) };
    let flags = unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_GETFL) };
    assert_ne!(flags, -1);
    assert_ne!(
        unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
        -1
    );
    wait_for_file_until(&root.join(ready), deadline);
    if let Some(input) = input {
        if stage == DRIVE_LATE_SESSION {
            wait_for_file_until(&root.join(DRIVE_LATE_READ), deadline);
            wait_for_file_until(&root.join(DRIVE_LATE_STOPPED), deadline);
        }
        terminal.write_all(input).unwrap();
    }
    let status = wait_child_until(session, deadline);
    let mut output = Vec::new();
    drain_pty_output(&mut terminal, &mut output);
    assert!(
        status.success(),
        "session child failed: {status}; PTY output: {}",
        String::from_utf8_lossy(&output)
    );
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
        Ok("drive-late-observer") => {
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
            let mut child = child_command("drive-late-ssh", &root).spawn().unwrap();
            wait_stopped(child.id() as i32, libc::SIGTTIN, false);
            publish(&root.join(DRIVE_LATE_STOPPED), b"ready");
            assert!(child.wait().unwrap().success());
            return;
        }
        Ok("drive-late-ssh") => {
            drive_late_ssh_child(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()));
            return;
        }
        Ok("consumed-terminal-access-session") => {
            terminal_access_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()), true);
            return;
        }
        Ok("terminal-access-session") => {
            terminal_access_session(&PathBuf::from(std::env::var(ROOT_ENV).unwrap()), false);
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
            publish(&root.join("idle"), b"ready");
            wait_for_file(&root.join("idle-release"));
            return;
        }
        Ok("holder") => {
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            let mut grandchild = child_command("idle", &root).spawn().unwrap();
            wait_for_file(&root.join("idle"));
            publish_pid(&root, "grandchild-pid", grandchild.id());
            let signal = std::env::var("GITVANE_TEST_MEMBER_STOP").unwrap().parse().unwrap();
            wait_stopped(grandchild.id() as i32, signal, false);
            publish(&root.join("grandchild-stopped"), b"ready");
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
    run_pty_session(temp.path(), "terminal-access-session", "input-ready", Some(INPUT));
}

fn explicitly_stopped_grandchild_stays_stopped(signal: i32) {
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("holder", temp.path());
    command.process_group(0).env("GITVANE_TEST_MEMBER_STOP", signal.to_string());
    let mut holder = command.spawn().unwrap();
    let pid_file = temp.path().join("grandchild-pid");
    wait_for_file(&pid_file);
    let raw_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(raw_pid, signal) }, 0);
    wait_for_file(&temp.path().join("grandchild-stopped"));
    assert!(holder.try_wait().unwrap().is_none());
    let group = Pid::from_raw(holder.id() as i32).unwrap();
    handoff_process_group(group, ChildResume::AfterTerminalAccessStop, || Ok(())).unwrap();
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
    command.process_group(0).env("GITVANE_TEST_MEMBER_STOP", signal.to_string());
    let mut holder = command.spawn().unwrap();
    let pid_file = temp.path().join("grandchild-pid");
    wait_for_file(&pid_file);
    let member: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(member, signal) }, 0);
    wait_for_file(&temp.path().join("grandchild-stopped"));
    let direct = Pid::from_raw(holder.id() as i32).unwrap();
    assert_eq!(unsafe { libc::kill(holder.id() as i32, libc::SIGTTIN) }, 0);
    let options = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    wait_stopped(direct.as_raw_nonzero().get(), libc::SIGTTIN, false);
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
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGSTOP, false);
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
    wait_stopped(pid.as_raw_nonzero().get(), libc::SIGTSTP, false);
    handoff_process_group(pid, ChildResume::AfterTerminalAccessStop, || Ok(())).unwrap();
    let status = waitid(WaitId::Pid(pid), options).unwrap().unwrap();
    assert_eq!(status.stopping_signal(), Some(libc::SIGTSTP));
    handoff_process_group(pid, ChildResume::Always, || Ok(())).unwrap();
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
}

#[test]
fn consumed_terminal_stop_handoff_precedes_group_continue() {
    let temp = tempfile::tempdir().unwrap();
    run_pty_session(temp.path(), "consumed-terminal-access-session", "input-ready", Some(INPUT));
}
