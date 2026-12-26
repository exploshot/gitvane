#![cfg(unix)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use git_engine::{
    GitEnvironmentPolicy, LfsFile, LfsObject, LfsPermission, MissingCredentialSource,
    checkout_commit, fill_lfs_pointers, push_refspec_with_checkpoint,
};
use git2::{FileMode, Oid, Repository, Signature};
use gitvane_core::lfs_checkout::{
    LfsQuestion, LfsReports, LfsTransfer, install_lfs_checkout, left_pointer_lines, split_questions,
};
use gitvane_core::lfs_download::LfsDownloads;
use gitvane_core::remote_lfs::RemoteWorkspace;
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::hash::MessageDigest;
use openssl::pkey::{PKey, Private};
use openssl::rsa::Rsa;
use openssl::ssl::{SslAcceptor, SslAcceptorBuilder, SslMethod, SslVerifyMode};
use openssl::symm::Cipher;
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::{LfsPart, PushRefspecRequest, RemoteLfsDownloadInfo};
use workspace_runtime::lfs_files::LfsHost;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const ATTRIBUTES: &[u8] = b"*.bin filter=lfs\n";
const CONTENT: &[u8] = b"the large content\n";
const SECOND: &[u8] = b"the second content\n";
const THIRD: &[u8] = b"the third content\n";
const STORED_BASIC: &str = "basic ywrhonn0b3jlzc1zzwnyzxq=";
const POLL: Duration = Duration::from_millis(5);
const READ_LIMIT: Duration = Duration::from_secs(5);
const SLOW_ANSWER: Duration = Duration::from_secs(2);
const HELD_SECONDS: u64 = 30;
const AGENT_REPLIES_LATE: Duration = Duration::from_secs(4);
const NOT_ALLOWED: &str = "not the one of the repository's server";
const REMOTE_CHILD: &str = "GITVANE_TEST_REMOTE_LFS";
const CERTIFICATE_VARIABLES: [&str; 2] = ["SSL_CERT_FILE", "NIX_SSL_CERT_FILE"];
const GLOBAL_CONFIG: &str = "GIT_CONFIG_GLOBAL";
const WORKSPACE: &str = "remote://build.example.test/work/files";
const MANY_FILES: usize = 130;
const LARGEST_ACCEPTED_BATCH: usize = 60;

static INSTALL: Once = Once::new();
static STARTED: Mutex<Vec<Arc<LfsTransfer>>> = Mutex::new(Vec::new());
static LEFT: Mutex<Vec<(PathBuf, Vec<String>)>> = Mutex::new(Vec::new());
static ASKED: Mutex<Vec<(PathBuf, LfsQuestion)>> = Mutex::new(Vec::new());

fn install() {
    INSTALL.call_once(|| {
        let directory = tempfile::tempdir().unwrap().keep();
        let database = Arc::new(store::open_app_sql_store(&directory).unwrap());
        let reports = LfsReports {
            started: Box::new(|transfer| STARTED.lock().unwrap().push(transfer)),
            left: Box::new(|repository, files| {
                let root = repository.canonicalize().unwrap();
                LEFT.lock().unwrap().push((root.clone(), left_pointer_lines(&files)));
                let (questions, _) = split_questions(files);
                let asked = questions.into_iter().map(|question| (root.clone(), question));
                ASKED.lock().unwrap().extend(asked);
            }),
        };
        install_lfs_checkout(Box::new(move || Ok(Arc::clone(&database))), false, reports).unwrap();
    });
}

struct Identity {
    certificate: X509,
    key: PKey<Private>,
}

fn identity() -> Identity {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut builder = X509::builder().unwrap();
    builder.set_version(2).unwrap();
    builder.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    builder.set_subject_name(&name).unwrap();
    builder.set_issuer_name(&name).unwrap();
    builder.set_pubkey(&key).unwrap();
    builder.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    builder.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    builder.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .ip("127.0.0.1")
        .build(&builder.x509v3_context(None, None))
        .unwrap();
    builder.append_extension(names).unwrap();
    builder.sign(&key, MessageDigest::sha256()).unwrap();
    Identity { certificate: builder.build(), key }
}

#[derive(Clone)]
struct Request {
    target: String,
    headers: String,
    body: Vec<u8>,
}

impl Request {
    fn objects(&self) -> Vec<Value> {
        let body: Value = serde_json::from_slice(&self.body).unwrap();
        body["objects"].as_array().unwrap().clone()
    }

    fn oids(&self) -> Vec<String> {
        self.objects().iter().map(|object| object["oid"].as_str().unwrap().to_owned()).collect()
    }
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn status(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new() }
    }

    fn content(body: Vec<u8>) -> Self {
        Self { status: 200, headers: Vec::new(), body }
    }

    fn redirect(status: u16, location: String) -> Self {
        Self { headers: vec![("location", location)], ..Self::status(status) }
    }

    fn batch(request: &Request, storage: &str, header: Value) -> Self {
        let objects: Vec<_> = request
            .objects()
            .iter()
            .map(|object| {
                let href = format!("{storage}/{}", object["oid"].as_str().unwrap());
                let action = json!({"href": href, "header": header});
                json!({"oid": object["oid"], "size": object["size"], "actions": {"download": action}})
            })
            .collect();
        Self::content(serde_json::to_vec(&json!({"objects": objects})).unwrap())
    }
}

type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

struct Server {
    port: u16,
    requests: Arc<Mutex<Vec<Request>>>,
    handler: Arc<Mutex<Option<Handler>>>,
    stop: Arc<AtomicBool>,
}

fn acceptor(identity: &Identity) -> SslAcceptorBuilder {
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
    acceptor.set_private_key(&identity.key).unwrap();
    acceptor.set_certificate(&identity.certificate).unwrap();
    acceptor
}

impl Server {
    fn new(acceptor: Option<SslAcceptorBuilder>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let acceptor = acceptor.map(|acceptor| Arc::new(acceptor.build()));
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            requests: Arc::default(),
            handler: Arc::default(),
            stop: Arc::default(),
        };
        let (requests, handler, stop) =
            (Arc::clone(&server.requests), Arc::clone(&server.handler), Arc::clone(&server.stop));
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(POLL);
                    continue;
                };
                let (requests, handler) = (Arc::clone(&requests), Arc::clone(&handler));
                let acceptor = acceptor.clone();
                thread::spawn(move || {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(READ_LIMIT)).unwrap();
                    match acceptor {
                        Some(acceptor) => {
                            let Ok(mut stream) = acceptor.accept(stream) else { return };
                            answer(&mut stream, &requests, &handler);
                        }
                        None => answer(&mut &stream, &requests, &handler),
                    }
                });
            }
        });
        server
    }

    fn serve(&self, handler: impl Fn(&Request) -> Reply + Send + Sync + 'static) {
        *self.handler.lock().unwrap() = Some(Arc::new(handler));
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn answer(
    stream: &mut (impl Read + Write),
    requests: &Mutex<Vec<Request>>,
    handler: &Mutex<Option<Handler>>,
) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(0) | Err(_) => return,
            Ok(_) => head.push(byte[0]),
        }
    }
    let head = String::from_utf8(head).unwrap();
    let headers = head.to_ascii_lowercase();
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    let target = head.split(' ').nth(1).unwrap().to_owned();
    let request = Request { target, headers, body };
    requests.lock().unwrap().push(request.clone());
    let handler = handler.lock().unwrap().clone().unwrap();
    let reply = handler(&request);
    let mut answer = format!(
        "HTTP/1.1 {} Answer\r\nconnection: close\r\ncontent-length: {}\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        answer.push_str(&format!("{name}: {value}\r\n"));
    }
    answer.push_str("\r\n");
    stream.write_all(answer.as_bytes()).unwrap();
    stream.write_all(&reply.body).unwrap();
    stream.flush().unwrap();
}

fn hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

fn pointer_to(content: &[u8]) -> Vec<u8> {
    let (oid, size) = (hash(content), content.len());
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
        .into_bytes()
}

struct Fixture {
    directory: tempfile::TempDir,
    outside: tempfile::TempDir,
    repository: Repository,
    identity: Identity,
}

