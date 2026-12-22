use crate::GlobalArgs;
use crate::live_client;
use crate::reply::{Failure, Output, expect_variant, settle_live};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use clap::Subcommand;
use shared_errors::{Error, JobCancellationCause, MicroVmRefusal, MicroVmStage};
use shared_types::guest_artifact::GuestLayerFetch;
use shared_types::user_guest_layer::UserLayerBuildRequest;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use store::guest_layer_cache::GuestLayerStaging;
use tokio::io::AsyncReadExt;
use workspace_runtime::guest_layer_import::IMPORT_CHUNK_BYTES;
use workspace_runtime::guest_layers;
use workspace_runtime::live_control::{LiveOperation, LiveResult};

const STATUS_COMMAND: &str = "layer.status";
const FETCH_COMMAND: &str = "layer.fetch";
const IMPORT_COMMAND: &str = "layer.import";
const IMPORT_ABOUT: &str = "Import a guest layer from a local OCI layout directory";
const DIR_HELP: &str = "Directory holding blobs/sha256/<digest> files";
const IMPORT_ALL_HELP: &str = "Import the base and every optional guest layer";
const PRUNE_COMMAND: &str = "layer.prune";
const BUILD_COMMAND: &str = "layer.build";
const USER_STATUS_COMMAND: &str = "layer.user-status";
const ACTIVATE_COMMAND: &str = "layer.activate";
const REMOVE_COMMAND: &str = "layer.remove";
const STATUS_ABOUT: &str = "Show installed guest layers";
const FETCH_ABOUT: &str = "Fetch a guest layer from its pinned OCI artifact";
const PRUNE_ABOUT: &str = "Remove unreferenced cached guest layers";
const REMOVE_ABOUT: &str = "Remove installed guest layers";
const USER_REMOVE_COMMAND: &str = "layer.user-remove";
const USER_REMOVE_ABOUT: &str = "Remove a local user guest layer";
const GUEST_LAYER_NAMES: [&str; 6] =
    ["base", "codex", "claude-code", "rust-toolchain", "nix-builder", "antigravity"];
const NAME_HELP: &str = "Guest layer name";
const ALL_HELP: &str = "Fetch the base and every optional guest layer";
const REMOVE_ALL_HELP: &str = "Remove the base and every optional guest layer";
const MISSING_NAME: &str = "layer name is required";
const IMPORT_INTERRUPTED: &str = "guest layer import was interrupted";
const IMPORT_READ_OPERATION: &str = "guest_layer_import_read";
const STAGING_RETAINED: &str = "guest layer import staging was kept on the daemon and is reclaimed by the next import or prune";
const BUILD_ABOUT: &str = "Build an unsupported, unverified user guest layer";
const PACKAGES_HELP: &str = "Nixpkgs attributes to include";
const FLAKE_HELP: &str = "Pinned nixpkgs flake attribute, such as nixpkgs#ripgrep";
const UNVERIFIED_LABEL: &str = "unverified, unsupported";
const VERIFICATION_UNAVAILABLE: &str = "verification unavailable";
const VALUE_UNAVAILABLE: &str = "unavailable";
const INCOMPATIBLE_LABEL: &str = "incompatible with current base image";
const USER_STATUS_ABOUT: &str = "Show local user guest layers";
const ACTIVATE_ABOUT: &str = "Attach an unverified user guest layer to future agent runs";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum LayerCommand {
    #[command(about = STATUS_ABOUT)]
    Status,
    #[command(about = FETCH_ABOUT)]
    Fetch {
        #[arg(value_parser = crate::parse_text, required_unless_present = "all", help = NAME_HELP)]
        name: Option<String>,
        #[arg(long, conflicts_with = "name", help = ALL_HELP)]
        all: bool,
    },
    #[command(about = IMPORT_ABOUT)]
    Import {
        #[arg(help = DIR_HELP)]
        dir: PathBuf,
        #[arg(value_parser = crate::parse_text, required_unless_present = "all", help = NAME_HELP)]
        name: Option<String>,
        #[arg(long, conflicts_with = "name", help = IMPORT_ALL_HELP)]
        all: bool,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(value_parser = crate::parse_text, required_unless_present = "all", help = NAME_HELP)]
        name: Option<String>,
        #[arg(long, conflicts_with = "name", help = REMOVE_ALL_HELP)]
        all: bool,
    },
    #[command(about = PRUNE_ABOUT)]
    Prune,
    #[command(about = BUILD_ABOUT)]
    Build {
        #[arg(value_parser = crate::parse_text, help = NAME_HELP)]
        name: String,
        #[arg(long, num_args = 1.., conflicts_with = "flake_ref", required_unless_present = "flake_ref", help = PACKAGES_HELP)]
        packages: Vec<String>,
        #[arg(long, conflicts_with = "packages", required_unless_present = "packages", help = FLAKE_HELP)]
        flake_ref: Option<String>,
    },
    #[command(about = USER_STATUS_ABOUT)]
    UserStatus,
    #[command(about = ACTIVATE_ABOUT)]
    Activate {
        #[arg(help = NAME_HELP)]
        name: String,
    },
    #[command(about = USER_REMOVE_ABOUT)]
    UserRemove {
        #[arg(help = NAME_HELP)]
        name: String,
    },
}

