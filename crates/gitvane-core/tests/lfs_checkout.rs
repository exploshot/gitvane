#![cfg(unix)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::thread;
use std::time::Duration;

use git_engine::{GitEnvironmentPolicy, checkout_commit};
use git2::{FileMode, Oid, Repository, Signature};
use gitvane_core::lfs_checkout::{LfsReports, install_lfs_checkout, left_pointer_lines};
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::hash::MessageDigest;
use openssl::pkey::{PKey, Private};
use openssl::rsa::Rsa;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ATTRIBUTES: &[u8] = b"*.bin filter=lfs\n";
const CONTENT: &[u8] = b"the large content\n";
const STORED_BASIC: &str = "basic ywrhonn0b3jlzc1zzwnyzxq=";
const POLL: Duration = Duration::from_millis(5);
const READ_LIMIT: Duration = Duration::from_secs(5);
const MANY_FILES: usize = 130;
const LARGEST_ACCEPTED_BATCH: usize = 60;

static INSTALL: Once = Once::new();
static LEFT: Mutex<Vec<(PathBuf, Vec<String>)>> = Mutex::new(Vec::new());

fn install() {
    INSTALL.call_once(|| {
        let directory = tempfile::tempdir().unwrap().keep();
        let database = Arc::new(store::open_app_sql_store(&directory).unwrap());
        let reports = LfsReports {
            started: Box::new(|_| {}),
            left: Box::new(|repository, files| {
                let root = repository.canonicalize().unwrap();
                LEFT.lock().unwrap().push((root, left_pointer_lines(&files)));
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
    fn oids(&self) -> Vec<String> {
        let body: Value = serde_json::from_slice(&self.body).unwrap();
        let objects = body["objects"].as_array().unwrap();
        objects.iter().map(|object| object["oid"].as_str().unwrap().to_owned()).collect()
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

    fn batch(request: &Request, storage: &str, header: Value) -> Self {
        let objects: Vec<_> = request
            .oids()
            .iter()
            .map(|oid| {
                let action = json!({"href": format!("{storage}/{oid}"), "header": header});
                json!({"oid": oid, "actions": {"download": action}})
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

impl Server {
    fn new(identity: Option<&Identity>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let acceptor = identity.map(|identity| {
            let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
            acceptor.set_private_key(&identity.key).unwrap();
            acceptor.set_certificate(&identity.certificate).unwrap();
            Arc::new(acceptor.build())
        });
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
        let tree = fixture.repository.find_commit(base).unwrap().tree().unwrap();
        let mut index = fixture.repository.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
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
        Server::new(Some(&self.identity))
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
    let answer = fixture.outside.path().join("answer.json");
    let calls = fixture.outside.path().join("calls");
    let script = fixture.outside.path().join("ssh.sh");
    let access = json!({
        "href": format!("https://127.0.0.1:{}/team/files.git/info/lfs", forge.port),
        "header": {"Authorization": "RemoteAuth granted"},
        "expires_in": 600,
    });
    std::fs::write(&answer, access.to_string()).unwrap();
    let text =
        format!("printf '%s\\n' \"$*\" >> '{}'\ncat '{}'\n", calls.display(), answer.display());
    std::fs::write(&script, text).unwrap();
    fixture.configure("core.sshCommand", &format!("sh '{}'", script.display()));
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
        assert!(!foreign.requests().is_empty());
        assert_without_secret(&foreign, &["authorization", STORED_BASIC, "x-chosen"]);
        assert!(!ran.exists());
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn another_server_gets_only_the_credential_stored_for_it() {
    let fixture = Fixture::new();
    let (forge, foreign) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.store_credential_for(&format!("localhost:{}", foreign.port));
    let address = format!("https://localhost:{}/lfs", foreign.port);
    let storage = address.clone();
    foreign.serve(move |request| {
        if !request.headers.contains(STORED_BASIC) {
            Reply::status(401)
        } else if request.target.ends_with("/objects/batch") {
            Reply::batch(request, &storage, json!({}))
        } else {
            Reply::content(CONTENT.to_vec())
        }
    });

    fixture.checkout(Some(&format!("[lfs]\n\turl = {address}\n")), &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    assert!(forge.requests().is_empty());
}

#[test]
fn a_storage_redirect_to_another_host_drops_the_authorization() {
    let fixture = Fixture::new();
    let (forge, storage) = (fixture.secure_server(), fixture.secure_server());
    fixture.remote(&format!("https://127.0.0.1:{}/team/files.git", forge.port));
    fixture.store_credential_for(&format!("127.0.0.1:{}", forge.port));
    let own = format!("https://127.0.0.1:{}/objects", forge.port);
    let elsewhere = format!("https://localhost:{}/moved", storage.port);
    forge.serve(move |request| {
        if request.target.ends_with("/objects/batch") {
            return Reply::batch(request, &own, json!({}));
        }
        Reply { headers: vec![("location", elsewhere.clone())], ..Reply::status(302) }
    });
    storage.serve(|_| Reply::content(CONTENT.to_vec()));

    fixture.checkout(None, &[("a.bin", CONTENT)]);

    assert_eq!(fixture.read("a.bin"), CONTENT, "{:?}", fixture.left());
    let asked = forge.requests();
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|request| request.headers.contains(STORED_BASIC)));
    assert_eq!(storage.requests().len(), 1);
    assert_without_secret(&storage, &["authorization", STORED_BASIC]);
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
