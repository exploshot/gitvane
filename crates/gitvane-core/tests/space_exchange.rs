use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use test_support::commit_blob_tree;

use futures_util::{SinkExt, StreamExt};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::space_service::{SpaceDeletion, SpaceService};
use providers::gitvane_account::{
    DeviceCredential, OsGitVaneAccountStore, RelayClient, RelayOrigin,
};
use providers::oauth::secret::OAuthSecret;
use serde_json::{Value, json};
use shared_errors::{Error, RelayRefusal, RelaySpaceError};
use store::SqlStore;
use team_docs::{AdmissionCode, DeviceId, KeyVault, Seat, SpaceId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use workspace_runtime::branch_review::BranchReview;
use workspace_runtime::code_notes::{CodeNoteDraft, CodeNotes};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::space_admin::Removal;
use workspace_runtime::team_identity::{local_device, trust_scope_at};

#[path = "common/local_transport.rs"]
mod local_transport;
#[path = "../../workspace-runtime/tests/common/memory_key_vault.rs"]
mod memory_key_vault;
#[path = "common/memory_keychain.rs"]
mod memory_keychain;

use local_transport::LocalTransport;
use memory_key_vault::memory_vault;
use memory_keychain::MemoryKeychain;

const SPACE: &str = "11111111-2222-4333-8444-555555555555";
const OWNER: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const GUEST: &str = "bbbbbbbb-0000-4000-8000-000000000002";
const INVITE: &str = "fixture-invite-never-live";
const SYNC_REQUEST: &[u8] = b"GET /v1/sync";
const BRANCH: &str = "confidential-branch";
const COMMENT: &str = "a comment the relay must not read";
const REPLY: &str = "an answer the relay must not read";
const OWNER_LABEL: &str = "owner laptop label";
const GUEST_LABEL: &str = "guest laptop label";
const NOTE: &str = "a note on a line of code";

#[derive(Default)]
struct Relay {
    devices: BTreeMap<&'static str, String>,
    members: BTreeSet<&'static str>,
    blobs: BTreeMap<String, String>,
    entries: Vec<String>,
    seen: Vec<Vec<u8>>,
}

type Shared = Arc<Mutex<Relay>>;

fn account_of(authorization: &str) -> &'static str {
    [OWNER, GUEST]
        .into_iter()
        .find(|account| authorization == format!("Bearer {account}"))
        .expect("known account")
}

impl Relay {
    fn http(&mut self, account: &'static str, line: &str, body: &str) -> (&'static str, Value) {
        let devices = format!("GET /v1/spaces/{SPACE}/devices");
        let invites = format!("POST /v1/spaces/{SPACE}/invites");
        let guest = format!("DELETE /v1/spaces/{SPACE}/members/{GUEST}");
        match line {
            "POST /v1/spaces" => {
                self.members.insert(account);
                ("201 Created", json!({"id": SPACE}))
            }
            "POST /v1/invites/accept" => {
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"token": INVITE}));
                self.members.insert(account);
                ("200 OK", json!({"id": SPACE}))
            }
            line if line == invites => ("201 Created", json!({"token": INVITE})),
            line if line == devices => {
                let listed: Vec<Value> = self
                    .devices
                    .iter()
                    .filter(|(account, _)| self.members.contains(*account))
                    .map(|(account, key)| {
                        json!({"endpoint_key": key, "account_id": account, "active": true})
                    })
                    .collect();
                ("200 OK", json!({"devices": listed, "next": null}))
            }
            "GET /v1/spaces" => {
                let role = if account == OWNER { "owner" } else { "writer" };
                let listed: Vec<Value> = self
                    .members
                    .get(account)
                    .map(|_| json!({"id": SPACE, "role": role}))
                    .into_iter()
                    .collect();
                ("200 OK", Value::Array(listed))
            }
            line if line == guest => {
                self.members.remove(GUEST);
                ("204 No Content", Value::Null)
            }
            other => panic!("unexpected request {other}"),
        }
    }

    fn sync(&mut self, account: &'static str, request: &Value) -> Value {
        if request["op"] == "watch" {
            return json!({"ev": "watching"});
        }
        assert_eq!(request["space"], SPACE);
        if !self.members.contains(account) {
            return json!({"ev": "error", "code": "forbidden"});
        }
        let text = |field: &str| request[field].as_str().unwrap().to_owned();
        match request["op"].as_str().unwrap() {
            "put" => {
                let bytes = openssl::base64::decode_block(&text("data")).unwrap();
                let hash = blake3::hash(&bytes).to_hex().to_string();
                self.seen.push(bytes);
                self.blobs.insert(hash.clone(), text("data"));
                json!({"ev": "put_ok", "hash": hash})
            }
            "get" => {
                json!({"ev": "blob", "hash": text("hash"), "data": self.blobs[&text("hash")]})
            }
            "append" => {
                assert!(self.blobs.contains_key(&text("blob")));
                self.entries.push(text("blob"));
                json!({"ev": "appended", "seq": self.entries.len()})
            }
            "subscribe" => {
                let after = request["after"].as_u64().unwrap();
                let entries: Vec<Value> = (1_u64..)
                    .zip(&self.entries)
                    .filter(|(seq, _)| *seq > after)
                    .map(|(seq, blob)| json!({"seq": seq, "blob": blob}))
                    .collect();
                json!({"ev": "entries", "space": SPACE, "entries": entries})
            }
            other => panic!("unexpected operation {other}"),
        }
    }
}