pub async fn run(command: LayerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() || global.daemon.is_some() {
        return run_daemon(command, global).await;
    }
    let root = crate::data_dir::app_data_dir()?;
    match command {
        LayerCommand::Status => {
            let statuses = guest_layers::status(&root).await?;
            let text = status_text(&statuses);
            Output::new(STATUS_COMMAND, &statuses, text)
        }
        LayerCommand::Fetch { name, all } => {
            let fetcher = gitvane_core::guest_layers::fetcher(std::sync::Arc::new(
                store::open_peer_sql_store(&root)?,
            ))?;
            install_layers(&root, name, all, &fetcher, FETCH_COMMAND).await
        }
        LayerCommand::Import { dir, name, all } => {
            let source = providers::guest_layers::LocalGuestLayerSource::new(dir);
            install_layers(&root, name, all, &source, IMPORT_COMMAND).await
        }
        LayerCommand::Prune => {
            let removed = guest_layers::prune(&root).await?;
            Output::new(PRUNE_COMMAND, &removed, format!("{removed}\n"))
        }
        LayerCommand::Build { name, packages, flake_ref } => {
            let request = UserLayerBuildRequest { name, packages, flake_ref };
            request.validate()?;
            guest_layers::pinned_artifact(
                guest_layers::host_architecture()?,
                workspace_runtime::user_layers::NIX_BUILDER_LAYER_NAME,
            )?;
            let resource_dir =
                gitvane_core::agent_run_setup::discover_packaged_resource_directory()?
                    .ok_or_else(resource_unavailable)?;
            let status = gitvane_core::user_layers::build(&resource_dir, &root, request).await?;
            Output::new(BUILD_COMMAND, &status, user_layer_line(&status, "active"))
        }
        LayerCommand::UserStatus => {
            let statuses = workspace_runtime::user_layers::status(&root).await?;
            let text = user_status_text(&statuses);
            Output::new(USER_STATUS_COMMAND, &statuses, text)
        }
        LayerCommand::Activate { name } => {
            let status = workspace_runtime::user_layers::activate(&root, &name).await?;
            Output::new(ACTIVATE_COMMAND, &status, user_layer_line(&status, "active"))
        }
        LayerCommand::UserRemove { name } => {
            remove_user_local(&root, &name, USER_REMOVE_COMMAND).await
        }
        LayerCommand::Remove { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            if let Some(user) = name.as_deref().filter(|name| !GUEST_LAYER_NAMES.contains(name)) {
                return remove_user_local(&root, user, REMOVE_COMMAND).await;
            }
            let removed = guest_layers::remove(&root, name).await?;
            Output::new(REMOVE_COMMAND, &removed, format!("{removed}\n"))
        }
    }
}

async fn install_layers(
    root: &Path,
    name: Option<String>,
    all: bool,
    fetcher: &dyn GuestLayerFetch<GuestLayerStaging>,
    command: &'static str,
) -> Result<Output, Failure> {
    let statuses = if all {
        guest_layers::fetch_all(root, fetcher).await?
    } else {
        let name = name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?;
        vec![guest_layers::fetch(root, &name, fetcher).await?]
    };
    let text = installed_text(&statuses);
    Output::new(command, &statuses, text)
}

fn installed_text(statuses: &[guest_layers::GuestLayerStatus]) -> String {
    statuses.iter().map(|status| format!("{}\tinstalled\n", status.name)).collect()
}

async fn import_daemon(
    global: &GlobalArgs,
    dir: PathBuf,
    name: Option<String>,
    all: bool,
) -> Result<Output, Failure> {
    let names = if all {
        guest_layers::fetchable_names().map(str::to_owned).collect()
    } else {
        vec![name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?]
    };
    let source = providers::guest_layers::LocalGuestLayerSource::new(dir);
    let session = live_client::ControllerSession::open(global).await?;
    let imported = import_names(&session, &source, &names).await;
    let closed = session.close().await;
    let ((statuses, retained), warning) = settle_live(imported, closed)?;
    let warning = warning.or(retained.then(|| STAGING_RETAINED.to_owned()));
    let text = installed_text(&statuses);
    Ok(Output::new(IMPORT_COMMAND, &statuses, text)?.with_warning(warning))
}

