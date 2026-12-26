use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use git_engine::{GitEnvironmentPolicy, LfsFile, LfsObject, LfsPermission};
use gitvane_core::lfs_checkout::{left_pointer_lines, split_questions};
use gitvane_core::lfs_download::LfsDownloads;
use gitvane_core::remote_lfs::RemoteWorkspace;
use serde_json::json;
use shared_errors::Result;
use shared_types::{LfsPart, RemoteLfsDownloadInfo};
use workspace_runtime::lfs_files::LfsHost;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

use super::{
    CONTENT, Fixture, Reply, SECOND, STORED_BASIC, Server, assert_without_secret, hash, pointer_to,
    server,
};

const THIRD: &[u8] = b"the third content\n";
const FIFTH: &[u8] = b"the fifth content\n";
const REMOTE_CHILD: &str = "GITVANE_TEST_REMOTE_LFS";
const CERTIFICATE_VARIABLES: [&str; 2] = ["SSL_CERT_FILE", "NIX_SSL_CERT_FILE"];
const GLOBAL_CONFIG: &str = "GIT_CONFIG_GLOBAL";
const WORKSPACE: &str = "remote://build.example.test/work/files";

struct RemoteHost<'a> {
    root: &'a str,
    address: Mutex<String>,
    given_up: Mutex<usize>,
    by_repository: AtomicBool,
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
            named_by_repository: self.by_repository.load(Ordering::Relaxed),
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

#[test]
fn a_remote_workspace_gets_its_bytes_from_here_after_one_yes_for_the_exact_address() {
    if !runs_as_child(concat!(
        "remote_workspace::",
        "a_remote_workspace_gets_its_bytes_from_here_after_one_yes_for_the_exact_address",
    )) {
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
                let mut contents = [CONTENT, SECOND, THIRD, FIFTH].into_iter();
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
        by_repository: AtomicBool::new(false),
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
    let before = other.requests().len();
    *host.address.lock().unwrap() = address(&other);
    host.by_repository.store(true, Ordering::Relaxed);
    let fifth = pointer_file(&fixture, "e.bin", FIFTH);
    let origin = format!("localhost:{}", other.port);
    let named = LfsPermission::ServerInside(origin.clone());
    for permission in [None, Some(server(origin)), Some(yes(address(&other), true))] {
        assert_eq!(load(&fifth, permission), std::slice::from_ref(&named));
    }
    assert_eq!(other.requests().len(), before);
    assert!(load(&fifth, Some(named)).is_empty());
    assert_eq!(other.requests().len(), before + 2);
    assert_without_secret(&other, &["authorization", "basic"]);
    assert_eq!(remembered(), None);
}
