use super::merge_recovery::start_daemon;
use super::{LEFT_FILES_NOTICE, REPLY_SUCCESS, TOKEN, gv_remote, hello, setup};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::Parser;
use daemon_binding::{RepositoryOperation, RepositoryResult};
use git2::Repository;
use gitvane_cli::Cli;
use gitvane_cli::lfs_checkout::{load_remote_files, take_left_files};
use gitvane_cli::target::Target;
use providers_remote::{AuthSecret, RemoteClient, TransportLimits};
use sha2::{Digest, Sha256};
use shared_types::remote_protocol::RpcResponse;
use shared_types::{LeftLfsFile, LfsPart};
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, SystemTime};
use tokio::net::UnixStream;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LARGE_FILE: &str = "large.bin";
const LFSCONFIG_SERVER: &str = "https://lfs.example.test/team/files";
const CONTENT: &[u8] = b"123456789";
const OTHER_CONTENT: &[u8] = b"987654321";
const GRANT: &str = "Fixture repository";
const LEFTOVER: &str = "gitvane-lfs-upload-leftover";
const UPLOAD_LIMIT: Duration = Duration::from_secs(10);
const UPLOAD_POLL: Duration = Duration::from_millis(10);

type Client = RemoteClient<RepositoryOperation, RepositoryResult>;

async fn connect(root: &Path) -> Client {
    let secret = AuthSecret::from_bytes(TOKEN);
    let connecting = Client::connect_private_stream(
        UnixStream::connect(root.join("gitvane.sock")).await.unwrap(),
        &secret,
        hello(),
        TransportLimits::default(),
    );
    Box::pin(connecting).await.unwrap()
}

async fn ask(client: &Client, operation: RepositoryOperation) -> Result<RepositoryResult, String> {
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    match Box::pin(client.request(grant, operation)).await.unwrap() {
        RpcResponse::Success(success) => Ok(success.result),
        RpcResponse::Failure(failure) => {
            Err(failure.error.typed.unwrap().code().unwrap().to_owned())
        }
    }
}

async fn left_files(client: &Client, only_failed: bool) -> Vec<LeftLfsFile> {
    match ask(client, RepositoryOperation::Read(ReadOperation::LfsFilesLeft { only_failed }))
        .await
        .unwrap()
    {
        RepositoryResult::Read(ReadResult::LfsFilesLeft(files)) => files,
        _ => panic!("wrong result for the files left"),
    }
}

async fn send(client: &Client, blob: &str, part: Option<(u64, &[u8])>) -> Result<bool, String> {
    let part = part.map(|(offset, bytes)| LfsPart { offset, bytes_base64: STANDARD.encode(bytes) });
    let operation = MutationOperation::StoreLfsObject { blob_oid: blob.to_owned(), part };
    match ask(client, RepositoryOperation::Mutation(operation)).await? {
        RepositoryResult::Mutation(MutationResult::StoreLfsObject(is_complete)) => Ok(is_complete),
        _ => panic!("wrong result for a part"),
    }
}

fn pointer_to(content: &[u8]) -> String {
    let oid = format!("{:x}", Sha256::digest(content));
    format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {}\n",
        content.len()
    )
}

fn uploads(repository: &Repository) -> usize {
    std::fs::read_dir(repository.commondir().join("lfs/tmp")).unwrap().count()
}

