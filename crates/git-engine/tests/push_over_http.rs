use crate::common;

use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    time::{Duration, Instant},
};

use common::bare_remote::{BareRemoteFixture, MAIN_REF, TRACKED_FILE};
use git_engine::{CredentialRequest, CredentialSource, GitCredential, PushOutcome, PushRequest};
use shared_errors::{Error, Result, TransportCause};

const CHILD: &str = "GITVANE_PUSH_STALL_TEST_CHILD";
const STALL_TEST: &str =
    "push_over_http::a_push_reports_a_server_that_stops_answering_as_a_stalled_transfer";
const STALL_TIMEOUT_MS: &str = "2000";
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(20);
const STALLED_PUSH_BOUND: Duration = Duration::from_secs(15);
const ACCEPT_POLL: Duration = Duration::from_millis(5);
const MAX_REQUEST_HEADER_BYTES: usize = 8192;
const MAX_CHUNK_SIZE_LINE_BYTES: usize = 32;

struct NoCredentials;

impl CredentialSource for NoCredentials {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential> {
        panic!("plaintext http push must not request credentials")
    }
}

fn packet(body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("{:04x}", body.len() + 4).into_bytes();
    bytes.extend(body);
    bytes
}

fn receive_pack_advertisement_body() -> Vec<u8> {
    let mut body = packet(b"# service=git-receive-pack\n");
    body.extend(b"0000");
    body.extend(packet(
        format!(
            "{} capabilities^{{}}\0report-status delete-refs ofs-delta\n",
            git2::Oid::ZERO_SHA1
        )
        .as_bytes(),
    ));
    body.extend(b"0000");
    body
}

fn advertisement_response(keep_alive: bool) -> Vec<u8> {
    let body = receive_pack_advertisement_body();
    let connection_header = if keep_alive { "" } else { "Connection: close\r\n" };
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-receive-pack-advertisement\r\nContent-Length: {}\r\n{connection_header}\r\n",
        body.len()
    )
    .into_bytes();
    response.extend(body);
    response
}

fn receive_pack_success_response() -> Vec<u8> {
    let mut body = packet(b"unpack ok\n");
    body.extend(packet(b"ok refs/heads/main\n"));
    body.extend(b"0000");
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-git-receive-pack-result\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend(body);
    response
}

fn read_request_headers(stream: &mut TcpStream) -> Vec<u8> {
    let mut headers = Vec::new();
    let mut byte = [0u8; 1];
    while !headers.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("request headers arrive within the read timeout");
        headers.push(byte[0]);
        assert!(headers.len() < MAX_REQUEST_HEADER_BYTES, "request headers exceed the fixture cap");
    }
    headers
}

fn header_is_chunked(headers: &[u8]) -> bool {
    String::from_utf8_lossy(headers).lines().any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.trim().eq_ignore_ascii_case("chunked")
        })
    })
}

fn header_content_length(headers: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(headers).lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            value.trim().parse().ok()
        } else {
            None
        }
    })
}

fn read_chunk_size_line(stream: &mut TcpStream) -> String {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte).expect("chunk size line arrives within the read timeout");
        if byte[0] == b'\n' {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            break;
        }
        line.push(byte[0]);
        assert!(line.len() < MAX_CHUNK_SIZE_LINE_BYTES, "chunk size line exceeds the fixture cap");
    }
    String::from_utf8(line).expect("chunk size line is ascii")
}

fn read_chunked_body(stream: &mut TcpStream) {
    loop {
        let size_line = read_chunk_size_line(stream);
        let size = usize::from_str_radix(size_line.trim(), 16).expect("chunk size line is hex");
        let mut terminator = [0u8; 2];
        if size == 0 {
            stream.read_exact(&mut terminator).expect("final chunk terminator arrives");
            break;
        }
        let mut chunk = vec![0u8; size];
        stream.read_exact(&mut chunk).expect("full chunk body arrives within the read timeout");
        stream.read_exact(&mut terminator).expect("chunk trailing CRLF arrives");
    }
}

fn drain_request_body(stream: &mut TcpStream, headers: &[u8]) {
    if header_is_chunked(headers) {
        read_chunked_body(stream);
    } else if let Some(length) = header_content_length(headers) {
        let mut body = vec![0u8; length];
        stream.read_exact(&mut body).expect("request body arrives within the read timeout");
    }
}

fn accept(listener: &TcpListener) -> (TcpStream, Vec<u8>) {
    let deadline = Instant::now() + SERVER_IO_TIMEOUT;
    let (mut stream, _) = loop {
        match listener.accept() {
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "the client opens no further connection");
                std::thread::sleep(ACCEPT_POLL);
            }
            accepted => break accepted.expect("the client connects"),
        }
    };
    stream.set_nonblocking(false).expect("the connection blocks");
    stream.set_read_timeout(Some(SERVER_IO_TIMEOUT)).expect("read timeout applies");
    stream.set_write_timeout(Some(SERVER_IO_TIMEOUT)).expect("write timeout applies");
    let headers = read_request_headers(&mut stream);
    (stream, headers)
}

