#![cfg(unix)]

use agents::{ChildCaptureError, ChildCaptureOptions, ChildIoWait, capture_child};
use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);

#[test]
fn child_exit_wakes_while_a_grandchild_keeps_stdout_open() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "sleep 2 & printf ready; exec sleep 0.2"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let wait = ChildIoWait::new(&child).unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut ready = [0; 5];
    stdout.read_exact(&mut ready).unwrap();
    assert_eq!(&ready, b"ready");
    let started = Instant::now();
    wait.wait(&[stdout.as_fd()], &[], LIMIT).unwrap();
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(150));
    assert!(elapsed < Duration::from_secs(1));
    assert!(child.wait().unwrap().success());
}

#[test]
fn pipe_wait_obeys_deadline_without_a_process_event() {
    let (reader, _writer) = UnixStream::pair().unwrap();
    let timeout = Duration::from_millis(30);
    let started = Instant::now();
    ChildIoWait::pipes_only().wait(&[reader.as_fd()], &[], timeout).unwrap();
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
    assert!(matches!(error, ChildCaptureError::TimedOut));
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
        assert!(matches!(error, ChildCaptureError::Cancelled));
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
        max_output_bytes: 64,
        truncate: true,
        timeout: Some(LIMIT),
        drain_timeout: Duration::from_millis(30),
        cancelled: None,
    };
    let started = Instant::now();
    let capture = capture_child(&mut child, options).unwrap();
    assert!(capture.status.success());
    assert_eq!(&capture.stdout.bytes, b"captured");
    assert_eq!(&capture.stderr.bytes, b"diagnostic");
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
    assert!(matches!(error, ChildCaptureError::OutputLimit));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn native_exit_descriptors_close_on_exec() {
    const CHILD_MARKER: &str = "GITVANE_CHILD_IO_DESCRIPTOR_TEST";
    const DESCRIPTOR_LIMIT: i32 = 1024;
    if std::env::var_os(CHILD_MARKER).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "native_exit_descriptors_close_on_exec", "--nocapture"])
            .env(CHILD_MARKER, "1")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        return;
    }
    let mut child = Command::new("/bin/sleep").arg("2").spawn().unwrap();
    let before: Vec<_> = (0..DESCRIPTOR_LIMIT)
        .map(|descriptor| unsafe { libc::fcntl(descriptor, libc::F_GETFD) })
        .collect();
    let wait = ChildIoWait::new(&child).unwrap();
    let opened: Vec<_> = (0..DESCRIPTOR_LIMIT)
        .filter_map(|descriptor| {
            let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFD) };
            (before[descriptor as usize] < 0 && flags >= 0).then_some((descriptor, flags))
        })
        .collect();
    child.kill().unwrap();
    child.wait().unwrap();
    if opened.is_empty() {
        let started = Instant::now();
        wait.wait(&[], &[], LIMIT).unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
    } else {
        assert_eq!(opened.len(), 1);
        assert_ne!(opened[0].1 & libc::FD_CLOEXEC, 0);
    }
}
