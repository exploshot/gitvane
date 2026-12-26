use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Args;
use git_engine::{LeftPointer, LfsFile, LfsPermission};
use gitvane_core::lfs_checkout::{
    LfsReports, install_lfs_checkout, left_pointer_lines, split_questions,
};
use gitvane_core::lfs_download::LfsDownloads;
use gitvane_core::remote_lfs::{NamedFiles, RemoteWorkspace, named_files};
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::{LfsAllowance, LfsDownloadRequest, LfsDownloadResult};
use std::io::IsTerminal;
use std::sync::{Arc, Mutex, MutexGuard};
use workspace_runtime::lfs_files::{LfsHost, left_files_of};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const LEFT_AS_POINTERS: &str = "these Git LFS files stayed pointers";
const ALLOWED_BY: &str = "to download them this once, run";
const REMEMBERED_BY: &str =
    "to sign in there, remember this address for the workspace and download them, run";
const ONCE_WITHOUT_SIGN_IN: &str = "this is not the remembered address; to download them there this once, without a sign-in, and send them to the remote computer, run";
const RECEIVES_FILES: &str =
    "; the remote computer then receives the files of the repository there";
const INSIDE: &str = " (inside a private network or on this computer)";
const NOT_NAMED: &str = "warning: the Git LFS files of the daemon were not downloaded";
const PULL_COMMAND: &str = "gv lfs pull";
const SERVER_FLAG: &str = "--allow-server";
const STORAGE_FLAG: &str = "--allow-storage";
const PRIVATE_SERVER_FLAG: &str = "--allow-private-server";
const INSTEAD_OF_FLAG: &str = "--instead-of";
const QUOTE: char = '\'';
const QUOTED_QUOTE: &str = "'\\''";
const BYTES_PER_MEBIBYTE: u64 = 1024 * 1024;

struct Left {
    files: Vec<String>,
    permissions: Vec<String>,
}

static LEFT: Mutex<Left> = Mutex::new(Left { files: Vec::new(), permissions: Vec::new() });

fn left() -> MutexGuard<'static, Left> {
    match LEFT.lock() {
        Ok(left) => left,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub fn install() -> Result<(), Error> {
    install_lfs_checkout(
        Box::new(|| Ok(Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?))),
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal(),
        LfsReports {
            started: Box::new(|transfer| {
                announce(transfer.sends, transfer.objects, transfer.bytes)
            }),
            left: Box::new(|_, files| remember(files)),
        },
    )
}

fn remember(files: Vec<LeftPointer>) {
    let mut left = left();
    left.files.extend(left_pointer_lines(&files));
    let (questions, _) = split_questions(files);
    left.permissions.extend(questions.iter().map(|question| permission_line(&question.permission)));
}

#[derive(Debug, Args, Default, Clone, PartialEq, Eq)]
pub struct LfsPushArgs {
    #[arg(long = "allow-server", value_name = "HOST", value_parser = crate::parse_text, help = "Upload Git LFS files to this exact server named by the repository, for this push only, without a sign-in")]
    server: Option<String>,
    #[arg(long = "allow-private-server", value_name = "HOST", value_parser = crate::parse_text, help = "Upload to this exact server named by the repository inside a private network, for this push only, without a sign-in")]
    private_server: Option<String>,
    #[arg(long = "allow-storage", value_name = "HOST", value_parser = crate::parse_text, help = "Upload to private storage at this exact host, for this push only, without a sign-in")]
    storage: Option<String>,
}

impl LfsPushArgs {
    pub fn allowances(self) -> Vec<LfsAllowance> {
        let Self { server, private_server, storage } = self;
        let server = server.map(LfsAllowance::Server);
        let private_server = private_server.map(LfsAllowance::ServerInside);
        let storage = storage.map(LfsAllowance::Storage);
        [server, private_server, storage].into_iter().flatten().collect()
    }
}

pub fn with_push_permission(failure: Failure) -> Failure {
    let Failure::Local(error) = &failure else { return failure };
    let Some(permission) = LfsPermission::asked_by(error) else { return failure };
    let flag = match permission.push_allowance() {
        Some(LfsAllowance::Server(_)) => SERVER_FLAG,
        Some(LfsAllowance::ServerInside(_)) => PRIVATE_SERVER_FLAG,
        Some(LfsAllowance::Storage(_)) => STORAGE_FLAG,
        None => return failure,
    };
    let origin = shell_word(permission.origin());
    Failure::Host {
        code: failure.code().to_owned(),
        class: failure.class(),
        message: format!(
            "{}\nto upload there this once, push again with {flag} {origin}",
            failure.message()
        ),
    }
}

pub fn permission_line(permission: &LfsPermission) -> String {
    let (explained, flag) = match permission {
        LfsPermission::Server(_) => (ALLOWED_BY, SERVER_FLAG),
        LfsPermission::ServerInside(_) => (ALLOWED_BY, PRIVATE_SERVER_FLAG),
        LfsPermission::Storage(_) => (ALLOWED_BY, STORAGE_FLAG),
        LfsPermission::Workspace { is_inside, .. } => (REMEMBERED_BY, workspace_flag(*is_inside)),
        LfsPermission::WorkspaceOnce { is_inside, .. } => {
            (ONCE_WITHOUT_SIGN_IN, workspace_flag(*is_inside))
        }
    };
    let place = match permission {
        LfsPermission::Workspace { is_inside: true, .. }
        | LfsPermission::WorkspaceOnce { is_inside: true, .. } => INSIDE,
        _ => "",
    };
    let command = format!("{PULL_COMMAND} {flag} {}", shell_word(permission.origin()));
    match permission {
        LfsPermission::Workspace { .. } => {
            format!("{explained}{place}: {command}{RECEIVES_FILES}")
        }
        LfsPermission::WorkspaceOnce { remembered, .. } => {
            format!("{explained}{place}: {command} {INSTEAD_OF_FLAG} {}", shell_word(remembered))
        }
        _ => format!("{explained}: {command}"),
    }
}

