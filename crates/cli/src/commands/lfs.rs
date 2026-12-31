use crate::copy;
use crate::data_dir;
use crate::lfs_checkout::{SilentProgress, download_for_remote, pull_for_remote};
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Subcommand;
use git_engine::{GitEnvironmentPolicy, LfsPermission};
use shared_errors::Error;
use shared_types::{LfsDownloadRequest, LfsDownloadResult, LfsPreviewUse};
use std::sync::Arc;
use workspace_runtime::jobs::MutationInterruption;

const DOWNLOAD_COMMAND: &str = "lfs.download";
const PULL_COMMAND: &str = "lfs.pull";
const ADDRESS_PREFIX: &str = "https://";

crate::value_enum! { pub enum PreviewArg => LfsPreviewUse {
    Image,
    Text,
    Uasset,
    Sound,
} }

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LfsCommand {
    #[command(about = "Download one Git LFS object into the local object store")]
    Download {
        #[arg(value_parser = crate::parse_text, help = "Git blob id of the LFS pointer file")]
        object: String,
        #[arg(value_name = super::REMOTE_VALUE, value_parser = crate::parse_text, help = "Remote to read the LFS endpoint from")]
        remote_name: Option<String>,
        #[arg(
            long,
            value_enum,
            default_value_t = PreviewArg::Image,
            help = "Preview use, which bounds the accepted object size"
        )]
        preview: PreviewArg,
        #[arg(long, value_parser = crate::parse_text, help = "Allow this exact repository-selected server host for this download only")]
        allow_server: Option<String>,
        #[arg(long, value_parser = crate::parse_text, help = "Allow private storage at this exact host for this download only")]
        allow_storage: Option<String>,
        #[arg(long, value_name = "ADDRESS", value_parser = crate::parse_text, help = "For a remote workspace: the remembered address that the allowed one differs from; it stays remembered and no sign-in is sent")]
        instead_of: Option<String>,
    },
    #[command(about = "Download the files of this checkout that are still Git LFS pointers")]
    Pull {
        #[arg(long, value_name = "HOST", conflicts_with_all = ["allow_storage", "allow_private_server"], value_parser = crate::parse_text, help = "Allow this exact server named by the repository for this call only, without a sign-in; for a remote workspace, remember this full address and sign in there")]
        allow_server: Option<String>,
        #[arg(long, value_name = "HOST", conflicts_with = "allow_storage", value_parser = crate::parse_text, help = "Allow this exact server named by the repository inside a private network for this call only, without a sign-in")]
        allow_private_server: Option<String>,
        #[arg(long, value_name = "HOST", value_parser = crate::parse_text, help = "Allow private storage at this exact host for this call only, without a sign-in; for a remote workspace, remember this full address inside a private network")]
        allow_storage: Option<String>,
        #[arg(long, value_name = "ADDRESS", conflicts_with = "allow_private_server", value_parser = crate::parse_text, help = "For a remote workspace: the remembered address that the allowed one differs from; it stays remembered and no sign-in is sent")]
        instead_of: Option<String>,
    },
}

pub async fn run(command: LfsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        LfsCommand::Download {
            object,
            remote_name,
            preview,
            allow_server,
            allow_storage,
            instead_of,
        } => {
            download(
                target,
                LfsDownloadRequest {
                    blob_oid: object,
                    remote_name,
                    preview: Some(preview.into()),
                    allow_server,
                    allow_storage,
                    instead_of,
                },
            )
            .await
        }
        LfsCommand::Pull { allow_server, allow_private_server, allow_storage, instead_of } => {
            let permission = match allow_private_server {
                Some(origin) => Some(LfsPermission::ServerInside(origin)),
                None => permission(allow_server, allow_storage, instead_of),
            };
            pull(target, permission).await
        }
    }
}

fn permission(
    server: Option<String>,
    storage: Option<String>,
    instead_of: Option<String>,
) -> Option<LfsPermission> {
    let workspace = |address, is_inside| match instead_of {
        Some(remembered) => LfsPermission::WorkspaceOnce { address, remembered, is_inside },
        None => LfsPermission::Workspace { address, is_inside },
    };
    match (server, storage) {
        (Some(address), _) if address.starts_with(ADDRESS_PREFIX) => {
            Some(workspace(address, false))
        }
        (_, Some(address)) if address.starts_with(ADDRESS_PREFIX) => Some(workspace(address, true)),
        (Some(host), _) => Some(LfsPermission::Server(host)),
        (None, Some(host)) => Some(LfsPermission::Storage(host)),
        (None, None) => None,
    }
}

async fn pull(target: &Target, permission: Option<LfsPermission>) -> Result<Output, Failure> {
    let files = match target {
        Target::Remote(_) => pull_for_remote(target, permission.as_ref()).await?,
        Target::Local(local) => {
            local
                .stack_mutation(MutationInterruption::Unsupported, move |path, context| {
                    context.checkpoint()?;
                    let path = path
                        .to_str()
                        .ok_or_else(|| Error::RepositoryPathUnavailable { path: path.clone() })?;
                    git_engine::fill_lfs_pointers(
                        path,
                        GitEnvironmentPolicy::HonourCaller,
                        None,
                        permission,
                    )
                })
                .await?
        }
    };
    Output::new(
        PULL_COMMAND,
        &OperationResult { operation: PULL_COMMAND, data: files },
        format!("{}\n", copy::lfs_pulled(files)),
    )
}

async fn download(target: &Target, request: LfsDownloadRequest) -> Result<Output, Failure> {
    let result = match target {
        Target::Remote(_) => download_for_remote(target, &request).await?,
        Target::Local(local) => {
            gitvane_core::lfs_download::download_lfs_object(
                &gitvane_core::lfs_download::LfsDownloads::new(),
                Box::new(|| Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))),
                local.common_directory().to_path_buf(),
                local.repository_path()?,
                &request,
                &SilentProgress,
            )
            .await?
        }
    };
    let text = summary(&result);
    Output::new(
        DOWNLOAD_COMMAND,
        &OperationResult { operation: DOWNLOAD_COMMAND, data: result },
        text,
    )
}

fn summary(result: &LfsDownloadResult) -> String {
    if result.already_present {
        return format!("{}\n", copy::LFS_PRESENT);
    }
    let text = match &result.host {
        Some(host) => copy::lfs_downloaded_from(result.size, host),
        None => copy::lfs_downloaded(result.size),
    };
    format!("{text}\n")
}
