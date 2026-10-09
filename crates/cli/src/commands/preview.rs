use std::sync::Arc;

use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use shared_types::preview::{
    PreviewConfigurationOutcome, PreviewExportOutcome, PreviewIdentityOutcome, PreviewSettings,
    PreviewUnavailable,
};
use store::RecordId;
use workspace_runtime::preview::{PreviewGuestLauncher, PreviewService};

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const SHOW_COMMAND: &str = "preview.config.show";
const DETECT_COMMAND: &str = "preview.config.detect";
const APPROVE_COMMAND: &str = "preview.config.approve";
const EXPORT_COMMAND: &str = "preview.export";
const EXPORT_ABOUT: &str = "Export review preview configuration into this repository";
const INVALID_PR: &str = "pull request id is invalid";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PreviewCommand {
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    #[command(about = EXPORT_ABOUT)]
    Export { pr: String },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConfigCommand {
    Show { pr: String },
    Detect { pr: String },
    Approve { pr: String },
}

#[derive(Serialize)]
struct ConfigurationView {
    source: PreviewConfigurationOutcome,
    settings: Option<PreviewSettings>,
}

fn launcher() -> Arc<dyn PreviewGuestLauncher> {
    let resources = gitvane_core::agent_run_setup::discover_packaged_resource_directory(None);
    let app_data = data_dir::app_data_dir();
    match (resources, app_data) {
        (Ok(Some(resources)), Ok(app_data)) => {
            match workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&resources, &app_data)
            {
                Ok(bundle) => Arc::new(bundle.preview_launcher()),
                Err(_) => Arc::new(agents::microvm::preview::UnavailablePreviewLauncher),
            }
        }
        _ => Arc::new(agents::microvm::preview::UnavailablePreviewLauncher),
    }
}

pub async fn run(command: PreviewCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let path = target.repository_path()?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = PreviewService::with_launcher_and_clock(
        Arc::clone(&sql),
        launcher(),
        Arc::new(workspace_runtime::preview::SystemPreviewClock),
    );
    let (pr, detection_only, approve, export) = match command {
        PreviewCommand::Config { command: ConfigCommand::Show { pr } } => (pr, false, false, false),
        PreviewCommand::Config { command: ConfigCommand::Detect { pr } } => {
            (pr, true, false, false)
        }
        PreviewCommand::Config { command: ConfigCommand::Approve { pr } } => {
            (pr, false, true, false)
        }
        PreviewCommand::Export { pr } => (pr, true, false, true),
    };
    let name = if export {
        EXPORT_COMMAND
    } else if approve {
        APPROVE_COMMAND
    } else if detection_only {
        DETECT_COMMAND
    } else {
        SHOW_COMMAND
    };
    let id =
        RecordId::parse(&pr).map_err(|_| Error::Validation { reason: INVALID_PR.to_owned() })?;
    let record = sql.find_pull_request(id).await?;
    let Some(record) = record else {
        if export {
            let outcome = PreviewExportOutcome::Unavailable(PreviewUnavailable::PullRequest);
            return Output::new(name, &outcome, format!("{outcome:?}\n"));
        }
        let source = PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::PullRequest);
        return Output::new(name, &source, format!("{source:?}\n"));
    };
    let identity =
        service.resolve_identity(local.common_directory(), &pr, record.head_oid.as_str()).await;
    let PreviewIdentityOutcome::Identity(identity) = identity else {
        let PreviewIdentityOutcome::Unavailable(reason) = identity else {
            return Err(Error::Validation { reason: INVALID_PR.to_owned() }.into());
        };
        if export {
            let outcome = PreviewExportOutcome::Unavailable(reason);
            return Output::new(name, &outcome, format!("{outcome:?}\n"));
        }
        let source = PreviewConfigurationOutcome::Unavailable(reason);
        return Output::new(name, &source, format!("{source:?}\n"));
    };
    if export {
        if let Some(settings) = service.settings(identity.clone())? {
            let outcome = workspace_runtime::preview_configuration::write_preview_configuration(
                path,
                &settings.proposal,
            );
            return Output::new(name, &outcome, format!("{outcome:?}\n"));
        }
    }
    let context = match service.configuration_context(path, &identity).await {
        Ok(context) => context,
        Err(reason) => {
            if export {
                let outcome = PreviewExportOutcome::Unavailable(reason);
                return Output::new(name, &outcome, format!("{outcome:?}\n"));
            }
            let source = PreviewConfigurationOutcome::Unavailable(reason);
            return Output::new(name, &source, format!("{source:?}\n"));
        }
    };
    let source = service.configuration_source(path, &identity, &context, detection_only);
    if export {
        let outcome = match &source {
            PreviewConfigurationOutcome::Draft(draft) => {
                let settings = service.settings(identity)?;
                let proposal =
                    settings.as_ref().map_or(&draft.proposal, |settings| &settings.proposal);
                workspace_runtime::preview_configuration::write_preview_configuration(
                    path, proposal,
                )
            }
            PreviewConfigurationOutcome::Rejected(reason) => {
                PreviewExportOutcome::Rejected(*reason)
            }
            PreviewConfigurationOutcome::Unavailable(reason) => {
                PreviewExportOutcome::Unavailable(*reason)
            }
        };
        return Output::new(name, &outcome, format!("{outcome:?}\n"));
    }
    if approve {
        if let PreviewConfigurationOutcome::Draft(draft) = &source {
            let current = service.settings(identity.clone())?;
            if draft.source == shared_types::preview::PreviewConfigurationSource::File
                || current.is_none()
            {
                service.save_proposals(
                    identity.clone(),
                    draft.layers.clone(),
                    draft.context.clone(),
                    current.map(|settings| settings.proposal_sha256),
                )?;
            }
            service.approve(identity.clone())?;
        }
    }
    let settings = service.settings(identity)?;
    let view = ConfigurationView { source, settings };
    Output::new(name, &view, format!("{:?}\n", view.source))
}