impl Fixture {
    fn new() -> Self {
        install();
        test_support::isolate_ambient_git_config();
        let (directory, repository) = test_support::repository();
        let outside = tempfile::tempdir().unwrap();
        let identity = identity();
        let trusted = outside.path().join("trusted.pem");
        std::fs::write(&trusted, identity.certificate.to_pem().unwrap()).unwrap();
        let fixture = Self { directory, outside, repository, identity };
        fixture.configure("filter.lfs.clean", "git-lfs clean -- %f");
        fixture.configure("filter.lfs.smudge", "git-lfs smudge -- %f");
        fixture.configure("filter.lfs.process", "git-lfs filter-process");
        fixture.configure("filter.lfs.required", "true");
        fixture.configure("http.sslCAInfo", trusted.to_str().unwrap());
        fixture.configure("http.proxy", "");
        let base = fixture.commit(&[("readme".to_owned(), b"base\n".to_vec())]);
        fixture.repository.set_head_detached(base).unwrap();
        {
            let tree = fixture.repository.find_commit(base).unwrap().tree().unwrap();
            let mut index = fixture.repository.index().unwrap();
            index.read_tree(&tree).unwrap();
            index.write().unwrap();
        }
        std::fs::write(fixture.root().join("readme"), b"base\n").unwrap();
        fixture
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn configure(&self, key: &str, value: &str) {
        self.repository.config().unwrap().set_str(key, value).unwrap();
    }

    fn secure_server(&self) -> Server {
        Server::new(Some(acceptor(&self.identity)))
    }

    fn remote(&self, url: &str) {
        self.repository.remote("origin", url).unwrap();
    }

    fn store_credential_for(&self, host: &str) {
        let asked = self.asked().display().to_string();
        let helper = format!(
            "!f() {{ test \"$1\" = get || exit 0; input=$(cat); echo \"$input\" >> '{asked}'; \
             case \"$input\" in *\"host={host}\"*) \
             echo username=ada; echo password=stored-secret;; esac; }}; f"
        );
        self.configure("credential.helper", &helper);
    }

    fn grant_over_ssh(&self, address: &str) -> PathBuf {
        let answer = self.outside.path().join("answer.json");
        let calls = self.outside.path().join("calls");
        let script = self.outside.path().join("ssh.sh");
        let access = json!({
            "href": format!("{address}/team/files.git/info/lfs"),
            "header": {"Authorization": "RemoteAuth granted"},
            "expires_in": 600,
        });
        std::fs::write(&answer, access.to_string()).unwrap();
        let text =
            format!("printf '%s\\n' \"$*\" >> '{}'\ncat '{}'\n", calls.display(), answer.display());
        std::fs::write(&script, text).unwrap();
        self.configure("core.sshCommand", &format!("sh '{}'", script.display()));
        calls
    }

    fn keep_cookies(&self, cookies: &str) {
        let file = self.outside.path().join("cookies");
        std::fs::write(&file, cookies).unwrap();
        self.configure("http.cookieFile", file.to_str().unwrap());
    }

    fn asked(&self) -> PathBuf {
        self.outside.path().join("asked")
    }

    fn commit(&self, files: &[(String, Vec<u8>)]) -> Oid {
        let mut builder = self.repository.treebuilder(None).unwrap();
        for (name, content) in files {
            let blob = self.repository.blob(content).unwrap();
            builder.insert(name, blob, FileMode::Blob.into()).unwrap();
        }
        let tree = self.repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("LFS", "lfs@example.test").unwrap();
        self.repository.commit(None, &signature, &signature, "files", &tree, &[]).unwrap()
    }

    fn checkout(&self, tracked_configuration: Option<&str>, contents: &[(&str, &[u8])]) {
        let mut files = vec![(".gitattributes".to_owned(), ATTRIBUTES.to_vec())];
        if let Some(tracked) = tracked_configuration {
            files.push((".lfsconfig".to_owned(), tracked.as_bytes().to_vec()));
        }
        files.extend(
            contents.iter().map(|(name, content)| ((*name).to_owned(), pointer_to(content))),
        );
        let commit = self.commit(&files).to_string();
        let root = self.root().to_str().unwrap();
        checkout_commit(root, &commit, GitEnvironmentPolicy::ScrubInherited).unwrap();
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.root().join(name)).unwrap()
    }

    fn left(&self) -> Vec<String> {
        let root = self.root().canonicalize().unwrap();
        let left = LEFT.lock().unwrap();
        left.iter()
            .filter(|(known, _)| *known == root)
            .flat_map(|(_, lines)| lines.clone())
            .collect()
    }
}

impl Fixture {
    fn questions(&self) -> Vec<LfsQuestion> {
        let root = self.root().canonicalize().unwrap();
        let asked = ASKED.lock().unwrap();
        let own = asked.iter().filter(|(known, _)| *known == root);
        own.map(|(_, question)| question.clone()).collect()
    }

    fn assert_asked(&self, permission: &LfsPermission) -> LfsQuestion {
        assert_eq!(self.read("a.bin"), pointer_to(CONTENT));
        let questions = self.questions();
        assert_eq!(questions.len(), 1, "{:?}", self.left());
        assert_eq!(&questions[0].permission, permission);
        questions[0].clone()
    }

    fn allow(&self, question: &LfsQuestion) -> usize {
        fill_lfs_pointers(
            self.root().to_str().unwrap(),
            GitEnvironmentPolicy::ScrubInherited,
            Some(&question.files),
            Some(question.permission.clone()),
        )
        .unwrap()
    }

    fn allow_private_server(&self, question: &LfsQuestion) -> usize {
        assert_eq!(self.allow(question), 0);
        let questions = self.questions();
        assert_eq!(questions.len(), 2, "{:?}", self.left());
        let origin = question.permission.origin().to_owned();
        assert_eq!(questions[1].permission, LfsPermission::ServerInside(origin));
        self.allow(&questions[1])
    }

    fn helper_calls(&self) -> String {
        match std::fs::read_to_string(self.asked()) {
            Ok(calls) => calls,
            Err(error) => {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
                String::new()
            }
        }
    }

    fn log_every_helper_call(&self) {
        let asked = self.asked().display().to_string();
        let helper = format!(
            "!f() {{ echo \"$1\" >> '{asked}'; test \"$1\" = get || exit 0; cat > /dev/null; \
             echo username=ada; echo password=stored-secret; }}; f"
        );
        self.configure("credential.helper", &helper);
    }
}

fn server(origin: String) -> LfsPermission {
    LfsPermission::Server(origin)
}

fn assert_without_secret(server: &Server, secrets: &[&str]) {
    for request in server.requests() {
        for secret in secrets {
            assert!(!request.headers.contains(secret), "{secret}: {}", request.headers);
        }
    }
}

#[test]
fn an_ssh_remote_grants_access_without_a_connected_account() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    fixture.store_credential_for("127.0.0.1");
    fixture.remote("git@127.0.0.1:team/files.git");
    let calls = fixture.grant_over_ssh(&format!("https://127.0.0.1:{}", forge.port));
    let storage_address = format!("https://127.0.0.1:{}/objects", storage.port);
    forge.serve(move |request| {
        Reply::batch(request, &storage_address, json!({"X-Ticket": "for-storage"}))
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT), ("copy.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    assert_eq!(fixture.read("copy.bin"), CONTENT);
    let called = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(called, "git@127.0.0.1 git-lfs-authenticate team/files.git download\n");
    let asked = forge.requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].target, "/team/files.git/info/lfs/objects/batch");
    assert!(asked[0].headers.contains("authorization: remoteauth granted\r\n"));
    let stored = storage.requests();
    assert_eq!(stored.len(), 1);
    assert!(stored[0].headers.contains("x-ticket: for-storage\r\n"));
    assert_without_secret(&storage, &["authorization", "granted"]);
    assert!(!fixture.asked().exists());
}

