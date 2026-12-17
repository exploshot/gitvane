use crate::common;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use common::{bare_remote::BareRemoteFixture, test_signature};
use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, PushDecision, STACK_MAX_NODES,
    SubmissionLeasePushOutcome, decide_submission_lease, lease_push_submission_layer,
    observe_remote_branch_tips,
};
use git2::{Oid, Repository};
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{SslAcceptor, SslMethod, SslStream},
    x509::{
        X509, X509NameBuilder,
        extension::{BasicConstraints, SubjectAlternativeName},
    },
};
use shared_errors::{DispatchPhase, Error, Result, StackRejection};
use shared_types::{StackSubmissionLayer, StackSubmissionRemoteTip};

const ORIGIN: &str = "origin";
const MAIN_REF: &str = "refs/heads/main";
const HEAD_NAME: &str = "HEAD";
const OBJECTS_DIRECTORY: &str = "objects";
const LOCK_SUFFIX: &str = ".lock";
const FOREIGN_LOCK_CONTENT: &str = "held by another writer\n";
const BRANCH_A: &str = "stack-a";
const OTHER_CLONE_DIRECTORY: &str = "other-clone";
const HEADS_PREFIX: &str = "refs/heads/";
const REMOTE_TRACKING_PREFIX: &str = "refs/remotes/";
const PUBLISHED_MESSAGE: &str = "published layer";
const RESTACKED_MESSAGE: &str = "restacked layer";
const FOREIGN_MESSAGE: &str = "work from another clone";
const REF_LOG_MESSAGE: &str = "stack push fixture";
const UNCHANGED_FIXTURE: &str = "stack-push-unchanged";
const ADVANCED_FIXTURE: &str = "stack-push-advanced";
const VALIDATION_FIXTURE: &str = "stack-push-validation";
const ABSENT_FIXTURE: &str = "stack-push-absent";
const CREATE_ONLY_FIXTURE: &str = "stack-push-create-only";
const RESUME_FIXTURE: &str = "stack-push-resume";
const LOCKED_FIXTURE: &str = "stack-push-locked";
const INVALID_BRANCH_NAME: &str = "bad..name";
const LOCAL_PRS_FIXTURE: &str = "stack-push-local-prs";
const LOCAL_PRS_REF: &str = "refs/local-prs/private";
const OBSERVE_EXISTING_FIXTURE: &str = "stack-observe-existing";
const OBSERVE_ABSENT_FIXTURE: &str = "stack-observe-absent";
const LOCAL_DRIFT_FIXTURE: &str = "stack-push-local-drift";
const OBSERVE_INVALID_FIXTURE: &str = "stack-observe-invalid";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_PUSH_FIXTURE: &str = "stack-network-push";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_APPLIED_FIXTURE: &str = "stack-network-applied";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_MISMATCH_FIXTURE: &str = "stack-network-mismatch";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_ABSENT_FIXTURE: &str = "stack-network-absent";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_REFUSED_FIXTURE: &str = "stack-network-refused";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_APPLIED_RACE_FIXTURE: &str = "stack-network-applied-race";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const NETWORK_MISMATCH_RACE_FIXTURE: &str = "stack-network-mismatch-race";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const LOOPBACK_BIND: &str = "127.0.0.1:0";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const LOOPBACK_HOST: &str = "localhost";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const LOOPBACK_ADDRESS: &str = "127.0.0.1";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTPS_SCHEME: &str = "https";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_PATH_PREFIX: &str = "/";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_PATH_SUFFIX: &str = "/";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_REQUEST_LINE_METHODS: [&str; 2] = ["GET", "POST"];
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_CONTENT_LENGTH: &str = "Content-Length";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_TRANSFER_ENCODING: &str = "Transfer-Encoding";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_EXPECT: &str = "Expect";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_CONTENT_TYPE: &str = "Content-Type";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_GIT_PROTOCOL: &str = "Git-Protocol";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_CONNECTION: &str = "Connection";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_STATUS: &str = "Status";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_CHUNKED: &str = "chunked";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_EXPECT_CONTINUE: &str = "100-continue";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_STATUS_OK: &str = "200 OK";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_VERSION: &str = "HTTP/1.1";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_LINE_ENDING: &[u8] = b"\r\n";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_ENDING: &[u8] = b"\r\n\r\n";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_CARRIAGE_RETURN: &[u8] = b"\r";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_LINE_FEED: u8 = b'\n';
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_CONTINUE_RESPONSE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_QUERY_SEPARATOR: char = '?';
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_HEADER_SEPARATOR: char = ':';
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_CHUNK_EXTENSION_SEPARATOR: char = ';';
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_CHUNK_SIZE_RADIX: u32 = 16;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const PATH_TRAVERSAL_SEGMENT: &str = "..";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_COMMAND: &str = "git";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_HTTP_BACKEND: &str = "http-backend";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_RECEIVE_PACK_PATH: &str = "git-receive-pack";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_PROJECT_ROOT: &str = "GIT_PROJECT_ROOT";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_HTTP_EXPORT_ALL: &str = "GIT_HTTP_EXPORT_ALL";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const GIT_HTTP_EXPORT_ENABLED: &str = "1";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REQUEST_METHOD: &str = "REQUEST_METHOD";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const PATH_INFO: &str = "PATH_INFO";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const QUERY_STRING: &str = "QUERY_STRING";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CONTENT_LENGTH: &str = "CONTENT_LENGTH";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REMOTE_ADDR: &str = "REMOTE_ADDR";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CONTENT_TYPE: &str = "CONTENT_TYPE";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_GIT_PROTOCOL: &str = "HTTP_GIT_PROTOCOL";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_CONNECTION_CLOSE: &str = "close";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const SERVER_IO_FAILURE: &str = "smart HTTP listener failed";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CGI_FAILURE: &str = "git http-backend failed";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CGI_MISSING: &str = "git http-backend must be available in the Rust test image";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REMOTE_RACE_REFLOG: &str = "network lease race fixture";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const REMOTE_RACE_OBJECTS_REF: &str = "refs/heads/network-race-objects";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const SERVER_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MAX_HTTP_HEADER_BYTES: usize = 32_768;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MAX_HTTP_BODY_BYTES: usize = 4_194_304;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_RSA_BITS: u32 = 2048;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_VERSION: i32 = 2;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_SERIAL: u32 = 1;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_START_DAYS: u32 = 0;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_END_DAYS: u32 = 1;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_COMMON_NAME: &str = "CN";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const CERT_FILE_NAME: &str = "stack-push-ca.pem";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const HTTP_RECEIVE_PACK: &str = "http.receivepack";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const RECEIVE_DENY_NON_FAST_FORWARDS: &str = "receive.denyNonFastForwards";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
static SERVER_TLS: OnceLock<ServerTls> = OnceLock::new();

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct ServerTls {
    cert: X509,
    key: PKey<Private>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct SmartHttpServer {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
struct RemoteRace {
    branch_ref: String,
    observed_oid: Oid,
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl SmartHttpServer {
    fn start(fixture: &BareRemoteFixture) -> Self {
        Self::start_with_race(fixture, None)
    }

    fn start_with_race(fixture: &BareRemoteFixture, race: Option<RemoteRace>) -> Self {
        let listener = TcpListener::bind(LOOPBACK_BIND).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        fixture.remote.config().unwrap().set_bool(HTTP_RECEIVE_PACK, true).unwrap();
        let tls = server_identity();
        let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
        acceptor.set_private_key(&tls.key).unwrap();
        acceptor.set_certificate(&tls.cert).unwrap();
        acceptor.check_private_key().unwrap();
        let acceptor = acceptor.build();
        let root = fixture.root().to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            let mut race = race;
            while !worker_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream.set_read_timeout(Some(SERVER_IO_TIMEOUT)).unwrap();
                        stream.set_write_timeout(Some(SERVER_IO_TIMEOUT)).unwrap();
                        let mut stream = acceptor.accept(stream).unwrap();
                        serve_smart_http(&mut stream, &root, &mut race);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(SERVER_POLL_INTERVAL);
                    }
                    Err(err) => panic!("{SERVER_IO_FAILURE}: {err}"),
                }
            }
        });
        fixture
            .local
            .remote_set_url(
                ORIGIN,
                &format!(
                    "{HTTPS_SCHEME}://{LOOPBACK_HOST}:{port}{HTTP_PATH_PREFIX}{}{HTTP_PATH_SUFFIX}",
                    common::bare_remote::BARE_DIRECTORY
                ),
            )
            .unwrap();
        Self { stop, worker: Some(worker) }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
