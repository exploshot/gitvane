use std::collections::BTreeMap;
use std::path::PathBuf;

use clap::Subcommand;
use shared_errors::{Error, FlowRejection};
use shared_types::flow::FlowDefinition;
use workspace_runtime::flows;

use crate::reply::{Failure, Output};

const FLOW_LIST: &str = "flow.list";
const FLOW_SHOW: &str = "flow.show";
const FLOW_VALIDATE: &str = "flow.validate";
const FLOW_SIMULATE: &str = "flow.simulate";
const FLOW_IMPORT: &str = "flow.import";
const FLOW_EXPORT: &str = "flow.export";
const FLOW_CREATE: &str = "flow.create";
const FLOW_DUPLICATE: &str = "flow.duplicate";
const FLOW_ARCHIVE: &str = "flow.archive";
const FLOW_RESTORE: &str = "flow.restore";
const FLOW_SAVE_DRAFT: &str = "flow.save-draft";
const FLOW_SAVE_VERSION: &str = "flow.save-version";
const FLOW_PARSE: &str = "flow.parse";
const FLOW_RENDER: &str = "flow.render";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FlowCommand {
    #[command(about = "List saved flows")]
    List,
    #[command(about = "Show a saved flow")]
    Show {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Create a flow from YAML")]
    Create {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Duplicate a saved flow")]
    Duplicate {
        #[arg(help = "Source flow identifier")]
        id: String,
        #[arg(help = "New flow identifier")]
        new_id: String,
        #[arg(help = "New flow name")]
        name: String,
    },
    #[command(about = "Archive a flow")]
    Archive {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Restore an archived flow")]
    Restore {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Save a flow draft from YAML")]
    SaveDraft {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Save a version of a flow")]
    SaveVersion {
        #[arg(help = "Flow identifier")]
        id: String,
    },
    #[command(about = "Parse flow YAML")]
    Parse {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Render flow YAML")]
    Render {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Validate flow YAML")]
    Validate {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Simulate a saved flow")]
    Simulate {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long = "choice", help = "Node outcome as NODE=OUTCOME")]
        choices: Vec<String>,
    },
    #[command(about = "Import flow YAML")]
    Import {
        #[arg(help = "Flow YAML path")]
        path: PathBuf,
    },
    #[command(about = "Export a saved flow as YAML")]
    Export {
        #[arg(help = "Flow identifier")]
        id: String,
        #[arg(long, help = "Saved version to export")]
        version: Option<u32>,
    },
}

fn flow_error(reason: FlowRejection) -> Error {
    Error::Flow { reason }
}

fn read_yaml(path: &PathBuf) -> Result<String, Error> {
    let bytes = std::fs::read(path).map_err(|error| Error::Ipc { detail: error.to_string() })?;
    if bytes.len() > flows::MAX_FLOW_YAML_BYTES {
        return Err(flow_error(FlowRejection::Yaml));
    }
    String::from_utf8(bytes).map_err(|_| flow_error(FlowRejection::Yaml))
}

fn parse_choices(values: &[String]) -> Result<BTreeMap<String, String>, Error> {
    let mut choices = BTreeMap::new();
    for value in values {
        let (node, outcome) =
            value.split_once('=').ok_or_else(|| flow_error(FlowRejection::SimulationChoice))?;
        if node.is_empty()
            || outcome.is_empty()
            || choices.insert(node.to_owned(), outcome.to_owned()).is_some()
        {
            return Err(flow_error(FlowRejection::SimulationChoice));
        }
    }
    Ok(choices)
}

fn connection() -> Result<store::SqlStore, Error> {
    let directory = crate::data_dir::app_data_dir()?;
    store::open_peer_sql_store(&directory)
}

pub async fn run(command: FlowCommand) -> Result<Output, Failure> {
    let command = match command {
        FlowCommand::Validate { path } => {
            let yaml = read_yaml(&path)?;
            let definition = flows::import_yaml(&yaml)?;
            return Output::new(
                FLOW_VALIDATE,
                &definition,
                format!("Valid flow: {}\n", definition.name),
            );
        }
        FlowCommand::Parse { path } => {
            let definition = flows::import_yaml(&read_yaml(&path)?)?;
            let json = serde_json::to_string_pretty(&definition)
                .map_err(|error| Error::Ipc { detail: error.to_string() })?;
            return Output::new(FLOW_PARSE, &definition, format!("{json}\n"));
        }
        FlowCommand::Render { path } => {
            let definition = flows::parse_draft_yaml(&read_yaml(&path)?)?;
            let yaml = flows::render_draft_yaml(&definition)?;
            return Output::new(FLOW_RENDER, &yaml, yaml.clone());
        }
        other => other,
    };
    let sql = connection()?;
    flows::ensure_builtin(&sql).await?;
    match command {
        FlowCommand::List => {
            let rows = sql.list_flows().await?;
            let text = rows
                .iter()
                .map(|row| {
                    format!(
                        "{}\t{}\tv{}\n",
                        crate::output::terminal_safe_field(&row.id),
                        crate::output::terminal_safe_field(&row.name),
                        row.latest_version
                    )
                })
                .collect::<String>();
            Output::new(FLOW_LIST, &rows, text)
        }
        FlowCommand::Show { id } => {
            let record = sql.get_flow(id).await?;
            let text = flows::render_draft_yaml(&record.draft)?;
            Output::new(FLOW_SHOW, &record, text)
        }
        FlowCommand::Create { path } => {
            let definition = flows::import_yaml(&read_yaml(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_CREATE, &record, format!("Created {}\n", record.summary.id))
        }
        FlowCommand::Duplicate { id, new_id, name } => {
            let source = sql.get_flow(id).await?;
            let mut definition = source.draft;
            definition.id = new_id;
            definition.name = name;
            flows::validate(&definition)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_DUPLICATE, &record, format!("Duplicated {}\n", record.summary.id))
        }
        FlowCommand::Archive { id } => {
            let summary = sql.set_flow_archived(id, true).await?;
            Output::new(FLOW_ARCHIVE, &summary, format!("Archived {}\n", summary.id))
        }
        FlowCommand::Restore { id } => {
            let summary = sql.set_flow_archived(id, false).await?;
            Output::new(FLOW_RESTORE, &summary, format!("Restored {}\n", summary.id))
        }
        FlowCommand::SaveDraft { path } => {
            let definition = flows::parse_draft_yaml(&read_yaml(&path)?)?;
            let record = sql.save_flow_draft(definition).await?;
            Output::new(FLOW_SAVE_DRAFT, &record, format!("Saved draft {}\n", record.summary.id))
        }
        FlowCommand::SaveVersion { id } => {
            let version = sql.save_flow_version(id, flows::validate).await?;
            Output::new(FLOW_SAVE_VERSION, &version, format!("Saved version {}\n", version.number))
        }
        FlowCommand::Validate { .. } | FlowCommand::Parse { .. } | FlowCommand::Render { .. } => {
            Err(flow_error(FlowRejection::Yaml).into())
        }
        FlowCommand::Simulate { id, choices } => {
            let record = sql.get_flow(id.clone()).await?;
            let simulation = flows::simulate(&record.draft, parse_choices(&choices)?)?;
            sql.record_flow_simulation(id, simulation.clone()).await?;
            let text = simulation
                .events
                .iter()
                .map(|event| match event.outcome.as_deref() {
                    Some(outcome) => format!("{}\t{}\n", event.node_id, outcome),
                    None => format!("{}\t\n", event.node_id),
                })
                .collect::<String>();
            Output::new(FLOW_SIMULATE, &simulation, text)
        }
        FlowCommand::Import { path } => {
            let definition: FlowDefinition = flows::import_yaml(&read_yaml(&path)?)?;
            let record = sql.create_flow(definition).await?;
            Output::new(FLOW_IMPORT, &record, format!("Imported {}\n", record.summary.id))
        }
        FlowCommand::Export { id, version } => {
            let record = sql.get_flow(id).await?;
            let definition = match version {
                Some(number) => {
                    &record
                        .versions
                        .iter()
                        .find(|entry| entry.number == number)
                        .ok_or_else(|| flow_error(FlowRejection::VersionNotFound))?
                        .definition
                }
                None => &record.draft,
            };
            let yaml = flows::export_yaml(definition)?;
            Output::new(FLOW_EXPORT, &yaml, yaml.clone())
        }
    }
}