fn workspace_flag(is_inside: bool) -> &'static str {
    if is_inside { STORAGE_FLAG } else { SERVER_FLAG }
}

fn shell_word(text: &str) -> String {
    format!("{QUOTE}{}{QUOTE}", text.replace(QUOTE, QUOTED_QUOTE))
}

fn announce(sends: bool, objects: usize, bytes: u64) {
    if std::io::stderr().is_terminal() {
        let size = bytes.div_ceil(BYTES_PER_MEBIBYTE);
        let direction = if sends { "uploading" } else { "downloading" };
        eprintln!("{direction} {objects} Git LFS files ({size} MiB)");
    }
}

pub struct SilentProgress;

impl providers::lfs::LfsProgress for SilentProgress {
    fn received(&self, _bytes: u64) {}

    fn cancelled(&self) -> bool {
        false
    }
}

struct DaemonHost<'a>(&'a Target);

impl LfsHost for DaemonHost<'_> {
    async fn read(&self, operation: ReadOperation) -> Result<ReadResult, Error> {
        self.0.read(operation).await.map_err(Failure::into_error)
    }

    async fn mutate(&self, operation: MutationOperation) -> Result<MutationResult, Error> {
        self.0.mutate(operation).await.map_err(Failure::into_error)
    }
}

fn workspace<'a>(
    target: &'a Target,
    endpoint: &'a str,
) -> Result<RemoteWorkspace<'a, DaemonHost<'a>>, Error> {
    let store = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    Ok(RemoteWorkspace { host: DaemonHost(target), store, endpoint })
}

pub async fn download_for_remote(
    target: &Target,
    request: &LfsDownloadRequest,
) -> Result<LfsDownloadResult, Failure> {
    let endpoint = target.remote_workspace()?;
    let workspace = workspace(target, &endpoint)?;
    Ok(workspace.download_object(&LfsDownloads::new(), request, &SilentProgress).await?)
}

async fn fill_remote_files(
    target: &Target,
    files: Vec<LfsFile>,
    permission: Option<&LfsPermission>,
) -> Result<Vec<LeftPointer>, Failure> {
    let endpoint = target.remote_workspace()?;
    let workspace = workspace(target, &endpoint)?;
    let bytes = files.iter().map(|file| file.object.size()).fold(0, u64::saturating_add);
    announce(false, files.len(), bytes);
    Ok(workspace.fill_pointers(&LfsDownloads::new(), files, permission, &SilentProgress).await?)
}

async fn load_named_files(
    target: &Target,
    permission: Option<&LfsPermission>,
    is_agent: bool,
) -> Result<usize, Failure> {
    let NamedFiles { missing, lines } =
        named_files(left_files_of(&DaemonHost(target), false).await?)?;
    left().files.extend(lines);
    if missing.is_empty() {
        return Ok(0);
    }
    if is_agent {
        let reason = Error::LfsDownload { host: None, reason: LfsDownloadRefusal::RemoteWorkspace };
        let leave = |file| LeftPointer { file, reason: reason.clone() };
        remember(missing.into_iter().map(leave).collect());
        return Ok(0);
    }
    let named = missing.len();
    let unfilled = fill_remote_files(target, missing, permission).await?;
    let filled = named - unfilled.len();
    remember(unfilled);
    Ok(filled)
}

pub async fn load_remote_files(target: &Target, is_agent: bool) {
    if let Err(failure) = Box::pin(load_named_files(target, None, is_agent)).await {
        eprintln!("{NOT_NAMED}: {}", crate::output::terminal_safe_field(&failure.message()));
    }
}

pub async fn pull_for_remote(
    target: &Target,
    permission: Option<&LfsPermission>,
) -> Result<usize, Failure> {
    let filled =
        target.mutate(MutationOperation::FillLfsPointers {}).await?.into_fill_lfs_pointers()?;
    Ok(filled + load_named_files(target, permission, false).await?)
}

pub fn take_left_files() -> Option<String> {
    let (mut files, mut permissions) = {
        let mut left = left();
        (std::mem::take(&mut left.files), std::mem::take(&mut left.permissions))
    };
    for lines in [&mut files, &mut permissions] {
        lines.sort();
        lines.dedup();
    }
    (!files.is_empty()).then(|| {
        files.append(&mut permissions);
        format!("{LEFT_AS_POINTERS}:\n{}", files.join("\n"))
    })
}

pub async fn naming_left_files(
    run: impl Future<Output = Result<Output, Failure>>,
) -> Result<Output, Failure> {
    let outcome = run.await;
    let Some(named) = take_left_files() else { return outcome };
    match outcome {
        Ok(output) => {
            let warning = match output.warning() {
                Some(warning) => format!("{warning}\n{named}"),
                None => named,
            };
            Ok(output.with_warning(Some(warning)))
        }
        Err(failure) => {
            eprintln!("{}", crate::output::terminal_safe(&named));
            Err(failure)
        }
    }
}
