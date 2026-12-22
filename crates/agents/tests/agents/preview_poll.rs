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
