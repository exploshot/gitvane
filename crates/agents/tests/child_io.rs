#![cfg(unix)]

use agents::{ChildCaptureOptions, ChildIoWait, capture_child};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);

#[test]
fn pipe_readiness_and_eof_wake_the_wait() {
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    let task = std::thread::spawn(move || writer.write_all(b"x").unwrap());
    let wait = ChildIoWait::pipes_only();
    wait.wait(&[reader.as_fd()], &[], LIMIT).unwrap();
    let mut byte = [0];
    reader.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"x");
    task.join().unwrap();
    wait.wait(&[reader.as_fd()], &[], LIMIT).unwrap();
    assert_eq!(reader.read(&mut byte).unwrap(), 0);
}

#[test]
fn child_exit_wakes_while_a_grandchild_keeps_stdout_open() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "sleep 2 & printf ready"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let wait = ChildIoWait::new(&child).unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut ready = [0; 5];
    stdout.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready");
    let started = Instant::now();
    loop {
        assert!(started.elapsed() < Duration::from_secs(1));
        wait.wait(&[stdout.as_fd()], &[], LIMIT).unwrap();
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
    }
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn pipe_wait_obeys_deadline_without_a_process_event() {
    let (reader, _writer) = UnixStream::pair().unwrap();
    let timeout = Duration::from_millis(30);
    let started = Instant::now();
    while started.elapsed() < timeout {
        ChildIoWait::pipes_only()
            .wait(&[reader.as_fd()], &[], timeout.saturating_sub(started.elapsed()))
            .unwrap();
    }
    assert!(started.elapsed() >= timeout);
    assert!(started.elapsed() < LIMIT);
}

#[test]
fn capture_times_out_even_after_both_output_pipes_close() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "exec 1>&- 2>&-; exec sleep 2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let options = ChildCaptureOptions {
        input: None,
        max_output_bytes: 32,
        truncate: false,
        timeout: Some(Duration::from_millis(30)),
        drain_timeout: LIMIT,
        cancelled: None,
    };
    let started = Instant::now();
    let error = capture_child(&mut child, options).err().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn cancellation_interrupts_blocked_input_and_keeps_child_unreaped() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut child = Command::new("/bin/sleep")
        .arg("2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(30));
            cancelled.store(true, Ordering::Release);
        });
        let input = vec![b'x'; 1024 * 1024];
        let options = ChildCaptureOptions {
            input: Some(&input),
            max_output_bytes: 32,
            truncate: false,
            timeout: Some(LIMIT),
            drain_timeout: LIMIT,
            cancelled: Some(&cancelled),
        };
        let started = Instant::now();
        let error = capture_child(&mut child, options).err().unwrap();
        assert_eq!(error.kind(), std::io::ErrorKind::Interrupted);
        assert!(started.elapsed() < Duration::from_secs(1));
    });
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn capture_truncates_open_descendant_pipes_at_the_drain_deadline() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "sleep 2 & printf captured; printf diagnostic >&2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let options = ChildCaptureOptions {
        input: None,
        max_output_bytes: 4,
        truncate: true,
        timeout: Some(LIMIT),
        drain_timeout: Duration::from_millis(30),
        cancelled: None,
    };
    let started = Instant::now();
    let capture = capture_child(&mut child, options).unwrap();
    assert!(capture.status.success());
    assert_eq!(&capture.stdout.bytes, b"capt");
    assert_eq!(&capture.stderr.bytes, b"diag");
    assert!(capture.stdout.truncated && capture.stderr.truncated);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn capture_rejects_oversized_output_without_waiting_for_exit() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "printf oversized; exec sleep 2"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let options = ChildCaptureOptions {
        input: None,
        max_output_bytes: 4,
        truncate: false,
        timeout: Some(LIMIT),
        drain_timeout: LIMIT,
        cancelled: None,
    };
    let started = Instant::now();
    let error = capture_child(&mut child, options).err().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);
    assert!(started.elapsed() < Duration::from_secs(1));
}