struct Authorized<'a>(&'a mut Option<&'static str>);

impl Callback for Authorized<'_> {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        *self.0 = Some(account_of(request.headers()["authorization"].to_str().unwrap()));
        Ok(response)
    }
}

async fn serve_sync(relay: Shared, stream: TcpStream) {
    let mut account = None;
    let accepted = tokio_tungstenite::accept_hdr_async(stream, Authorized(&mut account)).await;
    let (mut socket, account) = (accepted.unwrap(), account.unwrap());
    while let Some(Ok(message)) = socket.next().await {
        let Message::Text(text) = message else { continue };
        let request = serde_json::from_str(&text).unwrap();
        let answer = {
            let mut relay = relay.lock().unwrap();
            relay.seen.push(text.as_bytes().to_vec());
            relay.sync(account, &request)
        };
        if socket.send(Message::Text(answer.to_string().into())).await.is_err() {
            return;
        }
    }
}

async fn serve_http(relay: Shared, mut stream: TcpStream) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let header = |name: &str| {
        head.lines().find_map(|line| {
            let (known, value) = line.split_once(": ")?;
            known.eq_ignore_ascii_case(name).then(|| value.to_owned())
        })
    };
    let length = header("content-length").map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    let line = head.lines().next().unwrap().strip_suffix(" HTTP/1.1").unwrap();
    let account = account_of(&header("authorization").unwrap());
    let (status, answer) = {
        let mut relay = relay.lock().unwrap();
        relay.seen.push([head.as_bytes(), &body].concat());
        relay.http(account, line, std::str::from_utf8(&body).unwrap())
    };
    let answer = if answer.is_null() { String::new() } else { answer.to_string() };
    let length = answer.len();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{answer}"
    );
    stream.write_all(reply.as_bytes()).await.unwrap();
}

async fn start_relay() -> (Shared, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let relay = Shared::default();
    let served = Arc::clone(&relay);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let relay = Arc::clone(&served);
            tokio::spawn(async move {
                let mut start = [0; SYNC_REQUEST.len()];
                while stream.peek(&mut start).await.unwrap() < start.len() {
                    tokio::task::yield_now().await;
                }
                if start == SYNC_REQUEST {
                    serve_sync(relay, stream).await;
                } else {
                    serve_http(relay, stream).await;
                }
            });
        }
    });
    (relay, origin)
}

struct Profile {
    _directory: tempfile::TempDir,
    path: PathBuf,
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    device: DeviceId,
    service: SpaceService,
}

impl Profile {
    fn new(relay: &Shared, origin: &str, account: &'static str, remote: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let clone = directory.path().join("clone");
        git2::Repository::clone(remote, &clone).unwrap();
        let path = clone.canonicalize().unwrap();
        let store = store::open_app_sql_store(&directory.path().join("data")).unwrap();
        let store = Arc::new(store);
        let vault = memory_vault();
        let device = local_device(vault.as_ref()).unwrap().device_id();
        relay.lock().unwrap().devices.insert(account, device.to_hex());
        let origin = RelayOrigin::parse(origin).unwrap();
        let credentials =
            OsGitVaneAccountStore::with_keychain(&origin, Arc::new(MemoryKeychain::default()));
        let credential = DeviceCredential {
            device_id: account.to_owned(),
            token: OAuthSecret::new(account).unwrap(),
        };
        credentials.save(&credential).unwrap();
        let transport = Arc::new(LocalTransport::new().unwrap());
        let account = GitVaneAccountRelay::with_key_vault(
            RelayClient::new(transport, origin),
            credentials,
            Arc::clone(&vault),
        );
        let service = SpaceService::new(Arc::new(account), Arc::clone(&store));
        Self { _directory: directory, path, store, vault, device, service }
    }

