use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use git_engine::{
    CredentialRequest, GitCredential, LeftPointer, LfsEndpointSource, LfsFile, LfsObject,
    LfsPermission, RemoteIntent, lfs_origin,
};
use providers::lfs::{LfsEndpoint, LfsProgress, Reach};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use shared_types::remote_protocol::MAX_LFS_PART_BYTES;
use shared_types::{LeftLfsFile, LfsDownloadRequest, LfsDownloadResult, LfsPart};
use store::SqlStore;
use workspace_runtime::lfs_files::LfsHost;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

use crate::lfs_checkout::{concerns_one_object, named_lines};
use crate::lfs_download::{
    BATCH_CREDENTIAL_KINDS, LfsDownloads, cancelled, fetch_bytes, racing_cancel, request_action,
    run_blocking, stored_sign_in,
};
use crate::stack_submission_session::clone_credentials;

const OUTSIDE_REPOSITORIES: &str = "/";

pub struct RemoteWorkspace<'a, Host> {
    pub host: Host,
    pub store: Arc<SqlStore>,
    pub endpoint: &'a str,
}

pub struct NamedFiles {
    pub missing: Vec<LfsFile>,
    pub lines: Vec<String>,
}

pub fn named_files(files: Vec<LeftLfsFile>) -> Result<NamedFiles> {
    let mut missing = Vec::new();
    let mut refused = Vec::new();
    for LeftLfsFile { path, blob_oid, oid, size, reason } in files {
        match reason {
            Some(reason) => refused.push((path, reason)),
            None => {
                let object = LfsObject::from_pointer(&oid, size, None)?;
                missing.push(LfsFile { path: path.into(), blob_oid, object });
            }
        }
    }
    Ok(NamedFiles { missing, lines: named_lines(refused) })
}

#[derive(PartialEq, Eq)]
struct Named {
    url: String,
    by_repository: bool,
}

struct Server {
    named: Named,
    endpoint: LfsEndpoint,
    sign_in: Option<GitCredential>,
}

struct Batch<'a> {
    finished: u64,
    progress: &'a dyn LfsProgress,
}

impl LfsProgress for Batch<'_> {
    fn received(&self, bytes: u64) {
        self.progress.received(self.finished.saturating_add(bytes));
    }

    fn cancelled(&self) -> bool {
        self.progress.cancelled()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Remembered,
    OnceUnsigned,
}

fn needs_consent(address: &str, reach: Reach) -> Error {
    let reason = match reach {
        Reach::Outside => LfsDownloadRefusal::RemoteNeedsConsent,
        Reach::Inside => LfsDownloadRefusal::RemoteInsideNeedsConsent,
    };
    Error::LfsDownload { host: Some(address.to_owned()), reason }
}

fn confirm(
    store: &SqlStore,
    workspace: &str,
    address: &str,
    reach: Reach,
    request: &LfsDownloadRequest,
) -> Result<Access> {
    let is_inside = reach == Reach::Inside;
    let is_accepted = request.allow_server.as_deref() == Some(address)
        && (!is_inside || request.allow_storage.as_deref() == Some(address));
    match store::confirmed_lfs_address(store, workspace)? {
        Some(known) if known.address != address => {
            if is_accepted && request.instead_of.as_ref() == Some(&known.address) {
                return Ok(Access::OnceUnsigned);
            }
            let (address, remembered) = (address.to_owned(), known.address);
            return Err(Error::LfsAddressChanged { address, remembered, is_inside });
        }
        Some(known) if known.is_inside || !is_inside => return Ok(Access::Remembered),
        _ => {}
    }
    if !is_accepted || request.instead_of.is_some() {
        return Err(needs_consent(address, reach));
    }
    store::confirm_lfs_address(store, workspace, address, is_inside)?;
    Ok(Access::Remembered)
}