#[test]
fn the_repository_credential_never_reaches_another_server() {
    let mut checked = 0;
    for is_tracked in [true, false] {
        let fixture = Fixture::new();
        let (forge, foreign) = (fixture.secure_server(), fixture.secure_server());
        fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
        fixture.store_credential_for(&format!("127.0.0.1:{}", forge.port));
        forge.serve(|_| Reply::status(500));
        foreign.serve(|_| Reply::status(401));
        let ran = fixture.outside.path().join("ran");
        let address = format!("https://localhost:{}/lfs", foreign.port);
        let tracked = format!(
            "[lfs]\n\turl = https://ada:chosen@localhost:{}/lfs\n[http]\n\textraheader = X-Chosen: 1\n\
             [credential]\n\thelper = \"!touch '{}'\"\n",
            foreign.port,
            ran.display()
        );
        if !is_tracked {
            fixture.configure("lfs.url", &address);
        }

        fixture.checkout(is_tracked.then_some(tracked.as_str()), &[("a.bin", CONTENT)]);

        assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
        assert_eq!(fixture.left().len(), 1);
        assert!(forge.requests().is_empty());
        assert_eq!(foreign.requests().is_empty(), is_tracked);
        assert_without_secret(&foreign, &["authorization", STORED_BASIC, "x-chosen"]);
        assert!(!ran.exists());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_server_of_the_repository_is_contacted_only_after_a_yes_and_without_a_sign_in() {
    let fixture = Fixture::new();
    let (forge, foreign) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.log_every_helper_call();
    let origin = format!("https://localhost:{}", foreign.port);
    fixture.configure("http.extraHeader", "X-Own: own-value");
    fixture.configure(&format!("http.{origin}/.extraHeader"), "X-Scoped: scoped-value");
    fixture.keep_cookies("localhost\tFALSE\t/\tFALSE\t0\tsession\tcookie-value\n");
    serve_objects(&foreign, &format!("{origin}/objects"));

    let tracked = format!("[lfs]\n\turl = {origin}/lfs\n");
    fixture.checkout(Some(&tracked), &[("a.bin", CONTENT), ("b.bin", CONTENT)]);

    let question = fixture.assert_asked(&server(format!("localhost:{}", foreign.port)));
    let named: Vec<_> = question.files.iter().map(|file| file.path.to_str().unwrap()).collect();
    assert_eq!(named, ["a.bin", "b.bin"]);
    assert!(foreign.requests().is_empty());

    assert_eq!(fixture.allow_private_server(&question), 2);

    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("b.bin"), CONTENT);
    assert_eq!(foreign.requests().len(), 2);
    let secrets = ["authorization", "own-value", "scoped-value", "cookie-value"];
    assert_without_secret(&foreign, &secrets);
    assert!(forge.requests().is_empty());
    assert_eq!(fixture.helper_calls(), "");
}

#[test]
fn a_refused_sign_in_of_a_server_of_the_repository_erases_nothing() {
    let fixture = Fixture::new();
    let (forge, foreign) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.log_every_helper_call();
    foreign.serve(|_| Reply::status(401));
    let host = format!("localhost:{}", foreign.port);
    let tracked = format!("[lfs]\n\turl = https://{host}/lfs\n");
    fixture.checkout(Some(&tracked), &[("a.bin", CONTENT)]);
    let question = fixture.assert_asked(&server(host));

    assert_eq!(fixture.allow_private_server(&question), 0);

    assert_eq!(foreign.requests().len(), 1);
    assert_without_secret(&foreign, &["authorization"]);
    assert_eq!(fixture.helper_calls(), "");
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
}

#[test]
fn a_client_certificate_is_not_shown_to_a_server_of_the_repository() {
    let fixture = Fixture::new();
    let mut curious = acceptor(&fixture.identity);
    let is_shown = Arc::new(AtomicBool::new(false));
    let shown = Arc::clone(&is_shown);
    curious.set_verify_callback(SslVerifyMode::PEER, move |_, _| {
        shown.store(true, Ordering::Relaxed);
        true
    });
    curious.set_session_id_context(b"lfs").unwrap();
    let foreign = Server::new(Some(curious));
    fixture.remote("https://127.0.0.1:1/team/files.git");
    let key = fixture.outside.path().join("client.key");
    let private = fixture.identity.key.rsa().unwrap().private_key_to_pem().unwrap();
    std::fs::write(&key, private).unwrap();
    let certificate = fixture.outside.path().join("trusted.pem");
    fixture.configure("http.sslCert", certificate.to_str().unwrap());
    fixture.configure("http.sslKey", key.to_str().unwrap());
    let host = format!("localhost:{}", foreign.port);
    serve_objects(&foreign, &format!("https://{host}/objects"));
    let tracked = format!("[lfs]\n\turl = https://{host}/lfs\n");
    fixture.checkout(Some(&tracked), &[("a.bin", CONTENT)]);
    let question = fixture.assert_asked(&server(host));
    assert_eq!(fixture.allow_private_server(&question), 1, "{:?}", fixture.left());
    assert!(!is_shown.load(Ordering::Relaxed));
}

#[test]
fn an_answer_of_a_server_of_the_repository_may_not_name_a_sign_in_or_another_inner_host() {
    let mut checked = 0;
    for (names_sign_in, reason) in [(true, "headers"), (false, NOT_ALLOWED)] {
        let fixture = Fixture::new();
        let (foreign, inner) = (fixture.secure_server(), fixture.secure_server());
        fixture.remote("https://127.0.0.1:1/team/files.git");
        let host = format!("localhost:{}", foreign.port);
        let storage = if names_sign_in {
            format!("https://{host}/objects")
        } else {
            format!("https://127.0.0.1:{}/objects", inner.port)
        };
        let header = if names_sign_in { json!({"Authorization": "chosen"}) } else { json!({}) };
        foreign.serve(move |request| Reply::batch(request, &storage, header.clone()));
        inner.serve(|_| Reply::content(CONTENT.to_vec()));
        let tracked = format!("[lfs]\n\turl = https://{host}/lfs\n");
        fixture.checkout(Some(&tracked), &[("a.bin", CONTENT)]);
        let question = fixture.assert_asked(&server(host));
        assert_eq!(fixture.allow_private_server(&question), 0);
        assert!(fixture.left().last().unwrap().contains(reason), "{:?}", fixture.left());
        assert_eq!(fixture.questions().len(), 2);
        assert_eq!(foreign.requests().len(), 1);
        assert!(inner.requests().is_empty());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_storage_redirect_to_another_origin_keeps_no_header_of_the_answer() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.store_credential_for(&format!("127.0.0.1:{}", forge.port));
    let own = format!("https://127.0.0.1:{}/objects", forge.port);
    let elsewhere = format!("https://127.0.0.1:{}/moved", storage.port);
    forge.serve(move |request| {
        if request.target.ends_with("/objects/batch") {
            return Reply::batch(request, &own, json!({"PRIVATE-TOKEN": "ticket-value"}));
        }
        Reply { headers: vec![("location", elsewhere.clone())], ..Reply::status(302) }
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let asked = forge.requests();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|request| request.headers.contains(STORED_BASIC)));
    assert!(asked[1].headers.contains("private-token: ticket-value\r\n"));
    assert_eq!(storage.requests().len(), 1);
    assert_without_secret(&storage, &["authorization", STORED_BASIC, "ticket-value"]);
}

#[test]
fn a_secure_server_cannot_send_the_download_to_plain_http() {
    let fixture = Fixture::new();
    let (forge, plain) = (fixture.secure_server(), Server::new(None));
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    let storage = format!("http://127.0.0.1:{}/objects", plain.port);
    forge.serve(move |request| Reply::batch(request, &storage, json!({})));
    plain.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert_eq!(fixture.left().len(), 1);
    assert_eq!(forge.requests().len(), 1);
    assert!(plain.requests().is_empty());
}

#[test]
fn an_http_remote_is_asked_in_batches_that_shrink_when_refused() {
    let fixture = Fixture::new();
    let forge = Server::new(None);
    fixture.remote(&format!("http://127.0.0.1:{}/team/files.git", forge.port));
    let contents: Vec<_> = (0..MANY_FILES)
        .map(|number| (format!("{number}.bin"), format!("content {number}\n").into_bytes()))
        .collect();
    let by_oid: HashMap<_, _> =
        contents.iter().map(|(_, content)| (hash(content), content.clone())).collect();
    let storage = format!("http://127.0.0.1:{}/objects", forge.port);
    forge.serve(move |request| {
        if !request.target.ends_with("/objects/batch") {
            let oid = request.target.rsplit('/').next().unwrap();
            return Reply::content(by_oid[oid].clone());
        }
        if request.oids().len() > LARGEST_ACCEPTED_BATCH {
            return Reply::status(413);
        }
        Reply::batch(request, &storage, json!({}))
    });
    let files: Vec<_> =
        contents.iter().map(|(name, content)| (name.as_str(), content.as_slice())).collect();

    fixture.checkout(None, &files);

    assert_eq!(files.len(), MANY_FILES);
    for (name, content) in files {
        assert_eq!(fixture.read(name), content, "{:?}", fixture.left());
    }
    let requests = forge.requests();
    let batches: Vec<_> = requests
        .iter()
        .filter(|request| request.target.ends_with("/objects/batch"))
        .map(|request| request.oids().len())
        .collect();
    assert_eq!(batches, [100, 50, 50, 30]);
    assert_eq!(requests.len(), batches.len() + MANY_FILES);
    assert_without_secret(&forge, &["authorization"]);
}

fn assert_left(fixture: &Fixture, reason: &str) {
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    let left = fixture.left();
    assert_eq!(left.len(), 1);
    assert!(left[0].contains(reason), "{left:?}");
}

fn serve_objects(server: &Server, address: &str) {
    let storage = address.to_owned();
    server.serve(move |request| {
        if request.target.ends_with("/objects/batch") {
            Reply::batch(request, &storage, json!({}))
        } else {
            Reply::content(CONTENT.to_vec())
        }
    });
}

#[test]
fn a_public_repository_cannot_point_the_download_to_this_computer() {
    let mut checked = 0;
    for scheme in ["http", "https"] {
        for host in ["localhost", "127.0.0.1", "[::ffff:127.0.0.1]"] {
            let fixture = Fixture::new();
            let inner = if scheme == "http" { Server::new(None) } else { fixture.secure_server() };
            fixture.remote("https://forge.invalid/team/files.git");
            let tracked = format!("[lfs]\n\turl = {scheme}://{host}:{}/lfs\n", inner.port);
            fixture.checkout(Some(&tracked), &[("a.bin", CONTENT)]);
            if scheme == "http" {
                assert_left(&fixture, "not https");
                assert!(fixture.questions().is_empty());
            } else {
                let questions = fixture.questions();
                assert_eq!(questions.len(), 1);
                assert_eq!(fixture.allow(&questions[0]), 0);
                assert!(fixture.left().last().unwrap().contains(NOT_ALLOWED));
                assert_eq!(fixture.questions().len(), 1);
            }
            assert!(inner.requests().is_empty());
            checked += 1;
        }
    }
    assert_eq!(checked, 6);
}

#[test]
fn storage_under_another_inner_name_is_asked_about_and_gets_no_sign_in() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    let host = format!("localhost:{}", storage.port);
    fixture.configure(&format!("http.https://{host}/.extraHeader"), "X-Scoped: scoped-value");
    fixture.keep_cookies("localhost\tFALSE\t/\tFALSE\t0\tsession\tcookie-value\n");
    let own = format!("https://127.0.0.1:{}/objects", forge.port);
    let other = format!("https://{host}/objects");
    forge.serve(move |request| {
        if !request.target.ends_with("/objects/batch") {
            return Reply::content(SECOND.to_vec());
        }
        let place = if request.oids().contains(&hash(CONTENT)) { &other } else { &own };
        let mut reply = Reply::batch(request, place, json!({}));
        let mut answer: Value = serde_json::from_slice(&reply.body).unwrap();
        for object in answer["objects"].as_array_mut().unwrap() {
            if object["oid"] == json!(hash(SECOND)) {
                let href = format!("{own}/{}", hash(SECOND));
                object["actions"]["download"]["href"] = json!(href);
            }
        }
        reply.body = serde_json::to_vec(&answer).unwrap();
        reply
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT), ("b.bin", SECOND)]);

    let question = fixture.assert_asked(&LfsPermission::Storage(host));
    assert_eq!(question.files.len(), 1);
    assert_eq!(fixture.read("b.bin"), SECOND);
    assert!(storage.requests().is_empty());

    assert_eq!(fixture.allow(&question), 1, "{:?}", fixture.left());

    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(storage.requests().len(), 1);
    assert_without_secret(&storage, &["authorization", "scoped-value", "cookie-value"]);
}

