use crate::common;

use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    time::{Duration, Instant},
};

use common::bare_remote::{BareRemoteFixture, MAIN_REF, TRACKED_FILE};
use git_engine::{PushOutcome, PushRequest};
use openssl::ssl::{SslAcceptor, SslStream};
use shared_errors::{Error, Result, TransportCause};

use crate::transport_tls::{
    Credentials, identity, packet, read_headers, read_request, tls_acceptor,
};

const CHILD: &str = "GITVANE_PUSH_STALL_TEST_CHILD";
const STALL_TEST: &str =
    "push_over_http::a_push_reports_a_server_that_stops_answering_as_a_stalled_transfer";
const STALL_TIMEOUT_MS: &str = "2000";
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(20);
const STALLED_PUSH_BOUND: Duration = Duration::from_secs(15);
const ACCEPT_POLL: Duration = Duration::from_millis(5);
const SMALL_CONTENT: &str = "pending upload\n";
const LARGE_FILE_BYTES: usize = 8 * 1024 * 1024;

struct Server {
    listener: TcpListener,
    acceptor: SslAcceptor,
}

impl Server {
    fn accept(&self) -> SslStream<TcpStream> {
        let deadline = Instant::now() + SERVER_IO_TIMEOUT;
        let (stream, _) = loop {
            match self.listener.accept() {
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
        self.acceptor.accept(stream).expect("the client trusts the server")
    }

    fn advertise_and_close(&self) {
        for keep_alive in [false, true] {
            let mut stream = self.accept();
            let request = read_request(&mut stream);
            assert!(request.starts_with(b"GET "), "an advertisement is requested first");
            stream
                .write_all(&advertisement_response(keep_alive))
                .expect("advertisement reaches the client");
        }
    }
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

fn incompressible_text(bytes: usize) -> String {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    (0..bytes)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(b'!' + (state % 90) as u8)
        })
        .collect()
}

fn push_one_commit(
    name: &str,
    content: &str,
    serve: impl FnOnce(Server) + Send + 'static,
) -> Result<PushOutcome> {
    push_one_commit_with_progress(name, content, serve, &|_, _| Ok(()))
}

fn push_one_commit_with_progress(
    name: &str,
    content: &str,
    serve: impl FnOnce(Server) + Send + 'static,
    progress: &dyn Fn(u32, Option<u32>) -> Result<()>,
) -> Result<PushOutcome> {
    let fixture = BareRemoteFixture::new(name);
    let worktree = fixture.local.workdir().expect("local clone has a worktree");
    common::write_file(worktree, TRACKED_FILE, content);
    let mut index = fixture.local.index().expect("local index opens");
    index.add_path(std::path::Path::new(TRACKED_FILE)).expect("fixture file stages");
    index.write().expect("staged index persists");
    let base = fixture.local.refname_to_id(MAIN_REF).expect("fixture branch resolves");
    common::commit_all(&fixture.local, "pending upload", Some(base));

    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener binds");
    listener.set_nonblocking(true).expect("the listener can be polled");
    let port = listener.local_addr().expect("listener has an address").port();
    let url = format!("https://localhost:{port}/repo.git");
    fixture.local.remote_set_url("origin", &url).expect("remote url updates");
    let (certificate, key) = identity();
    let trusted = fixture.root().join("trusted.pem");
    std::fs::write(&trusted, certificate.to_pem().expect("certificate encodes"))
        .expect("the certificate is written");
    fixture
        .local
        .config()
        .and_then(|mut config| {
            config.set_str("http.sslCAInfo", trusted.to_str().expect("utf8 path"))
        })
        .expect("the fixture certificate is trusted");
    let server = Server { listener, acceptor: tls_acceptor(&certificate, &key) };
    let server = std::thread::spawn(move || serve(server));
    let result = git_engine::push_branch_with_progress(
        worktree.to_str().expect("utf8 path"),
        &PushRequest { remote_name: "origin".into(), branch_name: "main".into() },
        &Credentials::default(),
        &|_| Ok(()),
        progress,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );
    assert!(server.join().is_ok(), "the fixture server failed, the push returned {result:?}");
    result
}

#[test]
fn a_push_sends_its_pack_after_the_server_closed_the_idle_connection() {
    let outcome = push_one_commit("push-idle-close", SMALL_CONTENT, |server| {
        server.advertise_and_close();
        let mut upload = server.accept();
        let request = read_request(&mut upload);
        assert!(request.starts_with(b"POST "), "the upload opens its own connection");
        upload.write_all(&receive_pack_success_response()).expect("push result reaches the client");
    })
    .expect("the push succeeds on a new connection");

    assert_eq!(outcome.branch_name, "main");
}

#[test]
fn a_push_reports_upload_progress() {
    let updates = std::cell::RefCell::new(Vec::new());
    push_one_commit_with_progress(
        "push-progress",
        SMALL_CONTENT,
        |server| {
            server.advertise_and_close();
            let mut upload = server.accept();
            assert!(read_request(&mut upload).starts_with(b"POST "));
            upload.write_all(&receive_pack_success_response()).unwrap();
        },
        &|completed, total| {
            updates.borrow_mut().push((completed, total));
            Ok(())
        },
    )
    .unwrap();

    let updates = updates.into_inner();
    assert!(!updates.is_empty());
    let &(completed, total) = updates.last().unwrap();
    assert!(completed > 0);
    assert_eq!(total, Some(completed));
    assert!(
        updates.iter().all(|(completed, total)| total.is_some_and(|total| *completed <= total))
    );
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
        &PushRequest { remote_name: "origin".into(), branch_name: "main".into() },
        &Credentials::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .expect("a bare repository pushes");

    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).expect("remote branch resolves"), pushed);
}

#[test]
fn a_push_names_a_server_that_ends_the_upload() {
    let content = incompressible_text(LARGE_FILE_BYTES);
    let result = push_one_commit("push-ended-upload", &content, |server| {
        server.advertise_and_close();
        let request = read_headers(&mut server.accept());
        assert!(request.starts_with(b"POST "), "the upload reaches the server");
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
    let result = push_one_commit("push-stall", SMALL_CONTENT, |server| {
        server.advertise_and_close();
        let mut upload = server.accept();
        read_request(&mut upload);
        let mut end = [0u8; 1];
        let _ = upload.read(&mut end);
    });

    assert!(started.elapsed() < STALLED_PUSH_BOUND, "the no-progress limit was not honoured");
    assert!(
        matches!(result, Err(Error::Transport { cause: TransportCause::StalledTransfer, .. })),
        "{result:?}"
    );
}
