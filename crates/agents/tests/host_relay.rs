use agents::{HostRelayListener, RepositoryLeaseFence, relay_connect_streams};
use shared_errors::MicroVmSessionId;
use shared_types::agent_runtime::AgentRunId;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};

const RELAY_HELLO_NAME: &str = "h";
const RELAY_SOCKET_NAME: &str = "r";
const RELAY_DIRECTORY_MODE: u32 = 0o700;
const RELAY_FILE_MODE: u32 = 0o600;

#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock buffer").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn host_relay_listener_accepts_once_then_refuses_a_second_connection() {
    let run_id = AgentRunId::generate().expect("run id");
    let fence = RepositoryLeaseFence::new(1).expect("fence");
    let session_id = MicroVmSessionId::try_from(run_id.to_hex()).expect("session id");
    let listener = HostRelayListener::open(run_id, fence, session_id).expect("listener opens");
    let socket_path = listener.socket_path();
    let connector_path = socket_path.clone();
    let connector = std::thread::spawn(move || {
        let mut stream = UnixStream::connect(&connector_path).expect("first connection");
        stream.write_all(b"hello\n").expect("write hello line");
    });
    listener.accept().await.expect("listener accepts the first connection");
    connector.join().expect("connector thread completes");
    assert!(
        UnixStream::connect(&socket_path).is_err(),
        "a second connection must be refused once the run's relay socket is retired"
    );
}

#[test]
fn relay_connect_forwards_the_hello_line_and_both_stream_directions() {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(RELAY_DIRECTORY_MODE))
        .tempdir()
        .expect("relay directory");
    let socket_path = directory.path().join(RELAY_SOCKET_NAME);
    let hello_path = directory.path().join(RELAY_HELLO_NAME);
    let hello_text = "relay-hello-nonce";
    std::fs::write(&hello_path, hello_text).expect("write hello file");
    std::fs::set_permissions(&hello_path, std::fs::Permissions::from_mode(RELAY_FILE_MODE))
        .expect("hello file permissions");

    let listener = UnixListener::bind(&socket_path).expect("bind relay socket");
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(RELAY_FILE_MODE))
        .expect("socket permissions");

    let server = std::thread::spawn(move || {
        let (mut connection, _address) = listener.accept().expect("server accepts");
        let mut reader = BufReader::new(connection.try_clone().expect("clone for reading"));
        let mut received_hello = String::new();
        reader.read_line(&mut received_hello).expect("read hello line");
        connection.write_all(b"pong").expect("write server reply");
        let mut forwarded = Vec::new();
        connection.read_to_end(&mut forwarded).expect("read forwarded client bytes");
        (received_hello, forwarded)
    });

    let output = SharedBuffer::default();
    relay_connect_streams(&socket_path, Cursor::new(b"ping".to_vec()), output.clone())
        .expect("relay connects and forwards");

    let (received_hello, forwarded) = server.join().expect("server thread completes");
    assert_eq!(received_hello, format!("{hello_text}\n"));
    assert_eq!(forwarded, b"ping");
    assert_eq!(output.0.lock().expect("lock buffer").as_slice(), b"pong");
    assert!(!hello_path.exists(), "the hello file is consumed exactly once");
}