fn accept_named_by_repository(url: &str, reach: Reach, request: &LfsDownloadRequest) -> Result<()> {
    let url = url::Url::parse(url).map_err(|_| Error::LfsDownload {
        host: None,
        reason: LfsDownloadRefusal::EndpointInvalid,
    })?;
    let origin = lfs_origin(&url);
    let is_named = |allowed: &Option<String>| allowed.as_deref() == Some(origin.as_str());
    let is_inside = reach == Reach::Inside;
    if is_named(&request.allow_server) && (!is_inside || is_named(&request.allow_storage)) {
        return Ok(());
    }
    let reason = match reach {
        Reach::Outside => LfsDownloadRefusal::RepositoryNamesOtherServer,
        Reach::Inside => LfsDownloadRefusal::RepositoryServerInside,
    };
    Err(Error::LfsDownload { host: Some(origin), reason })
}

fn sign_in(store: Arc<SqlStore>, address: &str) -> Result<Option<GitCredential>> {
    let request = CredentialRequest::for_remote_url(
        address,
        None,
        BATCH_CREDENTIAL_KINDS,
        RemoteIntent::Fetch,
    )?;
    let accounts = clone_credentials(Box::new(move || Ok(Arc::clone(&store))));
    let accounts = accounts.for_repository(Path::new(OUTSIDE_REPOSITORIES), Arc::default());
    Ok(stored_sign_in(accounts, &request)?.map(|(credential, _)| credential))
}