    fn review(&self) -> BranchReview {
        let scope = RepositoryScope::default();
        let granted = repository_identity_from_directory(&self.path).unwrap();
        scope.grant_repository_identity(granted, &self.path, GrantSource::UserDialog).unwrap();
        let admission = Arc::new(scope.admit(&self.path).unwrap());
        BranchReview::open(Arc::clone(&self.store), Arc::clone(&self.vault), &admission, BRANCH)
            .unwrap()
    }

    async fn comments(&self) -> BTreeSet<String> {
        let threads = self.review().snapshot().await.unwrap().threads;
        threads.into_iter().flat_map(|thread| thread.comments).map(|comment| comment.body).collect()
    }

    async fn link(&self, space: SpaceId) {
        let path = self.path.to_str().unwrap().to_owned();
        assert!(self.service.link(space, path, false, None).await.unwrap().linked);
    }
}

fn remote_repository(directory: &tempfile::TempDir) -> String {
    let remote = git2::Repository::init_bare(directory.path()).unwrap();
    let author =
        git2::Signature::new("author", "author@example.com", &git2::Time::new(1, 0)).unwrap();
    let branch = format!("refs/heads/{BRANCH}");
    commit_blob_tree(&remote, Some(&branch), &[], &[("src.txt", "one\n")], "first", &author);
    remote.set_head(&branch).unwrap();
    remote.path().to_str().unwrap().to_owned()
}

async fn shared_space(owner: &Profile, guest: &Profile) -> SpaceId {
    let created = owner.service.create(OWNER_LABEL).await.unwrap();
    let space = SpaceId::from_hex(&created.space_id).unwrap();
    let code = guest.service.device_code(GUEST_LABEL).await.unwrap();
    let pasted = owner.service.read_device(space, &code).await.unwrap();
    assert_eq!((pasted.device(), pasted.label()), (guest.device, GUEST_LABEL));
    let admission = owner.service.admit(space, &pasted, Seat::NewMember).await.unwrap();
    let admission = AdmissionCode::decode(&admission.encode().unwrap()).unwrap();
    let invitation = guest.service.read_invitation(&admission).await.unwrap();
    assert_eq!(invitation.inviter(), owner.service.device().await.unwrap());
    assert!(guest.service.list().await.unwrap().is_empty());
    assert_eq!(guest.service.join(invitation).await.unwrap().devices.len(), 2);
    space
}

#[tokio::test]
async fn a_member_who_does_not_own_the_space_leaves_it_and_the_owner_keeps_it() {
    let directory = tempfile::tempdir().unwrap();
    let remote = remote_repository(&directory);
    let (relay, origin) = start_relay().await;
    let owner = Profile::new(&relay, &origin, OWNER, &remote);
    let guest = Profile::new(&relay, &origin, GUEST, &remote);
    let space = shared_space(&owner, &guest).await;

    assert_eq!(owner.service.deletion(space).await.unwrap(), SpaceDeletion::Everywhere);
    assert_eq!(guest.service.deletion(space).await.unwrap(), SpaceDeletion::Membership);
    assert_eq!(guest.service.delete(space).await.unwrap(), SpaceDeletion::Membership);
    assert!(guest.service.list().await.unwrap().is_empty());
    assert_eq!(relay.lock().unwrap().members, BTreeSet::from([OWNER]));
    owner.service.sync(space).await.unwrap();
}