impl Drop for SmartHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn server_identity() -> &'static ServerTls {
    SERVER_TLS.get_or_init(|| {
        let tls = create_server_identity();
        let ca_directory = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(ca_directory).unwrap();
        let ca = ca_directory.join(CERT_FILE_NAME);
        std::fs::write(&ca, tls.cert.to_pem().unwrap()).unwrap();
        unsafe {
            git2::opts::set_ssl_cert_file(&ca).unwrap();
        }
        tls
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn create_server_identity() -> ServerTls {
    let key = PKey::from_rsa(Rsa::generate(CERT_RSA_BITS).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text(CERT_COMMON_NAME, LOOPBACK_HOST).unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(CERT_VERSION).unwrap();
    cert.set_serial_number(&BigNum::from_u32(CERT_SERIAL).unwrap().to_asn1_integer().unwrap())
        .unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(CERT_START_DAYS).unwrap()).unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(CERT_END_DAYS).unwrap()).unwrap();
    cert.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    cert.append_extension(
        SubjectAlternativeName::new()
            .dns(LOOPBACK_HOST)
            .build(&cert.x509v3_context(None, None))
            .unwrap(),
    )
    .unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let cert = cert.build();
    ServerTls { cert, key }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn read_http_line(stream: &mut SslStream<TcpStream>) -> Vec<u8> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        stream.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
        assert!(line.len() <= MAX_HTTP_HEADER_BYTES);
        if line.ends_with(HTTP_LINE_ENDING) {
            return line;
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn serve_smart_http(stream: &mut SslStream<TcpStream>, root: &Path, race: &mut Option<RemoteRace>) {
    let request_line = String::from_utf8(read_http_line(stream)).unwrap();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap();
    let target = parts.next().unwrap();
    assert!(HTTP_REQUEST_LINE_METHODS.contains(&method));
    let (path, query) =
        target.split_once(HTTP_QUERY_SEPARATOR).map_or((target, ""), |(path, query)| (path, query));
    let remote_path_prefix =
        format!("{HTTP_PATH_PREFIX}{}{HTTP_PATH_SUFFIX}", common::bare_remote::BARE_DIRECTORY);
    assert!(path.starts_with(&remote_path_prefix));
    assert!(!path.contains(PATH_TRAVERSAL_SEGMENT));
    let mut content_length = None;
    let mut chunked = false;
    let mut expect_continue = false;
    let mut content_type = None;
    let mut git_protocol = None;
    let mut header_bytes = request_line.len();
    loop {
        let line = read_http_line(stream);
        header_bytes += line.len();
        assert!(header_bytes <= MAX_HTTP_HEADER_BYTES);
        if line == HTTP_LINE_ENDING {
            break;
        }
        let line = String::from_utf8(line).unwrap();
        let (name, value) = line.split_once(HTTP_HEADER_SEPARATOR).unwrap();
        let value = value.trim();
        if name.eq_ignore_ascii_case(HTTP_HEADER_CONTENT_LENGTH) {
            content_length = Some(value.parse::<usize>().unwrap());
        } else if name.eq_ignore_ascii_case(HTTP_HEADER_TRANSFER_ENCODING) {
            chunked = value.eq_ignore_ascii_case(HTTP_HEADER_CHUNKED);
        } else if name.eq_ignore_ascii_case(HTTP_HEADER_EXPECT) {
            expect_continue = value.eq_ignore_ascii_case(HTTP_EXPECT_CONTINUE);
        } else if name.eq_ignore_ascii_case(HTTP_HEADER_CONTENT_TYPE) {
            content_type = Some(value.to_string());
        } else if name.eq_ignore_ascii_case(HTTP_HEADER_GIT_PROTOCOL) {
            git_protocol = Some(value.to_string());
        }
    }
    if expect_continue {
        stream.write_all(HTTP_CONTINUE_RESPONSE).unwrap();
        stream.flush().unwrap();
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let line = read_http_line(stream);
            let text = String::from_utf8(line).unwrap();
            let size = usize::from_str_radix(
                text.trim().split(HTTP_CHUNK_EXTENSION_SEPARATOR).next().unwrap(),
                HTTP_CHUNK_SIZE_RADIX,
            )
            .unwrap();
            assert!(body.len() + size <= MAX_HTTP_BODY_BYTES);
            if size == 0 {
                while read_http_line(stream) != HTTP_LINE_ENDING {}
                break;
            }
            let start = body.len();
            body.resize(start + size, 0);
            stream.read_exact(&mut body[start..]).unwrap();
            assert_eq!(read_http_line(stream), HTTP_LINE_ENDING);
        }
    } else if let Some(length) = content_length {
        assert!(length <= MAX_HTTP_BODY_BYTES);
        body.resize(length, 0);
        stream.read_exact(&mut body).unwrap();
    }
    if method == HTTP_REQUEST_LINE_METHODS[1]
        && path.ends_with(GIT_RECEIVE_PACK_PATH)
        && let Some(race) = race.take()
    {
        let remote_path = root.join(common::bare_remote::BARE_DIRECTORY);
        let remote = Repository::open_bare(remote_path).unwrap();
        remote.reference(&race.branch_ref, race.observed_oid, true, REMOTE_RACE_REFLOG).unwrap();
    }
    let mut backend = Command::new(GIT_COMMAND);
    backend
        .arg(GIT_HTTP_BACKEND)
        .env(GIT_PROJECT_ROOT, root)
        .env(GIT_HTTP_EXPORT_ALL, GIT_HTTP_EXPORT_ENABLED)
        .env(REQUEST_METHOD, method)
        .env(PATH_INFO, path)
        .env(QUERY_STRING, query)
        .env(CONTENT_LENGTH, body.len().to_string())
        .env(REMOTE_ADDR, LOOPBACK_ADDRESS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(value) = content_type {
        backend.env(CONTENT_TYPE, value);
    }
    if let Some(value) = git_protocol {
        backend.env(HTTP_GIT_PROTOCOL, value);
    }
    let mut child = backend.spawn().expect(CGI_MISSING);
    child.stdin.take().unwrap().write_all(&body).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{CGI_FAILURE}: {}", String::from_utf8_lossy(&output.stderr));
    let header_end = output
        .stdout
        .windows(HTTP_HEADER_ENDING.len())
        .position(|window| window == HTTP_HEADER_ENDING)
        .unwrap();
    let body_start = header_end + HTTP_HEADER_ENDING.len();
    let cgi_headers = &output.stdout[..header_end];
    let response_body = &output.stdout[body_start..];
    let mut status = HTTP_STATUS_OK;
    let mut response_headers = Vec::new();
    for line in cgi_headers.split(|byte| *byte == HTTP_LINE_FEED) {
        let line = line.strip_suffix(HTTP_CARRIAGE_RETURN).unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let line = std::str::from_utf8(line).unwrap();
        let (name, value) = line.split_once(HTTP_HEADER_SEPARATOR).unwrap();
        let value = value.trim();
        if name.eq_ignore_ascii_case(HTTP_HEADER_STATUS) {
            status = value;
        } else if !name.eq_ignore_ascii_case(HTTP_HEADER_CONTENT_LENGTH)
            && !name.eq_ignore_ascii_case(HTTP_HEADER_TRANSFER_ENCODING)
            && !name.eq_ignore_ascii_case(HTTP_HEADER_CONNECTION)
        {
            response_headers.push((name, value));
        }
    }
    write!(stream, "{HTTP_VERSION} {status}").unwrap();
    stream.write_all(HTTP_LINE_ENDING).unwrap();
    for (name, value) in response_headers {
        write!(stream, "{name}{HTTP_HEADER_SEPARATOR} {value}").unwrap();
        stream.write_all(HTTP_LINE_ENDING).unwrap();
    }
    write!(stream, "{HTTP_HEADER_CONTENT_LENGTH}{HTTP_HEADER_SEPARATOR} {}", response_body.len())
        .unwrap();
    stream.write_all(HTTP_LINE_ENDING).unwrap();
    write!(stream, "{HTTP_HEADER_CONNECTION}{HTTP_HEADER_SEPARATOR} {HTTP_CONNECTION_CLOSE}")
        .unwrap();
    stream.write_all(HTTP_HEADER_ENDING).unwrap();
    stream.write_all(response_body).unwrap();
    stream.flush().unwrap();
}

struct RefusingCredentialSource;

impl CredentialSource for RefusingCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        Err(Error::MissingCredential {
            host: request.remote().host().to_string(),
            username: request.username_from_url().map(str::to_string),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RemoteSnapshot {
    references: BTreeMap<String, String>,
    reflogs: BTreeMap<String, Vec<String>>,
    object_files: BTreeSet<PathBuf>,
}

fn collect_files(directory: &Path, files: &mut BTreeSet<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, files);
        } else {
            files.insert(path);
        }
    }
}

fn remote_snapshot(remote: &Repository) -> RemoteSnapshot {
    let mut references = BTreeMap::new();
    for reference in remote.references().unwrap() {
        let reference = reference.unwrap();
        let target = match reference.target() {
            Some(oid) => oid.to_string(),
            None => reference.symbolic_target().unwrap().unwrap().to_string(),
        };
        references.insert(reference.name().unwrap().to_string(), target);
    }
    let reflogs = references
        .keys()
        .map(String::as_str)
        .chain([HEAD_NAME])
        .map(|name| {
            let entries = remote
                .reflog(name)
                .unwrap()
                .iter()
                .map(|entry| format!("{} {}", entry.id_old(), entry.id_new()))
                .collect();
            (name.to_string(), entries)
        })
        .collect();
    let mut object_files = BTreeSet::new();
    collect_files(&remote.path().join(OBJECTS_DIRECTORY), &mut object_files);
    let snapshot = RemoteSnapshot { references, reflogs, object_files };
    assert!(snapshot.references.contains_key(MAIN_REF), "{snapshot:?}");
    assert!(!snapshot.object_files.is_empty(), "{snapshot:?}");
    snapshot
}

fn branch_ref(branch: &str) -> String {
    format!("{HEADS_PREFIX}{branch}")
}

fn reference_targets(repo: &Repository) -> BTreeMap<String, String> {
    repo.references()
        .unwrap()
        .map(|reference| {
            let reference = reference.unwrap();
            let target = match reference.target() {
                Some(oid) => oid.to_string(),
                None => reference.symbolic_target().unwrap().unwrap().to_string(),
            };
            (reference.name().unwrap().to_string(), target)
        })
        .collect()
}

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn commit_branch(repo: &Repository, branch: &str, parent: Oid, message: &str) -> Oid {
    let parent_commit = repo.find_commit(parent).unwrap();
    let tree = parent_commit.tree().unwrap();
    let signature = test_signature();
    let oid = repo.commit(None, &signature, &signature, message, &tree, &[&parent_commit]).unwrap();
    repo.reference(&branch_ref(branch), oid, true, REF_LOG_MESSAGE).unwrap();
    oid
}

fn main_tip(repo: &Repository) -> Oid {
    repo.refname_to_id(MAIN_REF).unwrap()
}

fn layer(branch: &str, oid: Oid) -> StackSubmissionLayer {
    StackSubmissionLayer {
        branch_name: branch.to_string(),
        tip_oid: oid.to_string(),
        provider_binding: None,
    }
}

fn at(oid: Oid) -> StackSubmissionRemoteTip {
    StackSubmissionRemoteTip::AtOid { oid: oid.to_string() }
}

fn push(
    fixture: &BareRemoteFixture,
    branch: &str,
    oid: Oid,
    fence: StackSubmissionRemoteTip,
) -> Result<SubmissionLeasePushOutcome> {
    lease_push_submission_layer(
        repo_path(fixture),
        ORIGIN,
        &layer(branch, oid),
        &fence,
        &RefusingCredentialSource,
    )
}

fn publish(fixture: &BareRemoteFixture, branches: &[&str]) -> Vec<Oid> {
    assert!(!branches.is_empty());
    let base = main_tip(&fixture.local);
    branches
        .iter()
        .map(|branch| {
            let oid = commit_branch(&fixture.local, branch, base, PUBLISHED_MESSAGE);
            assert_eq!(
                push(fixture, branch, oid, StackSubmissionRemoteTip::Absent).unwrap(),
                SubmissionLeasePushOutcome::Pushed
            );
            oid
        })
        .collect()
}

fn restack(fixture: &BareRemoteFixture, branch: &str) -> Oid {
    commit_branch(&fixture.local, branch, main_tip(&fixture.local), RESTACKED_MESSAGE)
}

fn advance_from_other_clone(fixture: &BareRemoteFixture, branch: &str) -> Oid {
    let other = Repository::clone(
        fixture.remote.path().to_str().unwrap(),
        fixture.root().join(OTHER_CLONE_DIRECTORY),
    )
    .unwrap();
    let tracked =
        other.refname_to_id(&format!("{REMOTE_TRACKING_PREFIX}{ORIGIN}/{branch}")).unwrap();
    let advanced = commit_branch(&other, branch, tracked, FOREIGN_MESSAGE);
    let refspec = format!("{}:{}", branch_ref(branch), branch_ref(branch));
    other.find_remote(ORIGIN).unwrap().push(&[refspec.as_str()], None).unwrap();
    advanced
}

fn rejected_tips(outcome: SubmissionLeasePushOutcome) -> (Option<Oid>, Option<Oid>) {
    match outcome {
        SubmissionLeasePushOutcome::Rejected { expected_remote_oid, observed_remote_oid } => {
            (expected_remote_oid, observed_remote_oid)
        }
        other => panic!("expected rejected lease, got {other:?}"),
    }
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_lease_push_updates_the_remote_branch() {
    let fixture = BareRemoteFixture::new(NETWORK_PUSH_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let oid = commit_branch(&fixture.local, BRANCH_A, main_tip(&fixture.local), PUBLISHED_MESSAGE);
    assert_eq!(
        push(&fixture, BRANCH_A, oid, StackSubmissionRemoteTip::Absent).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), oid);
    assert!(fixture.remote.find_commit(oid).is_ok());
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_lease_push_reports_already_applied_without_rewriting() {
    let fixture = BareRemoteFixture::new(NETWORK_APPLIED_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let oid = commit_branch(&fixture.local, BRANCH_A, main_tip(&fixture.local), PUBLISHED_MESSAGE);
    assert_eq!(
        push(&fixture, BRANCH_A, oid, StackSubmissionRemoteTip::Absent).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    let before = reference_targets(&fixture.remote);
    assert!(before.contains_key(MAIN_REF));
    assert!(before.contains_key(&branch_ref(BRANCH_A)));
    assert_eq!(
        push(&fixture, BRANCH_A, oid, StackSubmissionRemoteTip::Absent).unwrap(),
        SubmissionLeasePushOutcome::AlreadyApplied
    );
    assert_eq!(reference_targets(&fixture.remote), before);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_lease_push_reports_the_observed_oid_after_a_remote_advance() {
    let fixture = BareRemoteFixture::new(NETWORK_MISMATCH_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tips(push(&fixture, BRANCH_A, restacked, at(previous)).unwrap()),
        (Some(previous), Some(foreign))
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_lease_push_refuses_an_absent_remote_ref_with_optional_tips() {
    let fixture = BareRemoteFixture::new(NETWORK_ABSENT_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let before = reference_targets(&fixture.remote);
    assert!(!before.is_empty());
    assert_eq!(
        rejected_tips(push(&fixture, BRANCH_A, local, at(base)).unwrap()),
        (Some(base), None)
    );
    assert_eq!(reference_targets(&fixture.remote), before);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_lease_push_reports_a_remote_refusal() {
    let fixture = BareRemoteFixture::new(NETWORK_REFUSED_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    fixture.remote.config().unwrap().set_bool(RECEIVE_DENY_NON_FAST_FORWARDS, true).unwrap();
    let restacked = restack(&fixture, BRANCH_A);
    assert!(!fixture.local.graph_descendant_of(restacked, previous).unwrap());
    let outcome = push(&fixture, BRANCH_A, restacked, at(previous));
    assert!(matches!(outcome, Err(Error::Dispatch { phase: DispatchPhase::PostSend, source })
        if matches!(&*source, Error::PushRejected { remote_name, rejections }
            if remote_name == ORIGIN && !rejections.is_empty()
                && rejections.iter().all(|rejection| rejection.ref_name == branch_ref(BRANCH_A)))));
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), previous);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_refusal_after_remote_applied_the_local_oid_reports_already_applied() {
    let fixture = BareRemoteFixture::new(NETWORK_APPLIED_RACE_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let local_oid = restack(&fixture, BRANCH_A);
    let object_refspec = format!("{local_oid}:{REMOTE_RACE_OBJECTS_REF}");
    fixture.local.find_remote(ORIGIN).unwrap().push(&[object_refspec.as_str()], None).unwrap();
    fixture.remote.find_reference(REMOTE_RACE_OBJECTS_REF).unwrap().delete().unwrap();
    let _server = SmartHttpServer::start_with_race(
        &fixture,
        Some(RemoteRace { branch_ref: branch_ref(BRANCH_A), observed_oid: local_oid }),
    );
    assert_eq!(
        push(&fixture, BRANCH_A, local_oid, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::AlreadyApplied
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), local_oid);
}

#[test]
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn network_refusal_after_a_different_remote_advance_reports_the_observed_oid() {
    let fixture = BareRemoteFixture::new(NETWORK_MISMATCH_RACE_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    fixture.remote.reference(&branch_ref(BRANCH_A), previous, true, REMOTE_RACE_REFLOG).unwrap();
    let local_oid = restack(&fixture, BRANCH_A);
    let _server = SmartHttpServer::start_with_race(
        &fixture,
        Some(RemoteRace { branch_ref: branch_ref(BRANCH_A), observed_oid: foreign }),
    );
    assert_eq!(
        rejected_tips(push(&fixture, BRANCH_A, local_oid, at(previous)).unwrap()),
        (Some(previous), Some(foreign))
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn unchanged_remote_accepts_a_restacked_non_fast_forward_lease_push() {
    let fixture = BareRemoteFixture::new(UNCHANGED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_ne!(restacked, previous);
    assert!(!fixture.local.graph_descendant_of(restacked, previous).unwrap());
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), restacked);
    assert!(fixture.remote.find_commit(restacked).is_ok());
}

#[test]
fn remote_advanced_by_another_clone_rejects_with_expected_and_observed_oids() {
    let fixture = BareRemoteFixture::new(ADVANCED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tips(push(&fixture, BRANCH_A, restacked, at(previous)).unwrap()),
        (Some(previous), Some(foreign))
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn expecting_a_tip_the_remote_does_not_have_rejects_with_the_remote_observed_absent() {
    let fixture = BareRemoteFixture::new(ABSENT_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    assert_eq!(
        rejected_tips(push(&fixture, BRANCH_A, local, at(base)).unwrap()),
        (Some(base), None)
    );
    assert!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn create_only_lease_rejects_when_the_remote_branch_already_exists() {
    let fixture = BareRemoteFixture::new(CREATE_ONLY_FIXTURE);
    let existing = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tips(
            push(&fixture, BRANCH_A, restacked, StackSubmissionRemoteTip::Absent).unwrap()
        ),
        (None, Some(existing))
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), existing);
}

#[test]
fn resuming_an_already_applied_lease_reports_already_applied_without_rewriting_the_remote() {
    let fixture = BareRemoteFixture::new(RESUME_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    let before = remote_snapshot(&fixture.remote);
    assert_eq!(
        push(&fixture, BRANCH_A, restacked, at(previous)).unwrap(),
        SubmissionLeasePushOutcome::AlreadyApplied
    );
    assert_eq!(remote_snapshot(&fixture.remote), before);
}

#[test]
fn held_remote_ref_lock_refuses_the_lease_and_leaves_the_remote_untouched() {
    let fixture = BareRemoteFixture::new(LOCKED_FIXTURE);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    let lock_path = fixture.remote.path().join(format!("{}{LOCK_SUFFIX}", branch_ref(BRANCH_A)));
    std::fs::write(&lock_path, FOREIGN_LOCK_CONTENT).unwrap();
    let before = remote_snapshot(&fixture.remote);
    let refused = push(&fixture, BRANCH_A, restacked, at(previous));
    assert!(
        matches!(
            &refused,
            Err(Error::Dispatch { phase: DispatchPhase::PreSend, source })
                if matches!(**source, Error::GitContention { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(remote_snapshot(&fixture.remote), before);
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), FOREIGN_LOCK_CONTENT);
}

#[test]
fn malformed_lease_requests_are_refused_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let before = remote_snapshot(&fixture.remote);
    let cases = [
        (INVALID_BRANCH_NAME, local.to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, "short".to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, local.to_string(), at(Oid::ZERO_SHA1)),
    ];
    assert!(!cases.is_empty());
    for (branch, oid, fence) in cases {
        let candidate = StackSubmissionLayer {
            branch_name: branch.to_string(),
            tip_oid: oid,
            provider_binding: None,
        };
        assert!(matches!(
            lease_push_submission_layer(
                repo_path(&fixture),
                ORIGIN,
                &candidate,
                &fence,
                &RefusingCredentialSource
            ),
            Err(Error::Dispatch { phase: DispatchPhase::PreSend, .. })
        ));
        assert_eq!(remote_snapshot(&fixture.remote), before);
    }
}

#[test]
fn submission_push_never_sends_refs_local_prs() {
    let fixture = BareRemoteFixture::new(LOCAL_PRS_FIXTURE);
    let base = main_tip(&fixture.local);
    fixture.local.reference(LOCAL_PRS_REF, base, true, REF_LOG_MESSAGE).unwrap();
    let oid = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    assert_eq!(
        push(&fixture, BRANCH_A, oid, StackSubmissionRemoteTip::Absent).unwrap(),
        SubmissionLeasePushOutcome::Pushed
    );
    assert!(fixture.remote.find_reference(LOCAL_PRS_REF).is_err());
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), oid);
}

#[test]
fn observe_remote_branch_tips_reads_the_advertisement_without_fetching() {
    let fixture = BareRemoteFixture::new(OBSERVE_EXISTING_FIXTURE);
    let published = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    assert_ne!(foreign, published);
    assert!(fixture.local.find_commit(foreign).is_err());
    let local_refs_before = reference_targets(&fixture.local);
    assert!(!local_refs_before.is_empty());
    let tips = observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &[BRANCH_A.to_string()],
        &RefusingCredentialSource,
    )
    .unwrap();
    assert_eq!(tips.len(), 1);
    assert_eq!(tips[0].tip, at(foreign));
    let local_refs_after = reference_targets(&fixture.local);
    assert_eq!(local_refs_after, local_refs_before);
    assert!(fixture.local.find_commit(foreign).is_err());
}

#[test]
fn observe_remote_branch_tips_reports_a_missing_branch_as_absent() {
    let fixture = BareRemoteFixture::new(OBSERVE_ABSENT_FIXTURE);
    let tips = observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &[BRANCH_A.to_string()],
        &RefusingCredentialSource,
    )
    .unwrap();
    assert_eq!(tips.len(), 1);
    assert_eq!(tips[0].tip, StackSubmissionRemoteTip::Absent);
}

#[test]
fn local_tip_drift_reports_the_expected_and_observed_tips() {
    let fixture = BareRemoteFixture::new(LOCAL_DRIFT_FIXTURE);
    let root = main_tip(&fixture.local);
    let original = commit_branch(&fixture.local, BRANCH_A, root, PUBLISHED_MESSAGE);
    let moved = commit_branch(&fixture.local, BRANCH_A, root, RESTACKED_MESSAGE);
    let result = push(&fixture, BRANCH_A, original, StackSubmissionRemoteTip::Absent);
    assert!(matches!(
        result,
        Err(Error::Dispatch { phase: DispatchPhase::PreSend, source })
            if matches!(&*source, Error::Stack { reason: StackRejection::ExpectedTipMismatch { branch_name, expected_oid, observed_oid } }
                if branch_name == BRANCH_A && *expected_oid == original.to_string() && *observed_oid == moved.to_string())
    ));
    assert!(fixture.remote.find_reference(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn lease_decision_refuses_changed_and_absent_advertisements() {
    let local = Oid::from_str(&"1".repeat(40)).unwrap();
    let expected = Oid::from_str(&"2".repeat(40)).unwrap();
    let changed = Oid::from_str(&"3".repeat(40)).unwrap();
    assert_eq!(decide_submission_lease(local, Some(expected), Some(expected)), PushDecision::Push);
    assert_eq!(
        decide_submission_lease(local, Some(expected), Some(local)),
        PushDecision::AlreadyApplied
    );
    assert_eq!(
        decide_submission_lease(local, Some(expected), Some(changed)),
        PushDecision::LeaseMismatch
    );
    assert_eq!(decide_submission_lease(local, Some(expected), None), PushDecision::LeaseMismatch);
}

#[test]
fn observation_refuses_duplicate_names_and_returns_empty_without_a_connection() {
    let fixture = BareRemoteFixture::new(OBSERVE_INVALID_FIXTURE);
    let names = [BRANCH_A.to_string(), BRANCH_A.to_string()];
    assert!(
        observe_remote_branch_tips(repo_path(&fixture), ORIGIN, &names, &RefusingCredentialSource)
            .is_err()
    );
    assert_eq!(
        observe_remote_branch_tips(repo_path(&fixture), ORIGIN, &[], &RefusingCredentialSource)
            .unwrap(),
        Vec::new()
    );
    let too_many: Vec<String> =
        (0..=STACK_MAX_NODES).map(|index| format!("layer-{index}")).collect();
    assert!(matches!(
        observe_remote_branch_tips(repo_path(&fixture), ORIGIN, &too_many, &RefusingCredentialSource),
        Err(Error::Stack { reason: StackRejection::TooManyNodes { count, max } })
            if count == too_many.len() && max == STACK_MAX_NODES
    ));
}
