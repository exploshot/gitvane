#![cfg(not(target_os = "windows"))]

use crate::common;

use common::bare_remote::{BareRemoteFixture, MAIN_REF, TRACKED_FILE};
use git_engine::{CredentialRequest, CredentialSource, FetchRequest, GitCredential, PushRequest};
use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{SslAcceptor, SslMethod},
    x509::{
        X509, X509NameBuilder,
        extension::{BasicConstraints, SubjectAlternativeName},
    },
};
use shared_errors::{Error, Result};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const CHILD: &str = "GITVANE_TLS_TEST_CHILD";
const TOKEN: &str = "tls-fixture-token";
const TIMEOUT: Duration = Duration::from_secs(8);

type Reply = Box<dyn Fn(&[u8]) -> Vec<u8> + Send>;
struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<Vec<u8>>>>,
    connections: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
}
impl Server {
    fn new(cert: &X509, key: &PKey<Private>, replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
        acceptor.set_private_key(key).unwrap();
        acceptor.set_certificate(cert).unwrap();
        acceptor.check_private_key().unwrap();
        let acceptor = acceptor.build();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let (stop2, requests2, connections2) =
            (stop.clone(), requests.clone(), connections.clone());
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + TIMEOUT;
            let mut replies = replies.into_iter();
            while !stop2.load(Ordering::SeqCst) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((stream, _)) => {
                        connections2.fetch_add(1, Ordering::SeqCst);
                        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                        stream.set_write_timeout(Some(TIMEOUT)).unwrap();
                        let Ok(mut tls) = acceptor.accept(stream) else { continue };
                        let request = read_request(&mut tls);
                        if request.is_empty() {
                            continue;
                        }
                        requests2.lock().unwrap().push(request.clone());
                        let reply = replies.next().expect("unexpected extra request");
                        tls.write_all(&reply(&request)).unwrap();
                        tls.flush().unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(error) => panic!("listener: {error}"),
                }
            }
        });
        Self { port, stop, requests, connections, worker: Some(worker) }
    }
    fn url(&self) -> String {
        format!("https://localhost:{}/repo.git", self.port)
    }
    fn observed(&self) -> Vec<Vec<u8>> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let joined = self.worker.take().unwrap().join();
        if !thread::panicking() {
            joined.unwrap();
        }
    }
}
fn read_request(stream: &mut openssl::ssl::SslStream<TcpStream>) -> Vec<u8> {
    let mut data = Vec::new();
    let mut byte = [0];
    while !data.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => return data,
            Ok(_) => data.push(byte[0]),
        }
        assert!(data.len() < 32_768);
    }
    let headers = String::from_utf8(data.clone()).unwrap();
    if headers.to_ascii_lowercase().contains("expect: 100-continue") {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        stream.flush().unwrap();
    }
    if headers.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        loop {
            let size_line = read_line(stream);
            let size_text = std::str::from_utf8(&size_line).unwrap().trim();
            let size = usize::from_str_radix(size_text.split(';').next().unwrap(), 16).unwrap();
            assert!(size <= 1_048_576, "fixture chunk bound");
            if size == 0 {
                while read_line(stream) != b"\r\n" {}
                break;
            }
            let mut body = vec![0; size];
            stream.read_exact(&mut body).unwrap();
            data.extend(body);
            assert_eq!(read_line(stream), b"\r\n");
            assert!(data.len() <= 4_194_304, "fixture request bound");
        }
    } else if let Some(length) = headers.lines().find_map(|line| {
        line.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .map(|value| value.trim().parse::<usize>().unwrap())
    }) {
        assert!(length <= 4_194_304, "fixture request bound");
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        data.extend(body);
    }
    data
}
fn read_line(stream: &mut openssl::ssl::SslStream<TcpStream>) -> Vec<u8> {
    let mut line = Vec::new();
    let mut byte = [0];
    while !line.ends_with(b"\r\n") {
        stream.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
        assert!(line.len() < 32_768, "fixture line bound");
    }
    line
}