#[tokio::test]
async fn two_profiles_exchange_a_branch_review_that_the_relay_cannot_read() {
    let directory = tempfile::tempdir().unwrap();
    let remote = remote_repository(&directory);
    let (relay, origin) = start_relay().await;
    let owner = Profile::new(&relay, &origin, OWNER, &remote);
    let guest = Profile::new(&relay, &origin, GUEST, &remote);

    let space = shared_space(&owner, &guest).await;

    let thread = owner.review().open_thread("src.txt", 1, COMMENT).await.unwrap();
    owner.link(space).await;
    guest.link(space).await;
    assert_eq!(owner.service.sync(space).await.unwrap().outcome.published, 1);
    guest.service.sync(space).await.unwrap();
    assert_eq!(guest.comments().await, [COMMENT.to_owned()].into());
    guest.review().reply(&thread, REPLY).await.unwrap();
    assert_eq!(guest.service.sync(space).await.unwrap().outcome.published, 1);
    owner.service.sync(space).await.unwrap();
    assert_eq!(owner.comments().await, [COMMENT.to_owned(), REPLY.to_owned()].into());

    let removal = Removal::MemberOf(guest.device);
    let removed = owner.service.remove(space, removal).await.unwrap();
    assert!(removed.access_refused.is_none() && removed.access_pending.is_none());
    assert_eq!(owner.service.members(space).await.unwrap().devices.len(), 1);
    let forbidden = RelaySpaceError::Relay(RelayRefusal::Forbidden);
    assert!(matches!(
        guest.service.sync(space).await,
        Err(Error::RelaySpace { reason }) if reason == forbidden
    ));

    let documents = store::list_space_documents(&owner.store, space.as_bytes()).unwrap();
    assert_eq!(documents.len(), 2);
    let relay = relay.lock().unwrap();
    assert!(relay.entries.len() >= 4, "{}", relay.entries.len());
    let names = [&documents[0].name, &documents[1].name];
    for secret in [COMMENT, REPLY, BRANCH, OWNER_LABEL, GUEST_LABEL]
        .into_iter()
        .chain(names.iter().map(|name| name.as_str()))
    {
        for bytes in &relay.seen {
            assert!(!String::from_utf8_lossy(bytes).contains(secret), "{secret}");
        }
    }
}

fn add_note(profile: &Profile) {
    let draft = CodeNoteDraft {
        path: "src.txt".to_owned(),
        lines: Some((1, 1)),
        text: NOTE.to_owned(),
        agent: None,
        checked: None,
    };
    let path = profile.path.to_str().unwrap();
    CodeNotes::new(&profile.store, path).add(profile.vault.as_ref(), draft).unwrap();
}

fn noted(profile: &Profile) -> Vec<String> {
    let path = profile.path.to_str().unwrap();
    let listing = CodeNotes::new(&profile.store, path).list(profile.vault.as_ref(), None).unwrap();
    assert!(listing.notes.iter().all(|entry| !entry.unknown_device));
    listing.notes.into_iter().map(|entry| entry.held.note.text).collect()
}

#[tokio::test]
async fn a_code_note_reaches_the_other_member_of_a_space() {
    let directory = tempfile::tempdir().unwrap();
    let remote = remote_repository(&directory);
    let (relay, origin) = start_relay().await;
    let owner = Profile::new(&relay, &origin, OWNER, &remote);
    let guest = Profile::new(&relay, &origin, GUEST, &remote);
    let space = shared_space(&owner, &guest).await;
    owner.link(space).await;
    guest.link(space).await;
    add_note(&owner);
    assert_eq!(owner.service.sync(space).await.unwrap().outcome.published, 1);
    guest.service.sync(space).await.unwrap();
    assert_eq!(noted(&guest), [NOTE]);
}

#[tokio::test]
async fn a_repository_linked_before_code_notes_sends_none() {
    let directory = tempfile::tempdir().unwrap();
    let remote = remote_repository(&directory);
    let (relay, origin) = start_relay().await;
    let owner = Profile::new(&relay, &origin, OWNER, &remote);
    let guest = Profile::new(&relay, &origin, GUEST, &remote);
    let space = shared_space(&owner, &guest).await;
    let path = owner.path.to_str().unwrap();
    let repository = trust_scope_at(&owner.store, path).unwrap();
    let root = git_engine::first_parent_root(path, "HEAD").unwrap();
    let link = store::StoredSpaceLink { root, space: *space.as_bytes() };
    store::link_space_repository(&owner.store, &repository, &link, None).unwrap();
    add_note(&owner);
    assert_eq!(noted(&owner), [NOTE]);
    assert_eq!(owner.service.sync(space).await.unwrap().outcome.published, 0);
    assert!(store::list_space_documents(&owner.store, space.as_bytes()).unwrap().is_empty());
}