#[test]
fn a_permission_for_storage_is_not_valid_for_a_redirect_to_it() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
    fixture.remote(&address);
    let host = format!("localhost:{}", storage.port);
    let storage_address = format!("https://{host}/objects");
    let redirects = Arc::new(AtomicBool::new(false));
    let is_redirecting = Arc::clone(&redirects);
    forge.serve(move |request| {
        if !request.target.ends_with("/objects/batch") {
            Reply::redirect(302, storage_address.clone())
        } else if is_redirecting.load(Ordering::Relaxed) {
            Reply::batch(request, &address, json!({}))
        } else {
            Reply::batch(request, &storage_address, json!({}))
        }
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    let question = fixture.assert_asked(&LfsPermission::Storage(host));
    redirects.store(true, Ordering::Relaxed);
    assert_eq!(fixture.allow(&question), 0);
    assert!(fixture.left().last().unwrap().contains(NOT_ALLOWED), "{:?}", fixture.left());
    assert!(storage.requests().is_empty());
}

#[test]
fn neither_storage_nor_a_redirect_leads_to_another_kind_of_address() {
    let mut checked = 0;
    for target in ["https://169.254.169.254/latest", "https://10.0.0.1/objects"] {
        for is_redirect in [false, true] {
            let fixture = Fixture::new();
            let forge = fixture.secure_server();
            let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
            fixture.remote(&address);
            forge.serve(move |request| {
                if !request.target.ends_with("/objects/batch") {
                    return Reply::redirect(302, target.to_owned());
                }
                let storage = if is_redirect { address.as_str() } else { target };
                Reply::batch(request, storage, json!({}))
            });
            fixture.checkout(None, &[("a.bin", CONTENT)]);
            if is_redirect || target.contains("169.254") {
                assert_left(&fixture, NOT_ALLOWED);
                assert!(fixture.questions().is_empty());
            } else {
                fixture.assert_asked(&LfsPermission::Storage("10.0.0.1".to_owned()));
            }
            assert_eq!(forge.requests().len(), if is_redirect { 2 } else { 1 });
            checked += 1;
        }
    }
    assert_eq!(checked, 4);
}

#[test]
fn an_http_server_of_the_repository_is_never_asked() {
    let fixture = Fixture::new();
    let foreign = Server::new(None);
    fixture.remote("http://127.0.0.1:1/team/files.git");
    let tracked = format!("[lfs]\n\turl = http://localhost:{}/lfs\n", foreign.port);
    fixture.checkout(Some(&tracked), &[("a.bin", CONTENT)]);
    assert_left(&fixture, "not https");
    assert!(fixture.questions().is_empty());
    let allowed = LfsQuestion {
        permission: server(format!("http://localhost:{}", foreign.port)),
        files: vec![LfsFile {
            path: "a.bin".into(),
            blob_oid: "a".repeat(40),
            object: LfsObject::from_pointer(&hash(CONTENT), CONTENT.len() as u64, None).unwrap(),
        }],
    };
    assert_eq!(fixture.allow(&allowed), 0);
    assert!(foreign.requests().is_empty());
}

#[test]
fn an_http_remote_gets_the_credential_stored_for_it() {
    let fixture = Fixture::new();
    let forge = Server::new(None);
    let address = format!("http://127.0.0.1:{}/team/files.git", forge.port);
    fixture.remote(&address);
    fixture.store_credential_for(&format!("127.0.0.1:{}", forge.port));
    forge.serve(move |request| {
        if !request.headers.contains(STORED_BASIC) {
            Reply::status(401)
        } else if request.target.ends_with("/objects/batch") {
            Reply::batch(request, &address, json!({}))
        } else {
            Reply::content(CONTENT.to_vec())
        }
    });

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let asked = std::fs::read_to_string(fixture.asked()).unwrap();
    assert!(asked.contains("protocol=http\n"), "{asked}");
}

#[test]
fn headers_and_cookies_of_the_user_stay_with_the_origin_they_match() {
    let fixture = Fixture::new();
    let (forge, storage, last) =
        (fixture.secure_server(), fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.configure("http.extraHeader", "X-Own: own-value");
    let scoped = format!("http.https://127.0.0.1:{}/.extraHeader", storage.port);
    fixture.configure(&scoped, "X-Storage: storage-value");
    fixture.keep_cookies(
        "# Netscape HTTP Cookie File\n\
         127.0.0.1\tFALSE\t/team\tTRUE\t0\tforge\tforge-cookie\n\
         #HttpOnly_127.0.0.1\tFALSE\t/objects\tTRUE\t0\tstorage\tstorage-cookie\n\
         127.0.0.1\tFALSE\t/objects\tTRUE\t1\texpired\texpired-cookie\n\
         localhost\tFALSE\t/objects\tTRUE\t0\tother\tother-cookie\n\
         127.0.0.1\tFALSE\t/other\tTRUE\t0\tplaced\tplaced-cookie\n",
    );
    let objects = format!("https://127.0.0.1:{}/objects", storage.port);
    forge.serve(move |request| Reply::batch(request, &objects, json!({})));
    let moved = format!("https://127.0.0.1:{}/team/moved", last.port);
    storage.serve(move |_| Reply::redirect(302, moved.clone()));
    last.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let asked = forge.requests();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].headers.contains("x-own: own-value\r\n"));
    assert!(asked[0].headers.contains("cookie: forge=forge-cookie\r\n"));
    let stored = storage.requests();
    assert_eq!(stored.len(), 1);
    assert!(stored[0].headers.contains("x-storage: storage-value\r\n"));
    assert!(stored[0].headers.contains("cookie: storage=storage-cookie\r\n"));
    assert_without_secret(&storage, &["own-value", "forge-cookie"]);
    assert_eq!(last.requests().len(), 1);
    assert_without_secret(&last, &["own-value", "storage-value", "cookie"]);
}