fn identity() -> (X509, PKey<Private>) {
    issued_identity("localhost", None)
}
fn issued_identity(
    subject: &str,
    issuer: Option<(&X509, &PKey<Private>)>,
) -> (X509, PKey<Private>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", subject).unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(issuer.map_or(name.as_ref(), |(ca, _)| ca.subject_name())).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    let constraints = if issuer.is_some() {
        BasicConstraints::new().critical().build().unwrap()
    } else {
        BasicConstraints::new().critical().ca().build().unwrap()
    };
    cert.append_extension(constraints).unwrap();
    let san = SubjectAlternativeName::new()
        .dns("localhost")
        .ip("127.0.0.1")
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(san).unwrap();
    cert.sign(issuer.map_or(&key, |(_, signing_key)| signing_key), MessageDigest::sha256())
        .unwrap();
    (cert.build(), key)
}
#[derive(Default)]
struct Credentials(AtomicUsize);
impl CredentialSource for Credentials {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.0.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.remote().host(), "localhost");
        Ok(GitCredential::UserPassPlaintext {
            username: "fixture".into(),
            secret: TOKEN.as_bytes().to_vec().into(),
        })
    }
}
fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let mut result = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
        body.len()
    )
    .into_bytes();
    result.extend(body);
    result
}
fn fixed(bytes: Vec<u8>) -> Reply {
    Box::new(move |_| bytes.clone())
}
fn challenge() -> Reply {
    fixed(response("401 Unauthorized", "WWW-Authenticate: Basic realm=\"fixture\"\r\n", b""))
}
fn redirect(url: String) -> Reply {
    fixed(response("302 Found", &format!("Location: {url}\r\n"), b""))
}
fn fetch(
    fixture: &BareRemoteFixture,
    source: &dyn CredentialSource,
) -> Result<shared_types::FetchOutcome> {
    git_engine::fetch_remote(
        fixture.local.workdir().unwrap().to_str().unwrap(),
        &FetchRequest {
            remote_name: "origin".into(),
            refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
            prune: false,
            download_tags: false,
        },
        source,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}
fn authenticated(request: &[u8]) -> bool {
    String::from_utf8_lossy(request).to_ascii_lowercase().contains("authorization: basic ")
}
fn packet(body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("{:04x}", body.len() + 4).into_bytes();
    bytes.extend(body);
    bytes
}
fn advertisement(oid: git2::Oid) -> Reply {
    let reference = if oid.is_zero() { "capabilities^{}" } else { "refs/heads/main" };
    let mut body = packet(b"# service=git-receive-pack\n");
    body.extend(b"0000");
    body.extend(packet(
        format!("{oid} {reference}\0report-status delete-refs ofs-delta\n").as_bytes(),
    ));
    body.extend(b"0000");
    fixed(response(
        "200 OK",
        "Content-Type: application/x-git-receive-pack-advertisement\r\n",
        &body,
    ))
}

#[test]
fn trusted_tls_transport_regressions() {
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "transport_tls::trusted_tls_transport_regressions", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "TLS child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let (cert, key) = identity();
    let trust = tempfile::tempdir().unwrap();
    let ca = trust.path().join("ca.pem");
    std::fs::write(&ca, cert.to_pem().unwrap()).unwrap();
    unsafe {
        git2::opts::set_ssl_cert_file(&ca).unwrap();
    }
    let mut cases = 0;
    for authenticated_first in [false, true] {
        for same_host in [false, true] {
            let sink = Server::new(&cert, &key, vec![]);
            let target = format!(
                "https://{}:{}/repo.git/info/refs?service=git-upload-pack",
                if same_host { "localhost" } else { "127.0.0.1" },
                sink.port
            );
            let replies = if authenticated_first {
                vec![challenge(), redirect(target)]
            } else {
                vec![redirect(target)]
            };
            let server = Server::new(&cert, &key, replies);
            let fixture = BareRemoteFixture::new("tls-redirect");
            fixture.local.remote_set_url("origin", &server.url()).unwrap();
            let source = Credentials::default();
            let error = fetch(&fixture, &source).unwrap_err();
            assert!(matches!(error, Error::Transport { .. }), "{error}");
            assert!(!error.to_string().contains(TOKEN));
            let requests = server.observed();
            assert_eq!(requests.len(), if authenticated_first { 2 } else { 1 });
            assert!(!authenticated(&requests[0]));
            if authenticated_first {
                assert!(authenticated(&requests[1]));
            }
            assert_eq!(source.0.load(Ordering::SeqCst), usize::from(authenticated_first));
            assert_eq!(sink.connections.load(Ordering::SeqCst), 0);
            assert!(sink.observed().is_empty());
            cases += 1;
        }
    }
    let server = Server::new(&cert, &key, vec![redirect("https://%FF.evil/repo.git".into())]);
    let fixture = BareRemoteFixture::new("tls-nonutf8");
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    let source = Credentials::default();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    assert_eq!(server.observed().len(), 1);
    assert_eq!(source.0.load(Ordering::SeqCst), 0);
    cases += 1;

    let server = Server::new(&cert, &key, vec![challenge()]);
    let fixture = BareRemoteFixture::new("tls-missing-credential");
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    struct Missing;
    impl CredentialSource for Missing {
        fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
            Err(Error::MissingCredential { host: request.remote().host().into(), username: None })
        }
    }
    let error = git_engine::pull_branch(
        fixture.local.workdir().unwrap().to_str().unwrap(),
        &shared_types::PullRequest { policy: shared_types::PullPolicy::FastForwardOnly },
        &Missing,
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    assert!(matches!(error, Error::MissingCredential { .. }));
    assert_eq!(server.observed().len(), 1);
    cases += 1;

    for (malformed_status, absent_branch) in [(false, false), (true, false), (false, true)] {
        let fixture = BareRemoteFixture::new("tls-push-status");
        let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
        common::write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, "local push\n");
        let mut index = fixture.local.index().unwrap();
        index.add_path(std::path::Path::new(TRACKED_FILE)).unwrap();
        index.write().unwrap();
        drop(index);
        common::commit_all(&fixture.local, "push", Some(base));
        let mut body = packet(b"unpack ok\n");
        body.extend(packet(if malformed_status {
            b"ng refs/heads/main \xff\n"
        } else {
            b"ng refs/heads/main non-fast-forward\n"
        }));
        body.extend(b"0000");
        let advertised = if absent_branch { git2::Oid::ZERO_SHA1 } else { base };
        let server = Server::new(
            &cert,
            &key,
            vec![
                advertisement(advertised),
                advertisement(advertised),
                fixed(response(
                    "200 OK",
                    "Content-Type: application/x-git-receive-pack-result\r\n",
                    &body,
                )),
            ],
        );
        fixture.local.remote_set_url("origin", &server.url()).unwrap();
        let error = git_engine::push_branch(
            fixture.local.workdir().unwrap().to_str().unwrap(),
            &PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false },
            &Credentials::default(),
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err();
        if malformed_status {
            assert!(!matches!(error, Error::PushNonFastForward { .. }));
        } else {
            match &error {
                Error::PushNonFastForward { remote_oid, .. } => {
                    assert_eq!(
                        *remote_oid,
                        if absent_branch { None } else { Some(base.to_string()) }
                    );
                }
                error => panic!("expected typed server refusal: {error}"),
            }
        }
        assert!(!error.to_string().contains(TOKEN));
        assert_eq!(server.observed().len(), 3);
        cases += 1;
    }
    let fixture = BareRemoteFixture::new("tls-advertisement-race");
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    common::write_file(fixture.local.workdir().unwrap(), TRACKED_FILE, "local race\n");
    let mut index = fixture.local.index().unwrap();
    index.add_path(std::path::Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    drop(index);
    common::commit_all(&fixture.local, "race", Some(base));
    let advanced = fixture.advance_remote();
    fixture.remote.find_reference(MAIN_REF).unwrap().set_target(base, "reset fixture").unwrap();
    let remote_path = fixture.remote.path().to_path_buf();
    let first_advertisement = advertisement(base);
    let advance_between_connections: Reply = Box::new(move |request| {
        let repo = git2::Repository::open_bare(&remote_path).unwrap();
        repo.find_reference(MAIN_REF).unwrap().set_target(advanced, "concurrent push").unwrap();
        first_advertisement(request)
    });
    let server =
        Server::new(&cert, &key, vec![advance_between_connections, advertisement(advanced)]);
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    let error = git_engine::push_branch(
        fixture.local.workdir().unwrap().to_str().unwrap(),
        &PushRequest { remote_name: "origin".into(), branch_name: "main".into(), force: false },
        &Credentials::default(),
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    match error {
        Error::PushNonFastForward { remote_oid, .. } => {
            assert_eq!(remote_oid, Some(advanced.to_string()))
        }
        error => panic!("expected typed race refusal: {error}"),
    }
    assert_eq!(server.observed().len(), 2);
    assert_eq!(fixture.remote.refname_to_id(MAIN_REF).unwrap(), advanced);
    cases += 1;

    let (untrusted_cert, untrusted_key) = identity();
    let server = Server::new(&untrusted_cert, &untrusted_key, vec![]);
    let fixture = BareRemoteFixture::new("tls-untrusted");
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    let source = Credentials::default();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    assert!(server.observed().is_empty());
    assert_eq!(source.0.load(Ordering::SeqCst), 0);
    cases += 1;

    assert_eq!(cases, 11, "real TLS scenario population");
}

fn ca_fetch_reply(oid: git2::Oid) -> Reply {
    let mut body = packet(b"# service=git-upload-pack\n");
    body.extend(b"0000");
    body.extend(packet(format!("{oid} refs/heads/main\0ofs-delta\n").as_bytes()));
    body.extend(b"0000");
    fixed(response(
        "200 OK",
        "Content-Type: application/x-git-upload-pack-advertisement\r\n",
        &body,
    ))
}

#[test]
fn per_remote_ca_locations_preserve_verification() {
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transport_tls::per_remote_ca_locations_preserve_verification",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("GIT_SSL_CAINFO")
            .env_remove("GIT_SSL_CAPATH")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed;"));
        return;
    }
    let trust = tempfile::tempdir().unwrap();
    let fixture = BareRemoteFixture::new("per-remote-ca");
    let oid = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let (ca, ca_key) = issued_identity("GitVane Test CA", None);
    let (other_ca, other_ca_key) = issued_identity("GitVane Other Test CA", None);
    let (cert, key) = issued_identity("localhost", Some((&ca, &ca_key)));
    let (other_cert, other_key) = issued_identity("localhost", Some((&other_ca, &other_ca_key)));
    let ca_file = trust.path().join("ca.pem");
    let other_file = trust.path().join("other.pem");
    std::fs::write(&ca_file, ca.to_pem().unwrap()).unwrap();
    std::fs::write(&other_file, other_ca.to_pem().unwrap()).unwrap();
    let server = Server::new(&cert, &key, (0..8).map(|_| ca_fetch_reply(oid)).collect());
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    let source = Credentials::default();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    let mut config = fixture.local.config().unwrap();
    config.set_str("http.sslCAInfo", ca_file.to_str().unwrap()).unwrap();
    fetch(&fixture, &source).unwrap();
    config.set_str("http.sslCAInfo", other_file.to_str().unwrap()).unwrap();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    let specific = format!("http.{}.sslCAInfo", server.url());
    config.set_str(&specific, ca_file.to_str().unwrap()).unwrap();
    fetch(&fixture, &source).unwrap();
    let sibling_url = format!("{}-other", server.url());
    fixture.local.remote_set_url("origin", &sibling_url).unwrap();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    config.set_str("http.sslCAInfo", ca_file.to_str().unwrap()).unwrap();
    config.set_str(&specific, other_file.to_str().unwrap()).unwrap();
    fetch(&fixture, &source).unwrap();
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    config.remove(&specific).unwrap();
    config.remove("http.sslCAInfo").unwrap();
    let ca_dir = trust.path().join("certs");
    std::fs::create_dir(&ca_dir).unwrap();
    std::fs::write(ca_dir.join(format!("{:08x}.0", ca.subject_name_hash())), ca.to_pem().unwrap())
        .unwrap();
    let empty_dir = trust.path().join("empty");
    std::fs::create_dir(&empty_dir).unwrap();
    let specific_path = format!("http.{}.sslCAPath", server.url());
    config.set_str("http.sslCAPath", empty_dir.to_str().unwrap()).unwrap();
    config.set_str(&specific_path, ca_dir.to_str().unwrap()).unwrap();
    fetch(&fixture, &source).unwrap();
    config.remove(&specific_path).unwrap();
    config.remove("http.sslCAPath").unwrap();
    config.set_str("http.sslCAInfo", ca_file.to_str().unwrap()).unwrap();
    let other = BareRemoteFixture::new("other-remote-ca");
    let other_oid = other.local.refname_to_id(MAIN_REF).unwrap();
    let other_server =
        Server::new(&other_cert, &other_key, (0..4).map(|_| ca_fetch_reply(other_oid)).collect());
    other.local.remote_set_url("origin", &other_server.url()).unwrap();
    other.local.config().unwrap().set_str("http.sslCAInfo", other_file.to_str().unwrap()).unwrap();
    let start = std::sync::Barrier::new(2);
    let first_path = fixture.local.path();
    let other_path = other.local.path();
    let run = |path: &std::path::Path| {
        let repo = git2::Repository::open(path).unwrap();
        start.wait();
        for _ in 0..3 {
            repo.find_remote("origin").unwrap().fetch(&["refs/heads/main"], None, None).unwrap();
        }
    };
    thread::scope(|scope| {
        let first = scope.spawn(|| run(first_path));
        let second = scope.spawn(|| run(other_path));
        first.join().unwrap();
        second.join().unwrap();
    });
    config.remove("http.sslCAInfo").unwrap();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    config.set_str("http.sslCAInfo", other_file.to_str().unwrap()).unwrap();
    assert!(matches!(fetch(&fixture, &source), Err(Error::Transport { .. })));
    let requests = server.observed();
    assert_eq!(requests.len(), 7);
    assert_eq!(server.connections.load(Ordering::SeqCst), 12);
    assert!(requests.iter().all(|request| {
        String::from_utf8_lossy(request)
            .lines()
            .next()
            .unwrap()
            .ends_with("/info/refs?service=git-upload-pack HTTP/1.1")
    }));
    assert_eq!(other_server.observed().len(), 3);
}

#[test]
fn invalid_ca_locations_are_explicit_errors() {
    let trust = tempfile::tempdir().unwrap();
    let fixture = BareRemoteFixture::new("invalid-ca");
    fixture.local.remote_set_url("origin", "https://localhost:1/repo.git").unwrap();
    let mut config = fixture.local.config().unwrap();
    let empty = trust.path().join("empty.pem");
    std::fs::write(&empty, b"").unwrap();
    let malformed = trust.path().join("malformed.pem");
    std::fs::write(&malformed, b"not a certificate").unwrap();
    let missing = trust.path().join("missing.pem");
    let unreadable = trust.path().join("unreadable.pem");
    std::os::unix::fs::symlink(&unreadable, &unreadable).unwrap();
    assert!(std::fs::read(&unreadable).is_err());
    let mut cases = 0;
    for key in ["http.sslCAInfo", "http.https://localhost:1/repo.git.sslCAInfo"] {
        for path in [
            missing.as_path(),
            unreadable.as_path(),
            empty.as_path(),
            malformed.as_path(),
            trust.path(),
        ] {
            config.set_str(key, path.to_str().unwrap()).unwrap();
            let error = fixture
                .local
                .find_remote("origin")
                .unwrap()
                .fetch(&["refs/heads/main"], None, None)
                .unwrap_err();
            assert_eq!(error.class(), git2::ErrorClass::Ssl, "{error}");
            assert!(error.message().contains(key), "{error}");
            let typed = fetch(&fixture, &Credentials::default()).unwrap_err();
            assert!(matches!(typed, Error::Git { .. }), "{typed}");
            assert!(typed.to_string().contains(key), "{typed}");
            cases += 1;
        }
        config.remove(key).unwrap();
    }
    assert_eq!(cases, 10);
    config.set_str("http.sslCAInfo", "").unwrap();
    let error = fixture
        .local
        .find_remote("origin")
        .unwrap()
        .fetch(&["refs/heads/main"], None, None)
        .unwrap_err();
    assert_eq!(error.class(), git2::ErrorClass::Ssl, "{error}");
    config.remove("http.sslCAInfo").unwrap();
    config.set_bool("http.sslVerify", false).unwrap();
    let (cert, key) = identity();
    let server = Server::new(&cert, &key, vec![]);
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    assert!(matches!(fetch(&fixture, &Credentials::default()), Err(Error::Transport { .. })));
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
    assert!(server.observed().is_empty());
}

#[test]
fn ca_environment_overrides_config() {
    const MODE: &str = "GITVANE_TLS_CA_ENV_MODE";
    if let Some(mode) = std::env::var_os(MODE) {
        let repo =
            git2::Repository::open(std::env::var_os("GITVANE_TLS_CA_REPO").unwrap()).unwrap();
        let mut remote = repo.find_remote("origin").unwrap();
        let native = remote.fetch(&["refs/heads/main"], None, None);
        let result = remote
            .connect_auth_with_checkpoint(
                git2::Direction::Fetch,
                Box::new(git2::RemoteCallbacks::new()),
                git2::ProxyOptions::new(),
                git2::RemoteRedirect::None,
                || true,
            )
            .map(drop);
        assert_eq!(native.is_ok(), result.is_ok());
        if mode == "trusted" {
            result.unwrap();
            let shown = git_engine::show_remote(
                repo.workdir().unwrap().to_str().unwrap(),
                "origin",
                &Credentials::default(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| Ok(()),
            )
            .unwrap();
            assert_eq!(shown.exit_code, 0);
        } else if mode == "untrusted" {
            assert_eq!(result.unwrap_err().code(), git2::ErrorCode::Certificate);
        } else {
            assert_eq!(mode, "invalid");
            let variable = std::env::var("GITVANE_TLS_CA_VARIABLE").unwrap();
            let error = result.unwrap_err();
            assert_eq!(error.class(), git2::ErrorClass::Ssl, "{error}");
            assert!(error.message().contains(&variable), "{error}");
            assert!(!error.message().contains("http.sslCA"), "{error}");
            let typed = git_engine::fetch_remote(
                repo.workdir().unwrap().to_str().unwrap(),
                &FetchRequest {
                    remote_name: "origin".into(),
                    refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
                    prune: false,
                    download_tags: false,
                },
                &Credentials::default(),
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap_err();
            assert!(matches!(typed, Error::Git { .. }), "{typed}");
            assert!(typed.to_string().contains(&variable), "{typed}");
            assert!(!typed.to_string().contains("http.sslCA"), "{typed}");
        }
        return;
    }
    let trust = tempfile::tempdir().unwrap();
    let fixture = BareRemoteFixture::new("ca-environment");
    let oid = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let (ca, ca_key) = issued_identity("GitVane Environment CA", None);
    let (cert, key) = issued_identity("localhost", Some((&ca, &ca_key)));
    let (other_ca, _) = issued_identity("GitVane Wrong Environment CA", None);
    let ca_file = trust.path().join("ca.pem");
    let other_file = trust.path().join("other.pem");
    let ca_dir = trust.path().join("certs");
    let empty_dir = trust.path().join("empty");
    std::fs::write(&ca_file, ca.to_pem().unwrap()).unwrap();
    std::fs::write(&other_file, other_ca.to_pem().unwrap()).unwrap();
    std::fs::create_dir(&ca_dir).unwrap();
    std::fs::create_dir(&empty_dir).unwrap();
    std::fs::write(ca_dir.join(format!("{:08x}.0", ca.subject_name_hash())), ca.to_pem().unwrap())
        .unwrap();
    let server = Server::new(&cert, &key, (0..6).map(|_| ca_fetch_reply(oid)).collect());
    fixture.local.remote_set_url("origin", &server.url()).unwrap();
    let mut config = fixture.local.config().unwrap();
    let mut cases = 0;
    let missing = trust.path().join("missing.pem");
    let empty_path = std::path::PathBuf::new();
    for (variable, key, trusted, untrusted, invalid) in [
        ("GIT_SSL_CAINFO", "sslCAInfo", &ca_file, &other_file, &missing),
        ("GIT_SSL_CAPATH", "sslCAPath", &ca_dir, &empty_dir, &empty_path),
    ] {
        let specific = format!("http.{}.{key}", server.url());
        for (mode, configured, environment) in [
            ("trusted", untrusted, trusted),
            ("untrusted", trusted, untrusted),
            ("invalid", trusted, invalid),
        ] {
            config.set_str(&specific, configured.to_str().unwrap()).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "transport_tls::ca_environment_overrides_config", "--nocapture"])
                .env_remove("GIT_SSL_CAINFO")
                .env_remove("GIT_SSL_CAPATH")
                .env(variable, environment)
                .env(MODE, mode)
                .env("GITVANE_TLS_CA_VARIABLE", variable)
                .env("GITVANE_TLS_CA_REPO", fixture.local.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "CA environment child failed: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            cases += 1;
        }
        config.remove(&specific).unwrap();
    }
    assert_eq!(cases, 6);
    assert_eq!(server.observed().len(), 6);
    assert_eq!(server.connections.load(Ordering::SeqCst), 10);
}

#[test]
fn subtree_ca_file_and_directory_keep_tls_verification() {
    if std::env::var_os(CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "transport_tls::subtree_ca_file_and_directory_keep_tls_verification",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("GIT_SSL_CAINFO", "/untrusted/missing/subtree-secret")
            .env("GIT_SSL_CAPATH", "/untrusted/missing/subtree-secret")
            .env_remove("GIT_SSL_NO_VERIFY")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    let trust = tempfile::tempdir().unwrap();
    let (ca, ca_key) = issued_identity("Subtree CA", None);
    let (cert, key) = issued_identity("localhost", Some((&ca, &ca_key)));
    let ca_file = trust.path().join("ca.pem");
    std::fs::write(&ca_file, ca.to_pem().unwrap()).unwrap();
    let ca_dir = trust.path().join("certs");
    std::fs::create_dir(&ca_dir).unwrap();
    std::fs::write(ca_dir.join(format!("{:08x}.0", ca.subject_name_hash())), ca.to_pem().unwrap())
        .unwrap();
    let settings = [("sslCAInfo", &ca_file), ("sslCAPath", &ca_dir)];
    assert_eq!(settings.len(), 2);
    let mut cases = 0;
    for (setting, location) in settings {
        for scoped in [false, true] {
            let fixture = BareRemoteFixture::new("subtree-ca");
            let oid = fixture.local.refname_to_id(MAIN_REF).unwrap();
            let server = Server::new(&cert, &key, vec![ca_fetch_reply(oid)]);
            fixture.local.remote_set_url("origin", &server.url()).unwrap();
            let path = fixture.local.workdir().unwrap().to_str().unwrap();
            let mut config = fixture.local.config().unwrap();
            config.set_bool("http.sslVerify", false).unwrap();
            assert!(
                git_engine::add_subtree_with_remote(
                    path,
                    &shared_types::SubtreeAddRequest {
                        prefix: "vendor/lib".to_owned(),
                        remote_url: "origin".to_owned(),
                        git_ref: "main".to_owned(),
                        squash: true,
                        configured_remote: None
                    },
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                    &|| Ok(())
                )
                .is_err()
            );
            assert_eq!(server.connections.load(Ordering::SeqCst), 1);
            assert!(server.observed().is_empty());
            let name = if scoped {
                format!("http.{}.{setting}", server.url())
            } else {
                format!("http.{setting}")
            };
            config.set_str(&name, location.to_str().unwrap()).unwrap();
            let entry = git_engine::add_subtree_with_remote(
                path,
                &shared_types::SubtreeAddRequest {
                    prefix: "vendor/lib".to_owned(),
                    remote_url: "origin".to_owned(),
                    git_ref: "main".to_owned(),
                    squash: true,
                    configured_remote: None,
                },
                git_engine::GitEnvironmentPolicy::ScrubInherited,
                &|| Ok(()),
            )
            .unwrap();
            assert_eq!(entry.split_commit.as_deref(), Some(oid.to_string().as_str()));
            let requests = server.observed();
            assert_eq!(requests.len(), 1);
            assert!(!authenticated(&requests[0]));
            let references = fixture
                .local
                .references()
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap();
            assert!(references.len() >= 2);
            assert!(!references.iter().any(|reference| {
                reference.name().unwrap().starts_with("refs/gitvane/subtree-fetch/")
            }));
            cases += 1;
        }
    }
    assert_eq!(cases, 4);
}