fn advertise_and_close(listener: &TcpListener) {
    for keep_alive in [false, true] {
        let (mut stream, headers) = accept(listener);
        assert!(headers.starts_with(b"GET "), "an advertisement is requested first");
        stream
            .write_all(&advertisement_response(keep_alive))
            .expect("advertisement reaches the client");
    }
}

fn push_one_commit(
    name: &str,
    serve: impl FnOnce(TcpListener) + Send + 'static,
) -> Result<PushOutcome> {
    let fixture = BareRemoteFixture::new(name);
    let worktree = fixture.local.workdir().expect("local clone has a worktree");
    common::write_file(worktree, TRACKED_FILE, "pending upload\n");
    let mut index = fixture.local.index().expect("local index opens");
    index.add_path(std::path::Path::new(TRACKED_FILE)).expect("fixture file stages");
    index.write().expect("staged index persists");
    let base = fixture.local.refname_to_id(MAIN_REF).expect("fixture branch resolves");
    common::commit_all(&fixture.local, "pending upload", Some(base));

    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener binds");
    listener.set_nonblocking(true).expect("the listener can be polled");
    let url =
        format!("http://{}/repo.git", listener.local_addr().expect("listener has an address"));
    fixture.local.remote_set_url("origin", &url).expect("remote url updates");
    let server = std::thread::spawn(move || serve(listener));
    let result = git_engine::push_branch(
        worktree.to_str().expect("utf8 path"),
        &PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false },
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    server.join().expect("the fixture server thread does not panic");
    result
}

#[test]
fn a_push_sends_its_pack_after_the_server_closed_the_idle_connection() {
    let outcome = push_one_commit("push-idle-close", |listener| {
        advertise_and_close(&listener);
        let (mut upload, headers) = accept(&listener);
        assert!(headers.starts_with(b"POST "), "the upload opens its own connection");
        drain_request_body(&mut upload, &headers);
        upload.write_all(&receive_pack_success_response()).expect("push result reaches the client");
    })
    .expect("the push succeeds on a new connection");

    assert_eq!(outcome.branch_name, "main");
}

#[test]
fn a_bare_repository_can_push() {
    let fixture = BareRemoteFixture::new("push-from-bare");
    let bare_path = fixture.root().join("bare-source.git");
    let bare = git2::build::RepoBuilder::new()
        .bare(true)
        .clone(fixture.remote.path().to_str().expect("utf8 path"), &bare_path)
        .expect("bare clone succeeds");
    let base = bare.refname_to_id(MAIN_REF).expect("fixture branch resolves");
    let pushed = test_support::commit_child_tree(
        &bare,
        Some(MAIN_REF),
        base,
        &[(TRACKED_FILE, "from the bare repository\n")],
        "bare commit",
        &common::test_signature(),
    );

    git_engine::push_branch(
        bare_path.to_str().expect("utf8 path"),
        &PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false },
        &NoCredentials,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a bare repository pushes");

    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).expect("remote branch resolves"), pushed);
}

#[test]
fn a_push_names_a_server_that_ends_the_upload() {
    let result = push_one_commit("push-ended-upload", |listener| {
        advertise_and_close(&listener);
        drop(accept(&listener));
    });

    assert!(
        matches!(result, Err(Error::Transport { cause: TransportCause::ConnectionClosed, .. })),
        "{result:?}"
    );
}

#[test]
fn a_push_reports_a_server_that_stops_answering_as_a_stalled_transfer() {
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().expect("test binary path is known"))
            .args(["--exact", STALL_TEST, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .expect("the isolated child process runs");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "the child ran the test"
        );
        return;
    }
    unsafe {
        std::env::set_var(git_engine::network_timeouts::SERVER_TIMEOUT_ENV, STALL_TIMEOUT_MS);
        git_engine::network_timeouts::configure_network_timeouts()
            .expect("a short server timeout is a valid override");
    }
    let started = Instant::now();
    let result = push_one_commit("push-stall", |listener| {
        advertise_and_close(&listener);
        let (mut upload, headers) = accept(&listener);
        drain_request_body(&mut upload, &headers);
        let mut end = [0u8; 1];
        let _ = upload.read(&mut end);
    });

    assert!(started.elapsed() < STALLED_PUSH_BOUND, "the no-progress limit was not honoured");
    assert!(
        matches!(result, Err(Error::Transport { cause: TransportCause::StalledTransfer, .. })),
        "{result:?}"
    );
}