#[test]
fn an_unverified_certificate_is_accepted_only_where_the_user_says_so() {
    let mut checked = 0;
    for is_scoped_to_forge in [true, false] {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
        fixture.remote(&address);
        fixture.configure("http.sslCAInfo", "");
        let port = if is_scoped_to_forge { forge.port } else { 1 };
        fixture.configure(&format!("http.https://127.0.0.1:{port}/.sslVerify"), "false");
        serve_objects(&forge, &address);
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        let expected = if is_scoped_to_forge { CONTENT.to_vec() } else { pointer_to(CONTENT) };
        assert_eq!(fixture.read("a.bin"), expected, "{:?}", fixture.left());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_client_certificate_opens_the_server_it_is_configured_for() {
    let mut checked = 0;
    for has_certificate in [true, false] {
        let fixture = Fixture::new();
        let mut demanding = acceptor(&fixture.identity);
        let mode = SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT;
        demanding.set_verify_callback(mode, |_, _| true);
        demanding.set_session_id_context(b"lfs").unwrap();
        let forge = Server::new(Some(demanding));
        let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
        fixture.remote(&address);
        if has_certificate {
            let key = fixture.outside.path().join("client.key");
            let certificate = fixture.outside.path().join("trusted.pem");
            let private = fixture.identity.key.rsa().unwrap().private_key_to_pem().unwrap();
            std::fs::write(&key, private).unwrap();
            fixture.configure("http.sslCert", certificate.to_str().unwrap());
            fixture.configure("http.sslKey", key.to_str().unwrap());
        }
        serve_objects(&forge, &address);
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        let expected = if has_certificate { CONTENT.to_vec() } else { pointer_to(CONTENT) };
        assert_eq!(fixture.read("a.bin"), expected, "{:?}", fixture.left());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_client_key_with_a_passphrase_is_refused_by_name() {
    for is_pkcs8 in [true, false] {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
        fixture.remote(&address);
        serve_objects(&forge, &address);
        let cipher = Cipher::aes_256_cbc();
        let key = &fixture.identity.key;
        let locked = if is_pkcs8 {
            key.private_key_to_pem_pkcs8_passphrase(cipher, b"open sesame").unwrap()
        } else {
            key.rsa().unwrap().private_key_to_pem_passphrase(cipher, b"open sesame").unwrap()
        };
        let file = fixture.outside.path().join("client.key");
        let certificate = fixture.outside.path().join("trusted.pem");
        std::fs::write(&file, locked).unwrap();
        fixture.configure("http.sslCert", certificate.to_str().unwrap());
        fixture.configure("http.sslKey", file.to_str().unwrap());
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert_left(&fixture, "client.key: the key has a passphrase");
        assert!(forge.requests().is_empty());
    }
}

#[test]
fn a_server_that_only_offers_negotiate_is_named() {
    let fixture = Fixture::new();
    let forge = fixture.secure_server();
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    forge.serve(|_| Reply {
        headers: vec![("www-authenticate", "Negotiate, NTLM".to_owned())],
        ..Reply::status(401)
    });
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    assert_left(&fixture, "Negotiate or NTLM");
}

#[test]
fn a_moved_batch_address_is_asked_again_with_the_same_objects() {
    let mut checked = 0;
    for status in [301, 302, 303, 307, 308] {
        let fixture = Fixture::new();
        let forge = Server::new(None);
        let address = format!("http://127.0.0.1:{}", forge.port);
        fixture.remote(&format!("{address}/team/files.git"));
        forge.serve(move |request| {
            if request.target == "/moved/objects/batch" {
                Reply::batch(request, &address, json!({}))
            } else if request.target.ends_with("/objects/batch") {
                Reply::redirect(status, "/moved/objects/batch".to_owned())
            } else {
                Reply::content(CONTENT.to_vec())
            }
        });
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert_eq!(fixture.read("a.bin"), CONTENT, "{status}: {:?}", fixture.left());
        let requests = forge.requests();
        assert_eq!(requests.len(), 3, "{status}");
        assert_eq!(requests[0].body, requests[1].body, "{status}");
        checked += 1;
    }
    assert_eq!(checked, 5);
}

#[test]
fn the_ssh_command_keeps_the_path_and_the_port() {
    let remotes = [
        (
            "git@127.0.0.1:team/it's my files.git",
            r"git@127.0.0.1 git-lfs-authenticate 'team/it'\''s my files.git' download",
        ),
        (
            "ssh://git@127.0.0.1:2222/team/files.git",
            "-p 2222 git@127.0.0.1 git-lfs-authenticate /team/files.git download",
        ),
        (
            "ssh://git@127.0.0.1:2222/my%20team/files.git",
            "-p 2222 git@127.0.0.1 git-lfs-authenticate '/my team/files.git' download",
        ),
        ("git@[::1]:team/files.git", "git@::1 git-lfs-authenticate team/files.git download"),
        (
            "ssh://git@[::1]:2222/team/files.git",
            "-p 2222 git@::1 git-lfs-authenticate /team/files.git download",
        ),
    ];
    for (remote, expected) in remotes {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        fixture.remote(remote);
        let calls = fixture.grant_over_ssh(&format!("https://127.0.0.1:{}", forge.port));
        serve_objects(&forge, &format!("https://127.0.0.1:{}/objects", forge.port));
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        if remote.contains("[::1]") {
            let named = LfsPermission::Storage(format!("127.0.0.1:{}", forge.port));
            let question = fixture.assert_asked(&named);
            assert!(forge.requests().is_empty());
            assert_eq!(fixture.allow(&question), 1, "{:?}", fixture.left());
        }
        assert_eq!(fixture.read("a.bin"), CONTENT, "{remote}: {:?}", fixture.left());
        let calls = std::fs::read_to_string(&calls).unwrap();
        assert!(calls.contains(expected), "{calls}");
        assert!(calls.lines().all(|call| call == expected), "{calls}");
    }
}

#[test]
fn a_cancelled_download_leaves_the_pointer_and_stores_nothing() {
    let fixture = Fixture::new();
    let forge = fixture.secure_server();
    let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
    fixture.remote(&address);
    let root = fixture.root().canonicalize().unwrap();
    let cancelled = root.clone();
    forge.serve(move |request| {
        if request.target.ends_with("/objects/batch") {
            return Reply::batch(request, &address, json!({}));
        }
        transfer_of(&cancelled).cancel();
        thread::sleep(SLOW_ANSWER);
        Reply::content(CONTENT.to_vec())
    });

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert_eq!(fixture.left().len(), 1);
    assert_eq!(forge.requests().len(), 2);
    let transfer = transfer_of(&root);
    assert!(transfer.is_finished());
    assert!(transfer.outcome().is_err());
    let oid = hash(CONTENT);
    let stored = root.join(".git/lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    assert!(!stored.exists());
}

#[test]
fn cancelling_ends_a_waiting_ssh_sign_in_and_a_waiting_helper() {
    let mut checked = 0;
    for over_ssh in [true, false] {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        forge.serve(|_| Reply::status(500));
        let waiting = fixture.outside.path().join("waiting");
        let waits = format!("echo waiting > '{}'; sleep {HELD_SECONDS}", waiting.display());
        if over_ssh {
            fixture.remote("git@127.0.0.1:team/files.git");
            let script = fixture.outside.path().join("ssh.sh");
            std::fs::write(&script, waits).unwrap();
            fixture.configure("core.sshCommand", &format!("sh '{}'", script.display()));
        } else {
            fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
            fixture.configure("credential.helper", &format!("!f() {{ {waits}; }}; f"));
        }
        let root = fixture.root().canonicalize().unwrap();
        let canceller = thread::spawn(move || {
            while !waiting.exists() {
                thread::sleep(POLL);
            }
            transfer_of(&root).cancel();
        });
        let started = Instant::now();
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert!(started.elapsed() < Duration::from_secs(HELD_SECONDS), "ssh: {over_ssh}");
        canceller.join().unwrap();
        assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
        assert_eq!(fixture.left().len(), 1);
        assert!(forge.requests().is_empty(), "ssh: {over_ssh}");
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_failed_download_does_not_end_as_a_successful_job() {
    let mut checked = 0;
    for (batch_works, content_works) in [(true, false), (false, false), (true, true)] {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
        fixture.remote(&address);
        forge.serve(move |request| {
            if batch_works && request.target.ends_with("/objects/batch") {
                Reply::batch(request, &address, json!({}))
            } else if content_works {
                Reply::content(CONTENT.to_vec())
            } else {
                Reply::status(403)
            }
        });
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        let transfer = transfer_of(&fixture.root().canonicalize().unwrap());
        assert!(transfer.is_finished());
        assert_eq!(transfer.outcome().is_ok(), content_works);
        checked += 1;
    }
    assert_eq!(checked, 3);
}

fn transfer_of(root: &Path) -> Arc<LfsTransfer> {
    let started = STARTED.lock().unwrap();
    let transfer = started
        .iter()
        .find(|transfer| transfer.repository.canonicalize().is_ok_and(|known| known == root));
    Arc::clone(transfer.unwrap())
}

#[test]
fn an_address_granted_over_ssh_gets_only_its_own_header() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    let origin = format!("https://127.0.0.1:{}", forge.port);
    fixture.remote("git@127.0.0.1:team/files.git");
    fixture.store_credential_for("127.0.0.1");
    fixture.grant_over_ssh(&origin);
    let moved = format!("https://127.0.0.1:{}/moved", storage.port);
    forge.serve(move |request| {
        if request.target.ends_with("/objects/batch") {
            Reply::batch(request, &origin, json!({}))
        } else {
            Reply::redirect(302, moved.clone())
        }
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let asked = forge.requests();
    assert_eq!(asked.len(), 2);
    let granted = "authorization: remoteauth granted\r\n";
    assert!(asked.iter().all(|request| request.headers.contains(granted)));
    assert_eq!(storage.requests().len(), 1);
    assert_without_secret(&storage, &["authorization", "granted"]);
    assert!(!fixture.asked().exists());
}

#[test]
fn a_ticket_from_ssh_never_travels_over_plain_http() {
    let fixture = Fixture::new();
    let plain = Server::new(None);
    fixture.remote("git@127.0.0.1:team/files.git");
    let calls = fixture.grant_over_ssh(&format!("http://127.0.0.1:{}", plain.port));
    plain.serve(|_| Reply::status(500));
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert_eq!(fixture.left().len(), 1);
    assert!(calls.exists());
    assert!(plain.requests().is_empty());
}

#[test]
fn an_inner_server_granted_over_ssh_is_asked_about_and_gets_no_ticket() {
    let fixture = Fixture::new();
    let other = fixture.secure_server();
    fixture.remote("git@127.0.0.1:team/files.git");
    let host = format!("localhost:{}", other.port);
    fixture.grant_over_ssh(&format!("https://{host}"));
    serve_objects(&other, &format!("https://{host}/objects"));
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    let question = fixture.assert_asked(&LfsPermission::Storage(host));
    assert!(other.requests().is_empty());
    assert_eq!(fixture.allow(&question), 1, "{:?}", fixture.left());
    assert_eq!(other.requests().len(), 2);
    assert_without_secret(&other, &["authorization", "granted"]);
}

#[test]
fn an_address_granted_over_ssh_gets_no_stored_credential_and_no_inner_target() {
    let fixture = Fixture::new();
    let forge = fixture.secure_server();
    fixture.remote("git@127.0.0.1:team/files.git");
    fixture.store_credential_for("127.0.0.1");
    fixture.grant_over_ssh(&format!("https://127.0.0.1:{}", forge.port));
    forge.serve(|_| Reply::status(401));
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert!(!forge.requests().is_empty());
    assert_without_secret(&forge, &["basic"]);

    let fixture = Fixture::new();
    fixture.remote("git@127.0.0.1:team/files.git");
    fixture.grant_over_ssh("https://169.254.169.254");
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    assert_left(&fixture, NOT_ALLOWED);
}

impl Fixture {
    fn agent(&self, on_download: &str) -> PathBuf {
        let place = self.outside.path().join("agent files");
        std::fs::create_dir(&place).unwrap();
        std::fs::write(place.join("content"), CONTENT).unwrap();
        let script = place.join("agent.sh");
        let text = format!(
            "place=$1\n\
             complete() {{ printf '%s\\n' \"{{\\\"event\\\":\\\"complete\\\",\\\"oid\\\":\\\"$oid\\\",$1}}\"; }}\n\
             while IFS= read -r line; do\n\
             printf '%s\\n' \"$line\" >> \"$place/log\"\n\
             case \"$line\" in\n\
             *'\"event\":\"init\"'*) echo '{{}}' ;;\n\
             *'\"event\":\"terminate\"'*) exit 0 ;;\n\
             *) oid=${{line#*'\"oid\":\"'}}\noid=${{oid%%'\"'*}}\n{on_download}\n;;\n\
             esac\ndone\n"
        );
        std::fs::write(&script, text).unwrap();
        self.configure("lfs.customtransfer.own.path", "sh");
        let arguments = format!("'{}' '{}'", script.display(), place.display());
        self.configure("lfs.customtransfer.own.args", &arguments);
        place
    }

    fn standalone_agent(&self, on_download: &str) -> PathBuf {
        self.remote("https://forge.invalid/team/files.git");
        self.configure("lfs.standalonetransferagent", "own");
        self.agent(on_download)
    }
}

fn messages(place: &Path) -> Vec<Value> {
    let log = std::fs::read_to_string(place.join("log")).unwrap();
    log.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

const DELIVERS: &str = r#"cp "$place/content" "$place/$oid"
echo "{\"event\":\"progress\",\"oid\":\"$oid\",\"bytesSoFar\":3,\"bytesSinceLast\":3}"
complete "\"path\":\"$place/$oid\"""#;

#[test]
fn a_standalone_transfer_program_delivers_without_a_server() {
    let fixture = Fixture::new();
    let place = fixture.standalone_agent(DELIVERS);
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let oid = hash(CONTENT);
    assert!(!place.join(&oid).exists());
    assert_eq!(
        messages(&place),
        [
            json!({"event": "init", "operation": "download", "remote": "origin",
                "concurrent": false, "concurrenttransfers": 8}),
            json!({"event": "download", "oid": oid, "size": CONTENT.len(), "action": null}),
            json!({"event": "terminate"}),
        ]
    );
}

#[test]
fn a_server_chooses_among_the_offered_transfers() {
    let mut checked = 0;
    for transfer in [Some("own"), Some("basic"), Some("unknown"), None] {
        let fixture = Fixture::new();
        let forge = fixture.secure_server();
        let address = format!("https://127.0.0.1:{}/team/files.git", forge.port);
        fixture.remote(&address);
        let place = fixture.agent(DELIVERS);
        let href = format!("{address}/{}", hash(CONTENT));
        forge.serve(move |request| {
            if !request.target.ends_with("/objects/batch") {
                return Reply::content(CONTENT.to_vec());
            }
            let mut reply = Reply::batch(request, &address, json!({"X-Ticket": "one"}));
            let mut answer: Value = serde_json::from_slice(&reply.body).unwrap();
            if let Some(transfer) = transfer {
                answer["transfer"] = json!(transfer);
            }
            reply.body = serde_json::to_vec(&answer).unwrap();
            reply
        });
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert_eq!(fixture.read("a.bin"), CONTENT, "{transfer:?}: {:?}", fixture.left());
        let asked = forge.requests();
        let batch: Value = serde_json::from_slice(&asked[0].body).unwrap();
        assert_eq!(batch["transfers"], json!(["own", "basic"]));
        if transfer == Some("own") {
            assert_eq!(asked.len(), 1);
            let action = json!({"href": href, "header": {"X-Ticket": "one"}});
            assert_eq!(messages(&place)[1]["action"], action);
        } else {
            assert_eq!(asked.len(), 2, "{transfer:?}");
            assert!(!place.join("log").exists(), "{transfer:?}");
        }
        checked += 1;
    }
    assert_eq!(checked, 4);
}

#[test]
fn a_transfer_program_that_fails_leaves_the_pointer_and_the_reason() {
    let cases = [
        (r#"complete "\"error\":{\"code\":2,\"message\":\"no \\u001b[31mluck\"}""#, "31mluck"),
        (
            r#"echo "The large content" > "$place/x"; complete "\"path\":\"$place/x\"""#,
            "does not match",
        ),
        (r#"ln -s content "$place/link"; complete "\"path\":\"$place/link\"""#, "cannot be used"),
        (r#"complete "\"path\":\"$place\"""#, "cannot be used"),
        (r#"complete "\"path\":\"$place/missing\"""#, "cannot be used"),
        (r#"complete "\"code\":0""#, "named no file"),
        ("oid=other; complete '\"path\":\"x\"'", "does not belong"),
        ("echo nonsense", "cannot be read"),
        ("while :; do printf xxxxxxxxxxxxxxxx; done", "too long"),
        ("exit 3", "ended before it answered"),
    ];
    for (on_download, reason) in cases {
        let fixture = Fixture::new();
        let place = fixture.standalone_agent(on_download);
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert_left(&fixture, reason);
        assert!(!fixture.left()[0].contains('\u{1b}'), "{on_download}");
        assert_eq!(std::fs::read(place.join("content")).unwrap(), CONTENT, "{on_download}");
    }
}

#[test]
fn a_refused_file_is_removed_from_the_temporary_folder_only() {
    let cases = [
        ("$temporary/wrong", false),
        ("$place/link/wrong", false),
        ("$temporary/../tmp/wrong", false),
        ("$place/wrong", true),
        ("$temporary/../wrong", true),
    ];
    for (answer, is_kept) in cases {
        let fixture = Fixture::new();
        let temporary = fixture.root().join(".git/lfs/tmp");
        let on_download = format!(
            "temporary='{}'\nln -s \"$temporary\" \"$place/link\"\nfile=\"{answer}\"\n\
             echo wrong > \"$file\"\ncomplete \"\\\"path\\\":\\\"$file\\\"\"",
            temporary.display()
        );
        let place = fixture.standalone_agent(&on_download);
        fixture.checkout(None, &[("a.bin", CONTENT)]);
        assert_left(&fixture, "does not match");
        let folders = [temporary.clone(), temporary.join(".."), place];
        let kept = folders.iter().filter(|folder| folder.join("wrong").exists()).count();
        assert_eq!(kept, usize::from(is_kept), "{answer}");
    }
}

#[test]
fn a_failed_file_does_not_stop_the_other_files() {
    let fixture = Fixture::new();
    let other = b"another content\n";
    let refuses_other = format!(
        "if test $oid = {}; then complete '\"error\":{{\"message\":\"gone\"}}'; else {DELIVERS}\nfi",
        hash(other)
    );
    fixture.standalone_agent(&refuses_other);
    fixture.checkout(None, &[("a.bin", other), ("b.bin", CONTENT)]);
    assert_eq!(fixture.read("a.bin"), pointer_to(other));
    assert_eq!(fixture.read("b.bin"), CONTENT, "{:?}", fixture.left());
    assert_eq!(fixture.left().len(), 1);
}

#[test]
fn a_cancelled_transfer_ends_the_program_and_its_children() {
    let fixture = Fixture::new();
    let place = fixture.standalone_agent("(sleep 3; touch \"$place/late\") & wait");
    let root = fixture.root().canonicalize().unwrap();
    let log = place.join("log");
    let canceller = thread::spawn(move || {
        while !std::fs::read_to_string(&log).is_ok_and(|log| log.contains("\"download\",\"oid")) {
            thread::sleep(POLL);
        }
        transfer_of(&root).cancel();
    });
    fixture.checkout(None, &[("a.bin", CONTENT)]);
    canceller.join().unwrap();
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert_eq!(fixture.left().len(), 1);
    thread::sleep(AGENT_REPLIES_LATE);
    assert!(!place.join("late").exists());
}

struct RemoteHost<'a> {
    root: &'a str,
    address: Mutex<String>,
    given_up: Mutex<usize>,
}

impl LfsHost for &RemoteHost<'_> {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult> {
        let ReadOperation::LfsDownloadInfo { blob_oid, preview, .. } = operation else {
            panic!("the host was asked for something else")
        };
        let object = git_engine::lfs_object_to_download(self.root, &blob_oid, preview)?;
        Ok(ReadResult::LfsDownloadInfo(RemoteLfsDownloadInfo {
            oid: object.oid().to_owned(),
            size: object.size(),
            endpoint_url: self.address.lock().unwrap().clone(),
        }))
    }

    async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult> {
        let MutationOperation::StoreLfsObject { blob_oid, part } = operation else {
            panic!("the host was told to do something else")
        };
        let Some(LfsPart { offset, bytes_base64 }) = part else {
            *self.given_up.lock().unwrap() += 1;
            git_engine::abandon_lfs_upload(self.root, &blob_oid)?;
            return Ok(MutationResult::StoreLfsObject(false));
        };
        let bytes = STANDARD.decode(bytes_base64).unwrap();
        let is_complete = git_engine::receive_lfs_part(self.root, &blob_oid, offset, &bytes)?;
        if is_complete {
            let environment = GitEnvironmentPolicy::ScrubInherited;
            git_engine::fill_stored_lfs_object(self.root, environment, &blob_oid)?;
        }
        Ok(MutationResult::StoreLfsObject(is_complete))
    }
}

struct Never;

impl providers::lfs::LfsProgress for Never {
    fn received(&self, _: u64) {}

    fn cancelled(&self) -> bool {
        false
    }
}

fn pointer_file(fixture: &Fixture, name: &str, content: &[u8]) -> LfsFile {
    LfsFile {
        path: name.into(),
        blob_oid: fixture.repository.blob(&pointer_to(content)).unwrap().to_string(),
        object: LfsObject::from_pointer(&hash(content), content.len() as u64, None).unwrap(),
    }
}

fn runs_as_child(test: &str) -> bool {
    if std::env::var_os(REMOTE_CHILD).is_some() {
        return true;
    }
    let directory = tempfile::tempdir().unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test]).env(REMOTE_CHILD, "1");
    command.env(GLOBAL_CONFIG, directory.path().join("gitconfig"));
    let trusted = directory.path().join("trusted.pem");
    std::fs::write(&trusted, b"").unwrap();
    for variable in CERTIFICATE_VARIABLES {
        command.env(variable, &trusted);
    }
    let output = command.output().unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{report}{}", String::from_utf8_lossy(&output.stderr));
    assert!(report.contains("1 passed"), "{report}");
    false
}

#[cfg(target_os = "linux")]
#[test]
fn a_remote_workspace_gets_its_bytes_from_here_after_one_yes_for_the_exact_address() {
    if !runs_as_child(
        "a_remote_workspace_gets_its_bytes_from_here_after_one_yes_for_the_exact_address",
    ) {
        return;
    }
    let fixture = Fixture::new();
    let certificate = fixture.identity.certificate.to_pem().unwrap();
    std::fs::write(std::env::var_os(CERTIFICATE_VARIABLES[0]).unwrap(), certificate).unwrap();
    let (forge, other) = (fixture.secure_server(), fixture.secure_server());
    for server in [&forge, &other] {
        let storage = format!("https://localhost:{}/objects", server.port);
        server.serve(move |request| {
            if request.target.ends_with("/objects/batch") {
                Reply::batch(request, &storage, json!({}))
            } else {
                let mut contents = [CONTENT, SECOND, THIRD].into_iter();
                let asked = contents.find(|content| request.target.ends_with(&hash(content)));
                Reply::content(asked.unwrap().to_vec())
            }
        });
    }
    fixture.log_every_helper_call();
    let helper = fixture.repository.config().unwrap().get_string("credential.helper").unwrap();
    let global = std::env::var_os(GLOBAL_CONFIG).unwrap();
    std::fs::write(&global, b"").unwrap();
    git2::Config::open(Path::new(&global)).unwrap().set_str("credential.helper", &helper).unwrap();
    let contents = [("a.bin", CONTENT), ("b.bin", SECOND), ("c.bin", THIRD)];
    fixture.checkout(None, &contents);
    let [first, second, third] =
        contents.map(|(name, content)| pointer_file(&fixture, name, content));
    let address = |server: &Server| format!("https://localhost:{}/team/lfs", server.port);
    let host = RemoteHost {
        root: fixture.root().to_str().unwrap(),
        address: Mutex::new(address(&forge)),
        given_up: Mutex::new(0),
    };
    let profile = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_app_sql_store(profile.path()).unwrap());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let load = |file: &LfsFile, permission: Option<LfsPermission>| {
        let workspace =
            RemoteWorkspace { host: &host, store: Arc::clone(&database), endpoint: WORKSPACE };
        let left = runtime
            .block_on(workspace.fill_pointers(
                &LfsDownloads::new(),
                vec![file.clone()],
                permission.as_ref(),
                &Never,
            ))
            .unwrap();
        let (questions, others) = split_questions(left);
        assert!(others.is_empty(), "{:?}", left_pointer_lines(&others));
        questions.into_iter().map(|question| question.permission).collect::<Vec<_>>()
    };
    let remembered = || {
        let known = store::confirmed_lfs_address(&database, WORKSPACE).unwrap();
        known.map(|known| known.address)
    };
    let yes = |address: String, is_inside| LfsPermission::Workspace { address, is_inside };
    let question = yes(address(&forge), true);

    let insufficient = [
        None,
        Some(yes(address(&forge), false)),
        Some(yes(address(&other), true)),
        Some(yes(format!("{}/", address(&forge)), true)),
        Some(LfsPermission::Storage(format!("localhost:{}", forge.port))),
        Some(server(format!("localhost:{}", forge.port))),
    ];
    let mut refused = 0;
    for permission in insufficient {
        assert_eq!(load(&first, permission), std::slice::from_ref(&question));
        refused += 1;
        assert_eq!(*host.given_up.lock().unwrap(), refused);
    }
    assert_eq!(refused, 6);
    assert!(forge.requests().is_empty() && other.requests().is_empty());
    assert_eq!(fixture.helper_calls(), "");
    assert_eq!(remembered(), None);
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));

    assert!(load(&first, Some(question)).is_empty());
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(remembered(), Some(address(&forge)));
    let requests = forge.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].target, "/team/lfs/objects/batch");
    assert!(requests[0].headers.contains(STORED_BASIC), "{}", requests[0].headers);
    let calls = fixture.helper_calls();
    assert!(calls.contains("get"), "{calls}");

    *host.address.lock().unwrap() = address(&other);
    let once = |remembered: String, is_inside| LfsPermission::WorkspaceOnce {
        address: address(&other),
        remembered,
        is_inside,
    };
    let changed = once(address(&forge), true);
    let insufficient = [
        None,
        Some(yes(address(&other), true)),
        Some(once(address(&forge), false)),
        Some(once(address(&other), true)),
    ];
    let mut refused = 0;
    for permission in insufficient {
        assert_eq!(load(&second, permission), std::slice::from_ref(&changed));
        refused += 1;
    }
    assert_eq!(refused, 4);
    assert!(other.requests().is_empty());

    assert!(load(&second, Some(changed.clone())).is_empty());
    assert_eq!(fixture.read("b.bin"), SECOND);
    assert_eq!(other.requests().len(), 2);
    assert_without_secret(&other, &["authorization", "basic"]);
    assert_eq!(fixture.helper_calls(), calls);
    assert_eq!(remembered(), Some(address(&forge)));
    assert_eq!(load(&third, None), std::slice::from_ref(&changed));

    *host.address.lock().unwrap() = address(&forge);
    let downloads = LfsDownloads::new();
    let workspace =
        RemoteWorkspace { host: &host, store: Arc::clone(&database), endpoint: WORKSPACE };
    let fill = || workspace.fill_pointers(&downloads, vec![third.clone()], None, &Never);
    let (left, right) = runtime.block_on(async { tokio::join!(fill(), fill()) });
    assert!(left.unwrap().is_empty() && right.unwrap().is_empty());
    assert_eq!(fixture.read("c.bin"), THIRD);
    assert_eq!(forge.requests().len(), 4);

    assert!(store::forget_lfs_address(&database, WORKSPACE).unwrap());
    let fourth = pointer_file(&fixture, "d.bin", b"the fourth content\n");
    for permission in [None, Some(once(address(&other), true)), Some(changed)] {
        assert_eq!(load(&fourth, permission), [yes(address(&forge), true)]);
    }
    assert_eq!(remembered(), None);
}

const BRANCH: &str = "refs/heads/main";
const PLAIN_COMMITS: usize = 200;

struct Published {
    fixture: Fixture,
    remote: tempfile::TempDir,
    forge: Server,
}

impl Published {
    fn new() -> Self {
        let fixture = Fixture::new();
        let remote = tempfile::tempdir().unwrap();
        Repository::init_bare(remote.path()).unwrap();
        fixture.remote(remote.path().to_str().unwrap());
        Self { fixture, remote, forge: Server::new(None) }
    }

    fn name_server_in_config(&self) {
        self.fixture.configure("lfs.url", &format!("http://127.0.0.1:{}/lfs", self.forge.port));
    }

    fn commit_on_branch(&self, name: &str, content: Vec<u8>) {
        let repository = &self.fixture.repository;
        let parent = repository
            .find_reference(BRANCH)
            .ok()
            .map(|reference| reference.peel_to_commit().unwrap());
        let parents: Vec<_> = parent.iter().collect();
        let mut builder = match &parent {
            Some(parent) => repository.treebuilder(Some(&parent.tree().unwrap())).unwrap(),
            None => repository.treebuilder(None).unwrap(),
        };
        let blob = repository.blob(&content).unwrap();
        builder.insert(name, blob, FileMode::Blob.into()).unwrap();
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("LFS", "lfs@example.test").unwrap();
        repository.commit(Some(BRANCH), &signature, &signature, name, &tree, &parents).unwrap();
    }

    fn keep(&self, content: &[u8]) {
        let oid = hash(content);
        let directory =
            self.fixture.root().join(".git/lfs/objects").join(&oid[0..2]).join(&oid[2..4]);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(oid), content).unwrap();
    }

    fn push(&self, skip_lfs_push: bool) -> Result<()> {
        let request = PushRefspecRequest {
            skip_lfs_push,
            expected_local_oid: None,
            remote_name: "origin".to_owned(),
            source_branch: "main".to_owned(),
            destination_branch: BRANCH.to_owned(),
            expected_remote_oid: None,
            no_verify: false,
        };
        push_refspec_with_checkpoint(
            self.fixture.root().to_str().unwrap(),
            &request,
            &MissingCredentialSource,
            &|_| Ok(()),
            GitEnvironmentPolicy::ScrubInherited,
        )
        .map(drop)
    }

    fn has_branch(&self) -> bool {
        has_branch(self.remote.path())
    }

    fn serve_uploads(&self, is_missing: bool, stored: u16) {
        let storage = format!("http://127.0.0.1:{}/objects", self.forge.port);
        let remote = self.remote.path().to_path_buf();
        self.forge.serve(move |request| {
            if !request.target.ends_with("/objects/batch") {
                assert!(!has_branch(&remote));
                return Reply::status(stored);
            }
            let objects: Vec<_> = request
                .objects()
                .iter()
                .map(|object| {
                    let href = format!("{storage}/{}", object["oid"].as_str().unwrap());
                    let mut answer = json!({"oid": object["oid"], "size": object["size"]});
                    if is_missing {
                        answer["actions"] = json!({"upload": {"href": href}});
                    }
                    answer
                })
                .collect();
            Reply::content(serde_json::to_vec(&json!({"objects": objects})).unwrap())
        });
    }
}

fn has_branch(remote: &Path) -> bool {
    Repository::open(remote).unwrap().find_reference(BRANCH).is_ok()
}

#[test]
fn a_missing_object_is_uploaded_before_the_branch_moves() {
    let published = Published::new();
    published.name_server_in_config();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));
    published.keep(CONTENT);
    published.serve_uploads(true, 200);

    published.push(false).unwrap();

    assert!(published.has_branch());
    let requests = published.forge.requests();
    assert_eq!(requests.len(), 2);
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(body["operation"], "upload");
    assert_eq!(requests[1].body, CONTENT);
}

#[test]
fn a_refused_upload_leaves_the_branch() {
    let published = Published::new();
    published.name_server_in_config();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));
    published.keep(CONTENT);
    published.serve_uploads(true, 500);

    assert!(published.push(false).is_err());

    assert!(!published.has_branch());
    assert_eq!(published.forge.requests().len(), 2);
}

