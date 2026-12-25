#![cfg(unix)]

use std::any::Any;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use git_engine::{
    AllowedCredentialKinds, CloneProcess, CredentialRequest, CredentialSource, GitCredential,
    RemoteIntent, SecretBytes, SshTransport,
};
use gitvane_core::stack_submission_session::{clone_credentials, linked_repository_source};
use keyring::credential::{Credential, CredentialBuilderApi};
use keyring::mock::MockCredential;
use openssl::asn1::Asn1Time;
use openssl::bn::BigNum;
use openssl::hash::MessageDigest;
use openssl::pkey::{PKey, Private};
use openssl::rsa::Rsa;
use openssl::ssl::{SslAcceptor, SslMethod, SslStream};
use openssl::x509::extension::{BasicConstraints, SubjectAlternativeName};
use openssl::x509::{X509, X509NameBuilder};
use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::remote_clone::{
    CloneCompletion, CloneCredentialMode, CloneDepthMode, CloneDestination, CloneFailure, CloneUrl,
};

const CHILD: &str = "GITVANE_CLONE_ACCOUNT_CHILD";
const CLONE_CASE: &str = "a_clone_signs_in_with_the_connected_account_when_the_helper_fails";
const TOKEN: &str = "clone-account-token";
const LOGIN: &str = "reviewer";
const HELPER_USER: &str = "helper-user";
const TRACKED_FILE: &str = "tracked.txt";
const BASIC_REVIEWER_TOKEN: &str = "cmV2aWV3ZXI6Y2xvbmUtYWNjb3VudC10b2tlbg==";
const BASIC_HELPER_USER: &str = "aGVscGVyLXVzZXI6aGVscGVyLXVzZXI=";
const HIDDEN_CASE: &str = "a_clone_asks_the_helper_when_the_account_has_no_access";
const HIDDEN_TEAM: &str = "/hidden/";
const ANSWERING_HELPER: &str = "[credential]\n\thelper = \"!f() { echo username=helper-user; echo password=helper-user; }; f\"\n";
const FAILING_HELPER: &str = "[credential]\n\thelper = \"!exit 1\"\n";

const PASSWORD: AllowedCredentialKinds = AllowedCredentialKinds {
    default_helper: false,
    username: false,
    ssh_agent: false,
    user_pass_plaintext: true,
};

struct TokenKeychain;

impl CredentialBuilderApi for TokenKeychain {
    fn build(&self, _: Option<&str>, _: &str, _: &str) -> keyring::Result<Box<Credential>> {
        let credential: Box<Credential> = Box::new(MockCredential::default());
        credential.set_secret(TOKEN.as_bytes())?;
        Ok(credential)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Helper;

impl CredentialSource for Helper {
    fn credential(&self, _: &CredentialRequest) -> Result<GitCredential> {
        Ok(GitCredential::UserPassPlaintext {
            username: HELPER_USER.to_owned(),
            secret: SecretBytes::from(HELPER_USER.as_bytes().to_vec()),
        })
    }

    fn ssh_transport(&self, _: &CredentialRequest) -> Result<SshTransport> {
        Ok(SshTransport::UserConfig)
    }
}

fn profile(origin: &str) -> ProviderProfile {
    ProviderProfile {
        account: ProviderAccount {
            connection_id: format!("{}|{origin}|4403", ProviderKind::Forgejo.label()),
            kind: ProviderKind::Forgejo,
            deployment: ProviderDeployment::SelfHosted,
            account_id: "4403".to_owned(),
            login: LOGIN.to_owned(),
            api_origin: origin.to_owned(),
            web_origin: origin.to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    }
}

fn database(directory: &Path, origin: &str) -> Arc<store::SqlStore> {
    std::fs::create_dir_all(directory).unwrap();
    let database = Arc::new(store::open_app_sql_store(directory).unwrap());
    store::put_provider_profile(&database, &profile(origin)).unwrap();
    database
}

fn identity() -> (X509, PKey<Private>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "localhost").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    cert.append_extension(BasicConstraints::new().critical().ca().build().unwrap()).unwrap();
    let names = SubjectAlternativeName::new()
        .dns("localhost")
        .build(&cert.x509v3_context(None, None))
        .unwrap();
    cert.append_extension(names).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    (cert.build(), key)
}

fn upload_pack(repository: &Path, advertise: bool, input: &[u8]) -> Vec<u8> {
    let mut command = Command::new("git");
    command.args(["upload-pack", "--stateless-rpc"]);
    if advertise {
        command.arg("--advertise-refs");
    }
    let mut child =
        command.arg(repository).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

fn answer(stream: SslStream<TcpStream>, repository: &Path) {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    let mut length = 0;
    let mut authorization = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if request.is_empty() {
            request.clone_from(&line);
        }
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "transfer-encoding" => panic!("the fixture reads sized bodies only"),
            "authorization" => value.trim().clone_into(&mut authorization),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let account = authorization == format!("Basic {BASIC_REVIEWER_TOKEN}");
    let helper = authorization == format!("Basic {BASIC_HELPER_USER}");
    let (status, header, reply) = if account && request.contains(HIDDEN_TEAM) {
        ("404 Not Found", "Content-Type: text/plain", Vec::new())
    } else if !account && !helper {
        ("401 Unauthorized", "WWW-Authenticate: Basic realm=\"fixture\"", Vec::new())
    } else if request.starts_with("GET ") {
        let mut advertisement = b"001e# service=git-upload-pack\n0000".to_vec();
        advertisement.extend(upload_pack(repository, true, b""));
        ("200 OK", "Content-Type: application/x-git-upload-pack-advertisement", advertisement)
    } else {
        let pack = upload_pack(repository, false, &body);
        ("200 OK", "Content-Type: application/x-git-upload-pack-result", pack)
    };
    let mut stream = reader.into_inner();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{header}\r\n\r\n",
        reply.len()
    )
    .unwrap();
    stream.write_all(&reply).unwrap();
    stream.flush().unwrap();
}

fn serve(repository: PathBuf, certificate: &X509, key: &PKey<Private>) -> u16 {
    let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
    acceptor.set_private_key(key).unwrap();
    acceptor.set_certificate(certificate).unwrap();
    let acceptor = acceptor.build();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(acceptor.accept(stream.unwrap()).unwrap(), &repository);
        }
    });
    port
}

