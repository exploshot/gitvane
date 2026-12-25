use agents::{HostRelayListener, RepositoryLeaseFence};
use shared_errors::MicroVmSessionId;
use shared_types::agent_runtime::AgentRunId;
use std::io::Write;
use std::os::unix::net::UnixStream;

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
    let _channel = listener.accept().await.expect("listener accepts the first connection");
    connector.join().expect("connector thread completes");
    assert!(
        UnixStream::connect(&socket_path).is_err(),
        "a second connection must be refused once the run's relay socket is retired"
    );
}
