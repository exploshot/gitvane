#![cfg(unix)]

#[path = "../src/ssh_transport/terminal_resume.rs"]
mod terminal_resume;

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};
use terminal_resume::{
    handoff_process_group, resume_process_group, resume_terminal_stops, terminal_stops, ChildResume,
};

const STAGE_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_STAGE";
const ROOT_ENV: &str = "GITVANE_TEST_SSH_HANDOFF_ROOT";
const TEST_NAME: &str = "ssh_grandchild_stopped_on_tty_resumes_after_handoff";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const INPUT: &[u8] = b"passphrase\n";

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

fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + TIMEOUT;
    while !path.exists() {
        assert!(Instant::now() < deadline, "missing {}", path.display());
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn ssh_grandchild(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_DFL) };
    let mut terminal = File::open("/dev/tty").unwrap();
    let mut input = [0; INPUT.len()];
    terminal.read_exact(&mut input).unwrap();
    assert_eq!(input.as_slice(), INPUT);
    std::fs::write(root.join("completed"), "ready").unwrap();
}

fn git_child(root: &Path) {
    unsafe { libc::signal(libc::SIGTTIN, libc::SIG_IGN) };
    let mut grandchild = child_command("ssh", root).spawn().unwrap();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let mut status = 0;
        let result = unsafe {
            libc::waitpid(grandchild.id() as i32, &mut status, libc::WUNTRACED | libc::WNOHANG)
        };
        assert!(result >= 0);
        if result == grandchild.id() as i32 {
            assert!(libc::WIFSTOPPED(status));
            assert_eq!(libc::WSTOPSIG(status), libc::SIGTTIN);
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
    assert_eq!(unsafe { libc::tcsetpgrp(terminal.as_raw_fd(), git.id() as i32) }, 0);
    resume_process_group(pid, ChildResume::AfterTerminalAccessStop).unwrap();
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
    wait_for_file(&root.join(ready));
    if let Some(input) = input {
        terminal.write_all(input).unwrap();
    }
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = session.try_wait().unwrap() {
            assert!(status.success(), "session child failed: {status}");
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
fn ssh_grandchild_stopped_on_tty_resumes_after_handoff() {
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
            std::fs::write(root.join("grandchild-pid"), grandchild.id().to_string()).unwrap();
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

#[cfg(target_os = "macos")]
#[test]
fn explicitly_stopped_grandchild_stays_stopped_during_handoff() {
    let temp = tempfile::tempdir().unwrap();
    let mut command = child_command("holder", temp.path());
    command.process_group(0);
    let mut holder = command.spawn().unwrap();
    let pid_file = temp.path().join("grandchild-pid");
    wait_for_file(&pid_file);
    let raw_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
    assert_eq!(unsafe { libc::kill(raw_pid, libc::SIGSTOP) }, 0);
    let deadline = Instant::now() + TIMEOUT;
    loop {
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
        if info.pbi_status == libc::SSTOP && info.pbi_xstatus == libc::SIGSTOP as u32 {
            break;
        }
        assert!(Instant::now() < deadline, "grandchild did not stop on SIGSTOP");
        std::thread::sleep(POLL_INTERVAL);
    }
    assert!(holder.try_wait().unwrap().is_none());
    let group = Pid::from_raw(holder.id() as i32).unwrap();
    resume_process_group(group, ChildResume::AfterTerminalAccessStop).unwrap();
    std::thread::sleep(POLL_INTERVAL);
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
    assert_eq!(info.pbi_xstatus, libc::SIGSTOP as u32);
    assert_eq!(unsafe { libc::kill(raw_pid, libc::SIGCONT) }, 0);
    assert_eq!(unsafe { libc::kill(-(holder.id() as i32), libc::SIGKILL) }, 0);
    holder.wait().unwrap();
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
    resume_process_group(pid, ChildResume::AfterTerminalAccessStop).unwrap();
    let status = waitid(WaitId::Pid(pid), options).unwrap().unwrap();
    assert_eq!(status.stopping_signal(), Some(libc::SIGTSTP));
    resume_process_group(pid, ChildResume::Always).unwrap();
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) }, 0);
    child.wait().unwrap();
}
