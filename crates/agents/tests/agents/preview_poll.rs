#[path = "../../src/microvm/preview_poll.rs"]
mod preview_poll;

use std::io::Write;
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use preview_poll::wait_socket;

const DEADLINE: Duration = Duration::from_secs(2);
const WAIT: Duration = Duration::from_millis(20);
const INVALID_DESCRIPTOR: i32 = i32::MAX;

#[test]
fn hangup_releases_wait_and_shutdown_interrupts_idle_accept() {
    let (client, peer) = UnixStream::pair().expect("client socket");
    let (stop, wake) = UnixStream::pair().expect("shutdown socket");
    drop(peer);
    assert!(
        wait_socket(client.as_raw_fd(), &wake, libc::POLLHUP, Some(Instant::now() + DEADLINE))
            .expect("hangup poll")
    );
    let waiter = std::thread::spawn(move || {
        wait_socket(-1, &wake, libc::POLLIN, None).expect("accept interrupted")
    });
    stop.shutdown(Shutdown::Both).expect("signal shutdown");
    let started = Instant::now();
    assert!(!waiter.join().expect("accept joined"));
    assert!(started.elapsed() < DEADLINE);
}

#[test]
fn invalid_descriptor_fails_instead_of_spinning_or_admitting() {
    let (_stop, wake) = UnixStream::pair().expect("shutdown socket");
    assert!(wait_socket(INVALID_DESCRIPTOR, &wake, libc::POLLIN, None).is_err());
}

#[test]
fn capacity_wait_expires_at_deadline_without_consuming_client_input() {
    let (client, mut peer) = UnixStream::pair().expect("client socket");
    let (_stop, wake) = UnixStream::pair().expect("shutdown socket");
    peer.write_all(b"pending request").expect("client input");
    let deadline = Instant::now() + WAIT;
    assert!(
        !wait_socket(client.as_raw_fd(), &wake, libc::POLLHUP, Some(deadline))
            .expect("capacity poll")
    );
    assert!(Instant::now() >= deadline);
}

#[test]
fn interrupted_poll_resumes_until_socket_becomes_ready() {
    extern "C" fn interrupt(_: libc::c_int) {}
    let mut handler: libc::sigaction = unsafe { std::mem::zeroed() };
    handler.sa_sigaction = interrupt as *const () as usize;
    let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::sigaction(libc::SIGUSR1, &handler, &mut previous) }, 0);
    let (client, mut peer) = UnixStream::pair().expect("client socket");
    let (_stop, wake) = UnixStream::pair().expect("shutdown socket");
    let (sender, receiver) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        sender.send(unsafe { libc::pthread_self() }).expect("polling thread");
        wait_socket(client.as_raw_fd(), &wake, libc::POLLIN, Some(Instant::now() + DEADLINE))
    });
    let thread = receiver.recv_timeout(DEADLINE).expect("polling thread received");
    std::thread::sleep(WAIT);
    assert_eq!(unsafe { libc::pthread_kill(thread, libc::SIGUSR1) }, 0);
    std::thread::sleep(WAIT);
    peer.write_all(b"ready").expect("socket ready");
    let result = waiter.join().expect("poll joined");
    assert_eq!(unsafe { libc::sigaction(libc::SIGUSR1, &previous, std::ptr::null_mut()) }, 0);
    assert!(result.expect("interrupted poll retried"));
}