async fn import_names(
    session: &live_client::ControllerSession,
    source: &providers::guest_layers::LocalGuestLayerSource,
    names: &[String],
) -> Result<(Vec<guest_layers::GuestLayerStatus>, bool), Failure> {
    let mut statuses = Vec::new();
    let mut retained = false;
    let mut signal = Box::pin(tokio::signal::ctrl_c());
    for name in names {
        let result = tokio::select! {
            result = session.call(LiveOperation::LayerImportBegin { name: name.clone() }) => result?,
            interrupt = &mut signal => return interrupted(interrupt),
        };
        expect_variant!(result, LiveResult::LayerImportStarted { token, needed }, IMPORT_COMMAND);
        let streamed = tokio::select! {
            streamed = stream_blobs(session, source, &token, &needed) => streamed,
            interrupt = &mut signal => interrupted(interrupt),
        };
        if let Err(failure) = streamed {
            let aborted = tokio::select! {
                aborted = session.call(LiveOperation::LayerImportAbort { token: token.clone() }) => {
                    aborted.map(|_| ())
                }
                interrupt = tokio::signal::ctrl_c() => interrupted(interrupt),
            };
            return settle_live(Err(failure), aborted).map(|(imported, _)| imported);
        }
        let result = tokio::select! {
            result = session.call(LiveOperation::LayerImportCommit { token }) => result?,
            interrupt = &mut signal => return interrupted(interrupt),
        };
        expect_variant!(
            result,
            LiveResult::LayerImported { status, staging_retained },
            IMPORT_COMMAND
        );
        statuses.push(status);
        retained |= staging_retained;
    }
    Ok((statuses, retained))
}

fn interrupted<T>(signal: std::io::Result<()>) -> Result<T, Failure> {
    signal.map_err(|error| Error::Ipc { detail: error.to_string() })?;
    Err(Error::JobCancelled {
        query_key: IMPORT_COMMAND.to_owned(),
        sequence: 0,
        reason: IMPORT_INTERRUPTED.to_owned(),
        cause: JobCancellationCause::RequestedByUser,
    }
    .into())
}

async fn stream_blobs(
    session: &live_client::ControllerSession,
    source: &providers::guest_layers::LocalGuestLayerSource,
    token: &str,
    needed_manifests: &[String],
) -> Result<(), Failure> {
    let mut digests = Vec::new();
    for manifest in needed_manifests {
        digests.push(manifest.clone());
        digests.extend(source.blob_digests(manifest)?);
    }
    let mut sent = HashSet::new();
    for digest in digests.into_iter().filter(|digest| sent.insert(digest.clone())) {
        let mut file = tokio::fs::File::from_std(
            source.open_blob(&digest, providers::guest_layers::MAX_LAYER_BYTES)?,
        );
        let mut buffer = vec![0_u8; IMPORT_CHUNK_BYTES];
        let mut offset = 0_u64;
        loop {
            let read = file.read(&mut buffer).await.map_err(|error| Error::Repo {
                operation: IMPORT_READ_OPERATION,
                path: None,
                detail: error.to_string(),
            })?;
            if read == 0 {
                break;
            }
            let result = session
                .call(LiveOperation::LayerImportChunk {
                    token: token.to_owned(),
                    digest: digest.clone(),
                    offset,
                    data: STANDARD.encode(&buffer[..read]),
                })
                .await?;
            expect_variant!(result, LiveResult::LayerImportAccepted, IMPORT_COMMAND);
            offset += read as u64;
        }
    }
    Ok(())
}