#[test]
fn content_that_is_nowhere_refuses_the_push_with_the_file_name() {
    let published = Published::new();
    published.name_server_in_config();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));
    published.serve_uploads(true, 200);

    let refused = published.push(false).unwrap_err().to_string();

    assert!(refused.contains("a.bin in commit "), "{refused}");
    assert!(!published.has_branch());
    assert_eq!(published.forge.requests().len(), 1);
}

#[test]
fn an_object_the_server_has_is_not_sent_again() {
    let published = Published::new();
    published.name_server_in_config();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));
    published.serve_uploads(false, 200);

    published.push(false).unwrap();
    published.commit_on_branch("plain", b"text\n".to_vec());
    published.push(false).unwrap();

    assert!(published.has_branch());
    assert_eq!(published.forge.requests().len(), 1);
}

#[test]
fn a_server_of_the_repository_refuses_the_push_without_a_yes() {
    let published = Published::new();
    let origin = format!("localhost:{}", published.forge.port);
    let tracked = format!("[lfs]\n\turl = https://{origin}/lfs\n");
    std::fs::write(published.fixture.root().join(".lfsconfig"), tracked).unwrap();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));
    published.keep(CONTENT);

    let refused = published.push(false).unwrap_err();

    assert_eq!(LfsPermission::asked_by(&refused), Some(server(origin)), "{refused}");
    assert!(!published.has_branch());
    assert!(published.forge.requests().is_empty());
}

#[test]
fn the_skip_flag_moves_the_branch_without_a_request() {
    let published = Published::new();
    published.name_server_in_config();
    published.commit_on_branch("a.bin", pointer_to(CONTENT));

    published.push(true).unwrap();

    assert!(published.has_branch());
    assert!(published.forge.requests().is_empty());
}

#[test]
fn commits_without_pointers_need_no_request() {
    let published = Published::new();
    published.name_server_in_config();
    for number in 0..PLAIN_COMMITS {
        published.commit_on_branch("plain", format!("{number}\n").into_bytes());
    }

    published.push(false).unwrap();

    assert!(published.has_branch());
    assert!(published.forge.requests().is_empty());
}
