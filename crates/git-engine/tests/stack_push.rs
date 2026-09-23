pub mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use common::{bare_remote::BareRemoteFixture, test_signature};
use git2::{Oid, Repository};
use git_engine::{
    decide_submission_lease, lease_push_submission_layer, observe_remote_branch_tips,
    CredentialRequest, CredentialSource, GitCredential, PushDecision, SubmissionLeasePushOutcome,
    STACK_MAX_NODES,
};
use openssl::{
    asn1::Asn1Time,
    bn::BigNum,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{SslAcceptor, SslMethod, SslStream},
    x509::{
        extension::{BasicConstraints, SubjectAlternativeName},
        X509NameBuilder, X509,
    },
};
use shared_errors::{Error, Result, StackRejection};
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
const NETWORK_PUSH_FIXTURE: &str = "stack-network-push";
const NETWORK_APPLIED_FIXTURE: &str = "stack-network-applied";
const NETWORK_MISMATCH_FIXTURE: &str = "stack-network-mismatch";
const NETWORK_REFUSED_FIXTURE: &str = "stack-network-refused";
const LOOPBACK_BIND: &str = "127.0.0.1:0";
const LOOPBACK_HOST: &str = "localhost";
const SERVER_IO_TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_HTTP_HEADER_BYTES: usize = 32_768;
const MAX_HTTP_BODY_BYTES: usize = 4_194_304;
const CERT_RSA_BITS: u32 = 2048;
const CERT_VERSION: i32 = 2;
const CERT_SERIAL: u32 = 1;
const CERT_START_DAYS: u32 = 0;
const CERT_END_DAYS: u32 = 1;
const HTTP_RECEIVE_PACK: &str = "http.receivepack";
const RECEIVE_DENY_NON_FAST_FORWARDS: &str = "receive.denyNonFastForwards";

struct ServerTls {
    cert: X509,
    key: PKey<Private>,
    _trust: tempfile::TempDir,
}

static SERVER_TLS: OnceLock<ServerTls> = OnceLock::new();

struct SmartHttpServer {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl SmartHttpServer {
    fn start(fixture: &BareRemoteFixture) -> Self {
        let listener = TcpListener::bind(LOOPBACK_BIND).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        fixture.remote.config().unwrap().set_bool(HTTP_RECEIVE_PACK, true).unwrap();
        let tls = SERVER_TLS.get_or_init(server_identity);
        let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
        acceptor.set_private_key(&tls.key).unwrap();
        acceptor.set_certificate(&tls.cert).unwrap();
        acceptor.check_private_key().unwrap();
        let acceptor = acceptor.build();
        let root = fixture.root().to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_read_timeout(Some(SERVER_IO_TIMEOUT)).unwrap();
                        stream.set_write_timeout(Some(SERVER_IO_TIMEOUT)).unwrap();
                        let mut stream = acceptor.accept(stream).unwrap();
                        serve_smart_http(&mut stream, &root);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(SERVER_POLL_INTERVAL);
                    }
                    Err(err) => panic!("smart HTTP listener failed: {err}"),
                }
            }
        });
        fixture
            .local
            .remote_set_url(ORIGIN, &format!("https://{LOOPBACK_HOST}:{port}/remote.git"))
            .unwrap();
        Self { stop, worker: Some(worker) }
    }
}

impl Drop for SmartHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

fn server_identity() -> ServerTls {
    let key = PKey::from_rsa(Rsa::generate(CERT_RSA_BITS).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", LOOPBACK_HOST).unwrap();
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
    let trust = tempfile::tempdir().unwrap();
    let ca = trust.path().join("ca.pem");
    std::fs::write(&ca, cert.to_pem().unwrap()).unwrap();
    unsafe {
        git2::opts::set_ssl_cert_file(&ca).unwrap();
    }
    ServerTls { cert, key, _trust: trust }
}

fn read_http_line(stream: &mut SslStream<TcpStream>) -> Vec<u8> {
    let mut line = Vec::new();
    let mut byte = [0];
    loop {
        stream.read_exact(&mut byte).unwrap();
        line.push(byte[0]);
        assert!(line.len() <= MAX_HTTP_HEADER_BYTES);
        if line.ends_with(b"\r\n") {
            return line;
        }
    }
}

fn serve_smart_http(stream: &mut SslStream<TcpStream>, root: &Path) {
    let request_line = String::from_utf8(read_http_line(stream)).unwrap();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap();
    let target = parts.next().unwrap();
    assert!(matches!(method, "GET" | "POST"));
    let (path, query) = target.split_once('?').map_or((target, ""), |(path, query)| (path, query));
    assert!(path.starts_with("/remote.git/"));
    assert!(!path.contains(".."));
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
        if line == b"\r\n" {
            break;
        }
        let line = String::from_utf8(line).unwrap();
        let (name, value) = line.split_once(':').unwrap();
        let value = value.trim();
        if name.eq_ignore_ascii_case("Content-Length") {
            content_length = Some(value.parse::<usize>().unwrap());
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        } else if name.eq_ignore_ascii_case("Expect") {
            expect_continue = value.eq_ignore_ascii_case("100-continue");
        } else if name.eq_ignore_ascii_case("Content-Type") {
            content_type = Some(value.to_string());
        } else if name.eq_ignore_ascii_case("Git-Protocol") {
            git_protocol = Some(value.to_string());
        }
    }
    if expect_continue {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        stream.flush().unwrap();
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let line = read_http_line(stream);
            let text = String::from_utf8(line).unwrap();
            let size = usize::from_str_radix(text.trim().split(';').next().unwrap(), 16).unwrap();
            assert!(body.len() + size <= MAX_HTTP_BODY_BYTES);
            if size == 0 {
                while read_http_line(stream) != b"\r\n" {}
                break;
            }
            let start = body.len();
            body.resize(start + size, 0);
            stream.read_exact(&mut body[start..]).unwrap();
            assert_eq!(read_http_line(stream), b"\r\n");
        }
    } else if let Some(length) = content_length {
        assert!(length <= MAX_HTTP_BODY_BYTES);
        body.resize(length, 0);
        stream.read_exact(&mut body).unwrap();
    }
    let mut backend = Command::new("git");
    backend
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("REQUEST_METHOD", method)
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("CONTENT_LENGTH", body.len().to_string())
        .env("REMOTE_ADDR", "127.0.0.1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(value) = content_type {
        backend.env("CONTENT_TYPE", value);
    }
    if let Some(value) = git_protocol {
        backend.env("HTTP_GIT_PROTOCOL", value);
    }
    let mut child =
        backend.spawn().expect("git http-backend must be available in the Rust test image");
    child.stdin.take().unwrap().write_all(&body).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git http-backend failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n").unwrap();
    stream.write_all(&output.stdout).unwrap();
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
    let tracked = other.refname_to_id(&format!("refs/remotes/{ORIGIN}/{branch}")).unwrap();
    let advanced = commit_branch(&other, branch, tracked, FOREIGN_MESSAGE);
    let refspec = format!("{}:{}", branch_ref(branch), branch_ref(branch));
    other.find_remote(ORIGIN).unwrap().push(&[refspec.as_str()], None).unwrap();
    advanced
}