async fn run_daemon(command: LayerCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        LayerCommand::Status => {
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerStatus).await?;
            expect_variant!(result, LiveResult::LayerStatus(statuses), STATUS_COMMAND);
            let text = status_text(&statuses);
            Ok(Output::new(STATUS_COMMAND, &statuses, text)?.with_warning(warning))
        }
        LayerCommand::Fetch { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerFetch { name })
                    .await?;
            expect_variant!(result, LiveResult::LayerFetched(statuses), FETCH_COMMAND);
            let text = installed_text(&statuses);
            Ok(Output::new(FETCH_COMMAND, &statuses, text)?.with_warning(warning))
        }
        LayerCommand::Import { dir, name, all } => import_daemon(global, dir, name, all).await,
        LayerCommand::Prune => {
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerPrune).await?;
            expect_variant!(result, LiveResult::LayerPruned(removed), PRUNE_COMMAND);
            Ok(Output::new(PRUNE_COMMAND, &removed, format!("{removed}\n"))?.with_warning(warning))
        }
        LayerCommand::Build { name, packages, flake_ref } => {
            let (result, warning) = live_client::request_host_controller(
                global,
                LiveOperation::UserLayerBuild {
                    request: UserLayerBuildRequest { name, packages, flake_ref },
                },
            )
            .await?;
            expect_variant!(result, LiveResult::UserLayerBuilt(status), BUILD_COMMAND);
            Ok(Output::new(BUILD_COMMAND, &status, user_layer_line(&status, "active"))?
                .with_warning(warning))
        }
        LayerCommand::UserStatus => {
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::UserLayerStatus)
                    .await?;
            expect_variant!(result, LiveResult::UserLayerStatus(statuses), USER_STATUS_COMMAND);
            let text = user_status_text(&statuses);
            Ok(Output::new(USER_STATUS_COMMAND, &statuses, text)?.with_warning(warning))
        }
        LayerCommand::Activate { name } => {
            let (result, warning) = live_client::request_host_controller(
                global,
                LiveOperation::UserLayerActivate { name },
            )
            .await?;
            expect_variant!(result, LiveResult::UserLayerActivated(status), ACTIVATE_COMMAND);
            Ok(Output::new(ACTIVATE_COMMAND, &status, user_layer_line(&status, "active"))?
                .with_warning(warning))
        }
        LayerCommand::UserRemove { name } => {
            remove_user_daemon(global, &name, USER_REMOVE_COMMAND).await
        }
        LayerCommand::Remove { name, all } => {
            let name = if all {
                None
            } else {
                Some(name.ok_or_else(|| Error::Validation { reason: MISSING_NAME.to_owned() })?)
            };
            if let Some(user) = name.as_deref().filter(|name| !GUEST_LAYER_NAMES.contains(name)) {
                return remove_user_daemon(global, user, REMOVE_COMMAND).await;
            }
            let (result, warning) =
                live_client::request_host_controller(global, LiveOperation::LayerRemove { name })
                    .await?;
            expect_variant!(result, LiveResult::LayerRemoved(removed), REMOVE_COMMAND);
            Ok(Output::new(REMOVE_COMMAND, &removed, format!("{removed}\n"))?.with_warning(warning))
        }
    }
}

async fn remove_user_local(
    root: &Path,
    name: &str,
    command: &'static str,
) -> Result<Output, Failure> {
    workspace_runtime::user_layers::remove(root, name).await?;
    Output::new(command, &name, format!("{name}\tremoved\n"))
}

async fn remove_user_daemon(
    global: &GlobalArgs,
    name: &str,
    command: &'static str,
) -> Result<Output, Failure> {
    let (result, warning) = live_client::request_host_controller(
        global,
        LiveOperation::UserLayerRemove { name: name.to_owned() },
    )
    .await?;
    expect_variant!(result, LiveResult::UserLayerRemoved, command);
    Ok(Output::new(command, &name, format!("{name}\tremoved\n"))?.with_warning(warning))
}

fn user_status_text(statuses: &[shared_types::user_guest_layer::UserLayerStatus]) -> String {
    statuses
        .iter()
        .map(|status| {
            let state = if status.corrupt {
                "corrupt"
            } else if status.incompatible {
                INCOMPATIBLE_LABEL
            } else if status.active {
                "active"
            } else if status.installed {
                "installed"
            } else {
                "unavailable"
            };
            user_layer_line(status, state)
        })
        .collect()
}

fn user_layer_line(
    status: &shared_types::user_guest_layer::UserLayerStatus,
    state: &str,
) -> String {
    let verification = if status.unverified { UNVERIFIED_LABEL } else { VERIFICATION_UNAVAILABLE };
    let digest = match &status.sha256 {
        Some(value) => value.as_str(),
        None => VALUE_UNAVAILABLE,
    };
    let bytes = match status.bytes {
        Some(value) => value.to_string(),
        None => VALUE_UNAVAILABLE.to_owned(),
    };
    let state = if status.incompatible { INCOMPATIBLE_LABEL } else { state };
    format!("{name}\t{state}\t{verification}\t{digest}\t{bytes}\n", name = status.name)
}

fn resource_unavailable() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::GuestLayerUnavailable,
    }
}

fn status_text(statuses: &[guest_layers::GuestLayerStatus]) -> String {
    statuses
        .iter()
        .map(|status| {
            let state = if status.fetching {
                "fetching"
            } else if status.installed {
                "installed"
            } else if status.corrupt {
                "digest mismatch"
            } else {
                "absent"
            };
            format!(
                "{}\t{}\t{}\t{}\t{}\tsha256:{}\n",
                status.name,
                state,
                status.version.as_deref().into_iter().collect::<String>(),
                status.shipped_bytes.map(|bytes| bytes.to_string()).into_iter().collect::<String>(),
                status
                    .installed_bytes
                    .map(|bytes| bytes.to_string())
                    .into_iter()
                    .collect::<String>(),
                status.pinned_digest
            )
        })
        .collect()
}