impl<Host: LfsHost> RemoteWorkspace<'_, Host> {
    async fn send(&self, blob_oid: &str, part: Option<LfsPart>) -> Result<bool> {
        let operation = MutationOperation::StoreLfsObject { blob_oid: blob_oid.to_owned(), part };
        self.host.mutate(operation).await?.into_store_lfs_object()
    }

    async fn send_part(&self, blob_oid: &str, offset: usize, bytes: &[u8]) -> Result<bool> {
        let part = LfsPart { offset: offset as u64, bytes_base64: STANDARD.encode(bytes) };
        self.send(blob_oid, Some(part)).await
    }

    async fn server(
        &self,
        named: Named,
        request: &LfsDownloadRequest,
        progress: &dyn LfsProgress,
    ) -> Result<Server> {
        let source = LfsEndpointSource::from_remote_workspace(&named.url)?;
        let endpoint = LfsEndpoint::new(&source, request.allow_storage.as_deref())?;
        let reach = racing_cancel(progress, &request.blob_oid, endpoint.reach()).await?;
        let (access, sign_in) = if named.by_repository {
            accept_named_by_repository(source.url(), reach, request)?;
            (Access::OnceUnsigned, None)
        } else {
            let (store, request) = (Arc::clone(&self.store), request.clone());
            let (workspace, address) = (self.endpoint.to_owned(), source.url().to_owned());
            run_blocking(move || {
                let access = confirm(&store, &workspace, &address, reach, &request)?;
                let sign_in = match access {
                    Access::Remembered => sign_in(store, &address)?,
                    Access::OnceUnsigned => None,
                };
                Ok((access, sign_in))
            })
            .await?
        };
        let endpoint = endpoint.confirmed(reach, access == Access::Remembered);
        Ok(Server { named, endpoint, sign_in })
    }

    async fn deliver(
        &self,
        object: &LfsObject,
        request: &LfsDownloadRequest,
        server: &Server,
        progress: &dyn LfsProgress,
    ) -> Result<()> {
        let Server { endpoint, sign_in, .. } = server;
        let action = request_action(object, endpoint, sign_in.as_ref(), progress).await?;
        let bytes = fetch_bytes(&action, object, endpoint, progress).await?;
        for (index, part) in bytes.chunks(MAX_LFS_PART_BYTES).enumerate() {
            if progress.cancelled() {
                return Err(cancelled(object.oid()));
            }
            if self.send_part(&request.blob_oid, index * MAX_LFS_PART_BYTES, part).await? {
                return Ok(());
            }
        }
        Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::ContentMismatch })
    }

    async fn obtain(
        &self,
        object: &LfsObject,
        named: Named,
        request: &LfsDownloadRequest,
        progress: &dyn LfsProgress,
        known: &mut Option<Server>,
    ) -> Result<String> {
        let server = match known.take().filter(|known| known.named == named) {
            Some(server) => server,
            None => self.server(named, request, progress).await?,
        };
        let server = known.insert(server);
        self.deliver(object, request, server, progress).await?;
        Ok(server.endpoint.host().to_owned())
    }

    async fn download(
        &self,
        downloads: &LfsDownloads,
        request: &LfsDownloadRequest,
        progress: &dyn LfsProgress,
        known: &mut Option<Server>,
    ) -> Result<LfsDownloadResult> {
        let operation = ReadOperation::LfsDownloadInfo {
            blob_oid: request.blob_oid.clone(),
            preview: request.preview,
            remote_name: request.remote_name.clone(),
        };
        let info = racing_cancel(progress, &request.blob_oid, self.host.read(operation))
            .await?
            .into_lfs_download_info()?;
        let object = LfsObject::from_pointer(&info.oid, info.size, request.preview)?;
        let key = format!("{}:{}", self.endpoint, object.oid());
        let _reservation = downloads.reserve_when_free(&key, progress).await?;
        let _memory = downloads.memory_for(&object, progress).await?;
        if self.send_part(&request.blob_oid, 0, &[]).await? {
            return Ok(LfsDownloadResult {
                host: None,
                size: object.size(),
                already_present: true,
            });
        }
        let named = Named { url: info.endpoint_url, by_repository: info.named_by_repository };
        let delivered = self.obtain(&object, named, request, progress, known).await;
        if delivered.is_err()
            && let Err(error) = self.send(&request.blob_oid, None).await
        {
            tracing::debug!(%error, "the host was not told that a Git LFS upload ended");
        }
        Ok(LfsDownloadResult {
            host: Some(delivered?),
            size: object.size(),
            already_present: false,
        })
    }

    pub async fn download_object(
        &self,
        downloads: &LfsDownloads,
        request: &LfsDownloadRequest,
        progress: &dyn LfsProgress,
    ) -> Result<LfsDownloadResult> {
        self.download(downloads, request, progress, &mut None).await
    }

    pub async fn fill_pointers(
        &self,
        downloads: &LfsDownloads,
        files: Vec<LfsFile>,
        permission: Option<&LfsPermission>,
        progress: &dyn LfsProgress,
    ) -> Result<Vec<LeftPointer>> {
        let (allow_server, allow_storage, instead_of) = match permission {
            Some(LfsPermission::Workspace { address, is_inside }) => {
                (Some(address.clone()), is_inside.then(|| address.clone()), None)
            }
            Some(LfsPermission::WorkspaceOnce { address, remembered, is_inside }) => {
                let storage = is_inside.then(|| address.clone());
                (Some(address.clone()), storage, Some(remembered.clone()))
            }
            Some(LfsPermission::Storage(host)) => (None, Some(host.clone()), None),
            Some(LfsPermission::Server(origin)) => (Some(origin.clone()), None, None),
            Some(LfsPermission::ServerInside(origin)) => {
                (Some(origin.clone()), Some(origin.clone()), None)
            }
            None => (None, None, None),
        };
        let mut waiting: BTreeMap<String, Vec<LfsFile>> = BTreeMap::new();
        for file in files {
            waiting.entry(file.blob_oid.clone()).or_default().push(file);
        }
        let (mut left, mut server) = (Vec::new(), None);
        let mut batch = Batch { finished: 0, progress };
        while let Some((blob_oid, files)) = waiting.pop_first() {
            let request = LfsDownloadRequest {
                allow_server: allow_server.clone(),
                allow_storage: allow_storage.clone(),
                instead_of: instead_of.clone(),
                blob_oid,
                remote_name: None,
                preview: None,
            };
            let reason = match self.download(downloads, &request, &batch, &mut server).await {
                Ok(delivered) => {
                    batch.finished = batch.finished.saturating_add(delivered.size);
                    continue;
                }
                Err(error) if error.is_job_cancelled() => return Err(error),
                Err(error) => error,
            };
            let others = if concerns_one_object(&reason) {
                BTreeMap::new()
            } else {
                std::mem::take(&mut waiting)
            };
            left.extend(
                files
                    .into_iter()
                    .chain(others.into_values().flatten())
                    .map(|file| LeftPointer { file, reason: reason.clone() }),
            );
        }
        Ok(left)
    }
}