#[tokio::test]
async fn the_remote_computer_names_its_lfs_files_and_takes_only_checked_bytes() {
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
    let pointer = pointer_to(CONTENT);
    let files = [(".gitattributes", "*.bin filter=lfs\n"), (LARGE_FILE, pointer.as_str())];
    let base = repository.head().unwrap().target();
    let target = test_support::commit_blobs(&repository, None, base, &files, "Large file");

    let folder = repository.commondir().join("lfs/tmp");
    std::fs::create_dir_all(&folder).unwrap();
    let leftover = std::fs::File::create(folder.join(LEFTOVER)).unwrap();
    leftover.set_modified(SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60)).unwrap();

    let _daemon = start_daemon(root.path()).await;
    let commit = target.to_string();
    let reply = Box::pin(gv_remote(root.path(), &["checkout", "--commit", &commit])).await;

    assert_eq!(reply["status"], REPLY_SUCCESS, "{reply}");
    assert_eq!(uploads(&repository), 0);
    let written = repository.workdir().unwrap().join(LARGE_FILE);
    assert_eq!(std::fs::read_to_string(&written).unwrap(), pointer);
    assert_eq!(forge.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(!asked.exists());

    let client = connect(root.path()).await;
    let filled = RepositoryOperation::Mutation(MutationOperation::FillLfsPointers {});
    assert!(matches!(
        ask(&client, filled).await.unwrap(),
        RepositoryResult::Mutation(MutationResult::FillLfsPointers(0))
    ));
    assert!(left_files(&client, true).await.is_empty());
    let named = left_files(&client, false).await;
    assert_eq!(named.len(), 1, "{named:?}");
    let blob = repository.find_commit(target).unwrap().tree().unwrap();
    let blob = blob.get_name(LARGE_FILE).unwrap().id().to_string();
    assert_eq!((named[0].path.as_str(), named[0].blob_oid.as_str()), (LARGE_FILE, blob.as_str()));
    assert_eq!((named[0].size, &named[0].reason), (CONTENT.len() as u64, &None));
    assert!(left_files(&client, false).await.is_empty());

    let filled = RepositoryOperation::Mutation(MutationOperation::FillLfsPointers {});
    ask(&client, filled).await.unwrap();
    let arguments = ["gv", "--remote", root.path().to_str().unwrap(), "--grant", GRANT, "status"];
    let cli = Cli::try_parse_from(arguments).unwrap();
    let agent = Box::pin(Target::open(&cli.global)).await.unwrap();
    let alone = LEFT_FILES_NOTICE.write().await;
    Box::pin(load_remote_files(&agent, true)).await;
    agent.close().await.unwrap();
    let message = take_left_files().unwrap();
    drop(alone);
    assert!(message.contains(LARGE_FILE) && message.contains("use Download"), "{message}");
    assert_eq!(forge.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(left_files(&client, false).await.is_empty());

    let (first, rest) = CONTENT.split_at(4);
    let (_, wrong) = OTHER_CONTENT.split_at(4);
    for (offset, bytes) in [(4, wrong), (3, rest), (5, rest)] {
        assert_eq!(send(&client, &blob, Some((0, first))).await, Ok(false));
        let refused = send(&client, &blob, Some((offset, bytes))).await.unwrap_err();
        assert_eq!(refused, "lfs_download_content_mismatch");
        assert_eq!(uploads(&repository), 0);
    }

    let other = connect(root.path()).await;
    assert_eq!(send(&client, &blob, Some((0, first))).await, Ok(false));
    let refused = send(&other, &blob, Some((0, first))).await.unwrap_err();
    assert_eq!(refused, "lfs_download_already_running");
    assert_eq!(send(&client, &blob, None).await, Ok(false));
    assert_eq!(uploads(&repository), 0);

    assert_eq!(send(&other, &blob, Some((0, first))).await, Ok(false));
    assert_eq!(uploads(&repository), 1);
    other.shutdown().await.unwrap();
    tokio::time::timeout(UPLOAD_LIMIT, async {
        while uploads(&repository) > 0 {
            tokio::time::sleep(UPLOAD_POLL).await;
        }
    })
    .await
    .expect("the upload of a lost connection stayed");

    assert_eq!(std::fs::read_to_string(&written).unwrap(), pointer);
    assert_eq!(send(&client, &blob, Some((0, first))).await, Ok(false));
    assert_eq!(send(&client, &blob, Some((4, rest))).await, Ok(true));
    assert_eq!(std::fs::read(&written).unwrap(), CONTENT);
    assert_eq!(uploads(&repository), 0);
    assert!(left_files(&client, false).await.is_empty());
    assert_eq!(forge.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(!asked.exists());
}

#[tokio::test]
async fn a_server_named_by_lfsconfig_is_left_to_the_app_and_told_apart() {
    let root = setup();
    let repository = Repository::open(root.path().join("repository")).unwrap();
    repository.remote("origin", "https://forge.example.test/team/files.git").unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("filter.lfs.process", "git-lfs filter-process").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let pointer = pointer_to(CONTENT);
    let settings = format!("[lfs]\n\turl = {LFSCONFIG_SERVER}\n");
    let files = [
        (".gitattributes", "*.bin filter=lfs\n"),
        (".lfsconfig", settings.as_str()),
        (LARGE_FILE, pointer.as_str()),
    ];
    let base = repository.head().unwrap().target();
    let target = test_support::commit_blobs(&repository, None, base, &files, "Large file");

    let _daemon = start_daemon(root.path()).await;
    let commit = target.to_string();
    let reply = Box::pin(gv_remote(root.path(), &["checkout", "--commit", &commit])).await;
    assert_eq!(reply["status"], REPLY_SUCCESS, "{reply}");

    let client = connect(root.path()).await;
    let filled = RepositoryOperation::Mutation(MutationOperation::FillLfsPointers {});
    ask(&client, filled).await.unwrap();
    let named = left_files(&client, false).await;
    assert_eq!(named.len(), 1, "{named:?}");
    assert_eq!((named[0].path.as_str(), &named[0].reason), (LARGE_FILE, &None));
    let operation = ReadOperation::LfsDownloadInfo {
        blob_oid: named[0].blob_oid.clone(),
        preview: None,
        remote_name: None,
    };
    let RepositoryResult::Read(ReadResult::LfsDownloadInfo(info)) =
        ask(&client, RepositoryOperation::Read(operation)).await.unwrap()
    else {
        panic!("wrong result for the download info");
    };
    assert_eq!((info.endpoint_url.as_str(), info.named_by_repository), (LFSCONFIG_SERVER, true));
}
