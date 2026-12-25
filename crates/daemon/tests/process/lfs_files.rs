use super::merge_recovery::start_daemon;
use super::{REPLY_SUCCESS, TOKEN, gv_remote, hello, setup};
use daemon_binding::{RepositoryOperation, RepositoryResult};
use git2::Repository;
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use shared_types::remote_protocol::RpcResponse;
use std::io::ErrorKind;
use std::net::TcpListener;
use tokio::net::UnixStream;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LARGE_FILE: &str = "large.bin";
const REASON: &str = "the remote computer does not download Git LFS files";

#[tokio::test]
async fn the_remote_computer_downloads_no_lfs_file_and_names_it_to_the_app() {
    let root = setup();
    let repository = Repository::open(root.path().join("repository")).unwrap();
    let forge = TcpListener::bind("127.0.0.1:0").unwrap();
    forge.set_nonblocking(true).unwrap();
    let address = format!("http://{}/team/files.git", forge.local_addr().unwrap());
    repository.remote("origin", &address).unwrap();
    let asked = root.path().join("asked");
    let mut config = repository.config().unwrap();
    config.set_str("credential.helper", &format!("!echo asked >> '{}'", asked.display())).unwrap();
    config.set_str("filter.lfs.process", "git-lfs filter-process").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let oid = "a".repeat(64);
    let pointer = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 9\n");
    let files = [(".gitattributes", "*.bin filter=lfs\n"), (LARGE_FILE, pointer.as_str())];
    let base = repository.head().unwrap().target();
    let target = test_support::commit_blobs(&repository, None, base, &files, "Large file");

    let _daemon = start_daemon(root.path()).await;
    let reply = gv_remote(root.path(), &["checkout", "--commit", &target.to_string()]).await;

    assert_eq!(reply["status"], REPLY_SUCCESS, "{reply}");
    let written = repository.workdir().unwrap().join(LARGE_FILE);
    assert_eq!(std::fs::read_to_string(written).unwrap(), pointer);
    assert_eq!(forge.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(!asked.exists());

    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        UnixStream::connect(root.path().join("gitvane.sock")).await.unwrap(),
        &AuthSecret::from_bytes(TOKEN),
        hello(),
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    let left = client
        .request(grant, RepositoryOperation::Read(ReadOperation::LfsFilesLeft {}))
        .await
        .unwrap();
    let RpcResponse::Success(left) = left else { panic!("the files were not named: {left:?}") };
    let RepositoryResult::Read(ReadResult::LfsFilesLeft(lines)) = left.result else {
        panic!("wrong result for the files left")
    };
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(LARGE_FILE) && lines[0].contains(REASON), "{lines:?}");
}