fn rejected_tip(outcome: SubmissionLeasePushOutcome) -> StackSubmissionRemoteTip {
    match outcome {
        SubmissionLeasePushOutcome::Rejected { observed_remote_tip } => observed_remote_tip,
        other => panic!("expected rejected lease, got {other:?}"),
    }
}

#[test]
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
fn network_lease_push_reports_the_observed_oid_after_a_remote_advance() {
    let fixture = BareRemoteFixture::new(NETWORK_MISMATCH_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    let foreign = advance_from_other_clone(&fixture, BRANCH_A);
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tip(push(&fixture, BRANCH_A, restacked, at(previous)).unwrap()),
        at(foreign)
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn network_lease_push_reports_a_remote_refusal() {
    let fixture = BareRemoteFixture::new(NETWORK_REFUSED_FIXTURE);
    let _server = SmartHttpServer::start(&fixture);
    let previous = publish(&fixture, &[BRANCH_A])[0];
    fixture.remote.config().unwrap().set_bool(RECEIVE_DENY_NON_FAST_FORWARDS, true).unwrap();
    let restacked = restack(&fixture, BRANCH_A);
    assert!(!fixture.local.graph_descendant_of(restacked, previous).unwrap());
    let outcome = push(&fixture, BRANCH_A, restacked, at(previous));
    assert!(matches!(outcome, Err(Error::PushRejected { remote_name, rejections })
        if remote_name == ORIGIN && !rejections.is_empty()
            && rejections.iter().all(|rejection| rejection.ref_name == branch_ref(BRANCH_A))));
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), previous);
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
        rejected_tip(push(&fixture, BRANCH_A, restacked, at(previous)).unwrap()),
        at(foreign)
    );
    assert_eq!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).unwrap(), foreign);
}

#[test]
fn expecting_a_tip_the_remote_does_not_have_rejects_with_the_remote_observed_absent() {
    let fixture = BareRemoteFixture::new(ABSENT_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    assert_eq!(
        rejected_tip(push(&fixture, BRANCH_A, local, at(base)).unwrap()),
        StackSubmissionRemoteTip::Absent
    );
    assert!(fixture.remote.refname_to_id(&branch_ref(BRANCH_A)).is_err());
}

#[test]
fn create_only_lease_rejects_when_the_remote_branch_already_exists() {
    let fixture = BareRemoteFixture::new(CREATE_ONLY_FIXTURE);
    let existing = publish(&fixture, &[BRANCH_A])[0];
    let restacked = restack(&fixture, BRANCH_A);
    assert_eq!(
        rejected_tip(
            push(&fixture, BRANCH_A, restacked, StackSubmissionRemoteTip::Absent).unwrap()
        ),
        at(existing)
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
    assert!(matches!(push(&fixture, BRANCH_A, restacked, at(previous)), Err(Error::Git { .. })));
    assert_eq!(remote_snapshot(&fixture.remote), before);
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), FOREIGN_LOCK_CONTENT);
}

#[test]
fn malformed_lease_requests_are_refused_before_any_transport() {
    let fixture = BareRemoteFixture::new(VALIDATION_FIXTURE);
    let base = main_tip(&fixture.local);
    let local = commit_branch(&fixture.local, BRANCH_A, base, PUBLISHED_MESSAGE);
    let before = remote_snapshot(&fixture.remote);
    for (branch, oid, fence) in [
        (INVALID_BRANCH_NAME, local.to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, "short".to_string(), StackSubmissionRemoteTip::Absent),
        (BRANCH_A, local.to_string(), at(Oid::ZERO_SHA1)),
    ] {
        let candidate = StackSubmissionLayer {
            branch_name: branch.to_string(),
            tip_oid: oid,
            provider_binding: None,
        };
        assert!(lease_push_submission_layer(
            repo_path(&fixture),
            ORIGIN,
            &candidate,
            &fence,
            &RefusingCredentialSource
        )
        .is_err());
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
        Err(Error::Stack { reason: StackRejection::ExpectedTipMismatch { branch_name, expected_oid, observed_oid } })
            if branch_name == BRANCH_A && expected_oid == original.to_string() && observed_oid == moved.to_string()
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
    assert!(observe_remote_branch_tips(
        repo_path(&fixture),
        ORIGIN,
        &names,
        &RefusingCredentialSource
    )
    .is_err());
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
