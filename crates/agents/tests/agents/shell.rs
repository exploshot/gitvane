use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use agents::microvm::session::{SHELL_PACKET_BYTES, VmShell, VmShellEvent, VmShellSize};
use shared_errors::{Error, MicroVmSessionId, TerminalError};

const SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(5);
const SHORT_WAIT: Duration = Duration::from_millis(50);
const HEADER_BYTES: usize = 5;
const PASTE_BYTES: usize = 8 * 1024 * 1024;

fn packet(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![kind];
    let length = u32::try_from(payload.len()).expect("packet length");
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

fn session() -> MicroVmSessionId {
    MicroVmSessionId::try_from(SESSION_ID.to_owned()).expect("session")
}

fn guest(replies: &[Vec<u8>]) -> (UnixStream, UnixStream) {
    let (host, mut guest) = UnixStream::pair().expect("stream pair");
    for reply in replies {
        guest.write_all(reply).expect("guest reply");
    }
    (host, guest)
}

fn attach(host: UnixStream, timeout: Duration) -> Result<VmShell, TerminalError> {
    VmShell::attach(Box::new(host), &session(), timeout).map_err(|error| match error {
        Error::Terminal { reason } => reason,
        other => panic!("unexpected error {other}"),
    })
}

fn refusal(replies: &[Vec<u8>]) -> TerminalError {
    let (host, _guest) = guest(replies);
    attach(host, WAIT).err().expect("refused")
}

#[test]
fn a_ready_shell_reports_output_and_its_exit_code() {
    let (host, _guest) =
        guest(&[packet(1, &[]), packet(2, b"$ "), packet(3, &7_i32.to_be_bytes()), packet(5, &[])]);
    let mut shell = attach(host, WAIT).expect("shell");
    assert_eq!(shell.output.next_event().expect("output"), VmShellEvent::Output(b"$ ".to_vec()));
    assert_eq!(shell.output.next_event().expect("exit"), VmShellEvent::Exited(7));
    assert_eq!(shell.output.next_event().expect("ended"), VmShellEvent::RunEnded);
}

#[test]
fn input_and_size_reach_the_guest_in_bounded_packets() {
    let (host, mut guest) = guest(&[packet(1, &[])]);
    let shell = attach(host, WAIT).expect("shell");
    shell.input.send(&vec![b'a'; SHELL_PACKET_BYTES + 1]).expect("input");
    shell.input.resize(VmShellSize { rows: 30, columns: 300 }).expect("resize");
    let mut full = vec![0; HEADER_BYTES + SHELL_PACKET_BYTES];
    guest.read_exact(&mut full).expect("full packet");
    assert_eq!(full[..HEADER_BYTES], packet(1, &[b'a'; SHELL_PACKET_BYTES])[..HEADER_BYTES]);
    let mut rest = vec![0; packet(1, b"a").len() + packet(2, &[0, 30, 1, 44]).len()];
    guest.read_exact(&mut rest).expect("rest");
    assert_eq!(rest, [packet(1, b"a"), packet(2, &[0, 30, 1, 44])].concat());
    shell.input.close().expect("close");
    assert_eq!(guest.read(&mut [0]).expect("end of input"), 0);
}

#[test]
fn an_image_without_a_shell_is_said_so_and_never_waited_on() {
    let (host, guest) = UnixStream::pair().expect("stream pair");
    drop(guest);
    assert_eq!(attach(host, WAIT).err(), Some(TerminalError::NoGuestImageSupport));
    let (silent, _guest) = UnixStream::pair().expect("stream pair");
    assert_eq!(attach(silent, SHORT_WAIT).err(), Some(TerminalError::GuestShellFailed));
}

#[test]
fn closing_frees_a_paste_the_guest_does_not_read() {
    let (host, _guest) = guest(&[packet(1, &[])]);
    let shell = attach(host, WAIT).expect("shell");
    let input = Arc::new(shell.input);
    let pasting = Arc::clone(&input);
    let (finished, outcome) = mpsc::channel();
    std::thread::spawn(move || finished.send(pasting.send(&vec![b'a'; PASTE_BYTES]).is_err()));
    assert!(outcome.recv_timeout(SHORT_WAIT).is_err(), "the paste has to be blocked");
    input.close().expect("close");
    assert!(outcome.recv_timeout(WAIT).expect("the paste ended"));
}

#[test]
fn guest_refusals_keep_their_reason() {
    assert_eq!(refusal(&[packet(4, &[1])]), TerminalError::ShellBusy);
    assert_eq!(refusal(&[packet(4, &[2])]), TerminalError::RunNotReady);
    assert_eq!(refusal(&[packet(4, &[3])]), TerminalError::GuestShellFailed);
}

#[test]
fn a_stream_that_stops_or_breaks_the_protocol_ends_the_shell() {
    let oversized = vec![2, 0xff, 0xff, 0xff, 0xff];
    for reply in [oversized, packet(9, &[])] {
        let (host, _guest) = guest(&[packet(1, &[]), reply]);
        let mut shell = attach(host, WAIT).expect("shell");
        assert!(matches!(shell.output.next_event(), Err(Error::MicroVmRefused { .. })));
    }
    let (host, guest) = guest(&[packet(1, &[])]);
    let mut shell = attach(host, WAIT).expect("shell");
    drop(guest);
    assert!(matches!(
        shell.output.next_event(),
        Err(Error::Terminal { reason: TerminalError::Ended })
    ));
}
