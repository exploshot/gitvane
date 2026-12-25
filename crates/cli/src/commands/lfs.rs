use crate::data_dir;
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

crate::value_enum! { pub enum PreviewArg => LfsPreviewUse {
    Image,
    Text,
    Uasset,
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
    },
    #[command(about = "Download the files of this checkout that are still Git LFS pointers")]
    Pull {
        #[arg(long, value_name = "HOST", conflicts_with = "allow_storage", value_parser = crate::parse_text, help = "Allow this exact server named by the repository for this call only, without a sign-in")]
        allow_server: Option<String>,
        #[arg(long, value_name = "HOST", value_parser = crate::parse_text, help = "Allow private storage at this exact host for this call only, without a sign-in")]
        allow_storage: Option<String>,
    },
}

struct SilentProgress;

impl providers::lfs::LfsProgress for SilentProgress {
    fn received(&self, _bytes: u64) {}

    fn cancelled(&self) -> bool {
        false
    }
}

pub async fn run(command: LfsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        LfsCommand::Download { object, remote_name, preview, allow_server, allow_storage } => {
            download(
                target,
                LfsDownloadRequest {
                    blob_oid: object,
                    remote_name,
                    preview: preview.into(),
                    allow_server,
                    allow_storage,
                },
            )
            .await
        }
        LfsCommand::Pull { allow_server, allow_storage } => {
            let permission = allow_server
                .map(LfsPermission::Server)
                .or_else(|| allow_storage.map(LfsPermission::Storage));
            pull(target, permission).await
        }
    }
}

async fn pull(target: &Target, permission: Option<LfsPermission>) -> Result<Output, Failure> {
    let files = target
        .local()?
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
        .await?;
    Output::new(
        PULL_COMMAND,
        &OperationResult { operation: PULL_COMMAND, data: files },
        format!("downloaded {files} files\n"),
    )
}

async fn download(target: &Target, request: LfsDownloadRequest) -> Result<Output, Failure> {
    let local = target.local()?;
    let repo_path = local.repository_path()?.to_owned();
    let common_directory = local.common_directory().to_path_buf();
    let downloads = gitvane_core::lfs_download::LfsDownloads::new();
    let result = gitvane_core::lfs_download::download_lfs_object(
        &downloads,
        Box::new(|| Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))),
        common_directory,
        &repo_path,
        &request,
        &SilentProgress,
    )
    .await?;
    let text = summary(&result);
    Output::new(
        DOWNLOAD_COMMAND,
        &OperationResult { operation: DOWNLOAD_COMMAND, data: result },
        text,
    )
}

fn summary(result: &LfsDownloadResult) -> String {
    if result.already_present {
        return "already on this computer\n".to_owned();
    }
    match &result.host {
        Some(host) => format!("downloaded {} bytes from {host}\n", result.size),
        None => format!("downloaded {} bytes\n", result.size),
    }
}