fn run_in_child(case: &str, home: &Path) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", case, "--nocapture"])
        .env(CHILD, home)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_CONFIG_GLOBAL")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("test result: ok. 1 passed;"),
        "{printed}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_clone_signs_in_with_the_connected_account_when_the_helper_fails() {
    let Some(home) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".gitconfig"), FAILING_HELPER).unwrap();
        run_in_child(CLONE_CASE, home.path());
        return;
    };
    let (origin, database) = private_forge(&home);
    let destination = home.join("cloned");

    let completion = clone(&format!("{origin}/team/private.git"), &destination, database);

    assert!(
        matches!(&completion, CloneCompletion::Succeeded { checkout_failure: None, .. }),
        "{completion:?}"
    );
    assert!(destination.join(TRACKED_FILE).is_file());
    let config = std::fs::read_to_string(destination.join(".git/config")).unwrap();
    assert!(config.contains(&origin));
    assert!(!config.contains(TOKEN) && !config.contains(LOGIN));
}

#[test]
fn a_clone_asks_the_helper_when_the_account_has_no_access() {
    let Some(home) = std::env::var_os(CHILD).map(PathBuf::from) else {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".gitconfig"), ANSWERING_HELPER).unwrap();
        run_in_child(HIDDEN_CASE, home.path());
        return;
    };
    let (origin, database) = private_forge(&home);
    let url = format!("{origin}{HIDDEN_TEAM}private.git");

    let completion = clone(&url, &home.join("cloned"), Arc::clone(&database));
    assert!(
        matches!(&completion, CloneCompletion::Succeeded { checkout_failure: None, .. }),
        "{completion:?}"
    );

    std::fs::write(home.join(".gitconfig"), FAILING_HELPER).unwrap();
    let completion = clone(&url, &home.join("refused"), database);
    let CloneCompletion::Failed { failure, detail: Some(detail) } = &completion else {
        panic!("{completion:?}");
    };
    assert_eq!(*failure, CloneFailure::AuthenticationRejected);
    assert!(detail.as_str().contains(LOGIN), "{}", detail.as_str());
    assert!(detail.as_str().contains("Git credential helper"), "{}", detail.as_str());
}

fn private_forge(home: &Path) -> (String, Arc<store::SqlStore>) {
    keyring::set_default_credential_builder(Box::new(TokenKeychain));
    let remote = git2::Repository::init_bare(home.join("remote.git")).unwrap();
    test_support::commit_blob_tree(
        &remote,
        Some("refs/heads/main"),
        &[],
        &[(TRACKED_FILE, "tracked\n")],
        "initial",
        &git2::Signature::now("Fixture", "fixture@example.test").unwrap(),
    );
    remote.set_head("refs/heads/main").unwrap();
    let (certificate, key) = identity();
    let authority = home.join("ca.pem");
    std::fs::write(&authority, certificate.to_pem().unwrap()).unwrap();
    unsafe { git2::opts::set_ssl_cert_file(&authority) }.unwrap();
    let port = serve(remote.path().to_path_buf(), &certificate, &key);
    let origin = format!("https://localhost:{port}");
    let database = database(&home.join("data"), &origin);
    (origin, database)
}

fn clone(url: &str, destination: &Path, database: Arc<store::SqlStore>) -> CloneCompletion {
    CloneProcess::new(
        CloneUrl::try_from(url.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
        clone_credentials(Box::new(move || Ok(Arc::clone(&database)))),
    )
    .run(|_| {})
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_account_token_goes_only_to_the_host_and_user_of_the_account() {
    keyring::set_default_credential_builder(Box::new(TokenKeychain));
    let directory = tempfile::tempdir().unwrap();
    let database = database(directory.path(), "https://forge.test:8443");
    let cases = [
        ("https://forge.test:8443/team/project.git", None, LOGIN),
        ("https://forge.test:8443/team/project.git", Some(LOGIN), LOGIN),
        ("https://forge.test:8443/team/project.git", Some("someone-else"), HELPER_USER),
        ("https://forge.test/team/project.git", None, HELPER_USER),
        ("https://forge.test:8444/team/project.git", None, HELPER_USER),
        ("https://forge.test.evil.test:8443/team/project.git", None, HELPER_USER),
        ("https://sub.forge.test:8443/team/project.git", None, HELPER_USER),
        ("ssh://git@forge.test:8443/team/project.git", None, HELPER_USER),
    ];
    for (url, named, expected) in cases {
        let store = Arc::clone(&database);
        let source = linked_repository_source(
            Box::new(move || Ok(Arc::clone(&store))),
            directory.path().to_path_buf(),
            Arc::new(Helper),
        );
        let request =
            CredentialRequest::for_remote_url(url, named, PASSWORD, RemoteIntent::Fetch).unwrap();
        let answered = source.credential(&request);
        assert!(
            matches!(&answered, Ok(GitCredential::UserPassPlaintext { username, .. }) if username == expected),
            "{url} {named:?}"
        );
    }
    let plain = CredentialRequest::for_remote_url(
        "http://forge.test:8443/team/project.git",
        None,
        PASSWORD,
        RemoteIntent::Fetch,
    );
    assert!(matches!(plain, Err(Error::Validation { .. })));
}
