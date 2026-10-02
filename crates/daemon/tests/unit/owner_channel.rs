use super::*;
use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};
use std::os::unix::net::UnixStream;

#[test]
fn retained_owner_socket_is_close_on_exec_even_when_input_is_not() {
    let (input, _peer) = UnixStream::pair().unwrap();
    fcntl_setfd(&input, FdFlags::empty()).unwrap();
    assert!(!fcntl_getfd(&input).unwrap().contains(FdFlags::CLOEXEC));

    let retained = OwnerChannel::retain(&input).unwrap();

    assert!(fcntl_getfd(&retained).unwrap().contains(FdFlags::CLOEXEC));
    assert!(!fcntl_getfd(&input).unwrap().contains(FdFlags::CLOEXEC));
}
