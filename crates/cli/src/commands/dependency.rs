use clap::Subcommand;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::{
    DependencyAnalysisScope, DependencyInsightSelector, DependencyInsightSettings,
    SyncAdvisoryCorpusRequest,
};

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const ANALYZE_COMMAND: &str = "dependency.analyze";
const INSIGHT_COMMAND: &str = "dependency.insight";
const COMPARE_COMMAND: &str = "dependency.compare";
const STATUS_COMMAND: &str = "dependency.corpus.status";
const SCHEDULED_COMMAND: &str = "dependency.corpus.scheduled";
const SYNC_COMMAND: &str = "dependency.corpus.sync";
const SCAN_COMMAND: &str = "dependency.corpus.scan";
const INVALID_SCOPE: &str = "dependency scope is invalid";
const INVALID_SELECTOR: &str = "dependency selector is invalid";
const INVALID_VISIBLE: &str = "visible dependency selection is invalid";
const INVALID_SYNC: &str = "advisory corpus sync request is invalid";
const REPOSITORY_PATH_INVALID: &str = "repository path is not UTF-8";
const NETWORK_PERMISSION_REQUIRED: &str = "explicit network permission is required";
const SCHEDULED_UNAVAILABLE: &str = "scheduled advisory corpus snapshot is unavailable";
const REPORT_ROW_LIMIT: usize = 256;
const REPORT_FINDINGS_PER_ROW: usize = 16;
const REPORT_FIELD_LIMIT: usize = 160;
const ONLINE_SCAN_SELECTION_LIMIT: usize = gitvane_core::dependency_local::MAX_ONLINE_SCAN_ROWS;
const FINDINGS_LIMIT: usize = 1024;
const TOO_MANY_FINDINGS: &str = "dependency comparison exceeds the output bound";
const INVALID_VISIBLE_SELECTION: &str =
    "online scan requires distinct dependencies visible in the diff";

#[derive(Serialize)]
struct OperationResult<'a, T: Serialize> {
    operation: &'static str,
    data: &'a T,
}

fn output<T: Serialize>(
    command: &'static str,
    operation: &'static str,
    value: &T,
) -> Result<Output, Failure> {
    Output::new(command, &OperationResult { operation, data: value }, text(value)?)
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum DependencyCommand {
    #[command(about = "Analyze dependencies in a Git revision using the local advisory corpus")]
    Analyze {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON scope defining the selected revisions and dependencies")]
        scope: String,
    },
    #[command(about = "Read one dependency insight from a Git revision")]
    Insight {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON scope defining the selected revisions and dependencies")]
        scope: String,
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON selector for one dependency insight")]
        selector: String,
    },
    #[command(about = "Compare dependencies between two Git revisions")]
    Compare {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON scope defining the selected revisions and dependencies")]
        scope: String,
    },
    #[command(about = "Inspect the advisory corpus")]
    Corpus {
        #[command(subcommand)]
        command: CorpusCommand,
    },
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum CorpusCommand {
    #[command(about = "Show installed advisory corpus status")]
    Status,
    #[command(about = "Show the scheduled advisory sync state")]
    Scheduled,
    #[command(about = "Synchronize advisory bundles from the configured provider")]
    Sync {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON request for this operation")]
        request: String,
    },
    #[command(about = "Scan selected dependencies for online release updates")]
    Scan {
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON scope defining the selected revisions and dependencies")]
        scope: String,
        #[arg(long, value_name = "JSON", value_parser = crate::parse_text, help = "JSON dependencies visible in the comparison")]
        visible: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
enum ScheduledStatus {
    Available {
        snapshot: Box<
            gitvane_core::dependency_corpus::ScheduledCorpusSnapshot<
                gitvane_core::dependency_corpus::ScheduledCorpusError<String>,
            >,
        >,
    },
    Unavailable {
        reason: &'static str,
    },
}

fn scheduled_status() -> ScheduledStatus {
    let result = data_dir::app_data_dir()
        .and_then(|directory| store::open_peer_sql_store(&directory))
        .and_then(|store| gitvane_core::dependency_corpus::read_scheduled_snapshot(&store));
    match result {
        Ok(Some(snapshot)) => ScheduledStatus::Available { snapshot: Box::new(snapshot) },
        Ok(None) | Err(_) => ScheduledStatus::Unavailable { reason: SCHEDULED_UNAVAILABLE },
    }
}

fn parse<T: DeserializeOwned>(value: &str, label: &str) -> Result<T, Error> {
    let mut deserializer = serde_json::Deserializer::from_str(value);
    let parsed = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    Ok(parsed)
}

fn configured() -> Result<(std::path::PathBuf, DependencyInsightSettings), Error> {
    let directory = data_dir::app_data_dir()?;
    let sql = store::open_peer_sql_store(&directory)?;
    Ok((directory, gitvane_core::dependency_local::configured_settings(&sql)?))
}

fn network_permission(allowed: bool, configured: &DependencyInsightSettings) -> Result<(), Error> {
    if !allowed && configured.offline_only {
        return Err(Error::Validation { reason: NETWORK_PERMISSION_REQUIRED.to_owned() });
    }
    Ok(())
}

pub async fn run_global(
    command: CorpusCommand,
    host_network_allowed: bool,
) -> Result<Output, Failure> {
    match command {
        CorpusCommand::Status => {
            let (directory, configured) = configured()?;
            let result = gitvane_core::dependency_local::corpus_status(&directory, &configured)?;
            output(STATUS_COMMAND, "status", &result)
        }
        CorpusCommand::Scheduled => output(SCHEDULED_COMMAND, "scheduled", &scheduled_status()),
        CorpusCommand::Sync { request } => {
            let (directory, configured) = configured()?;
            network_permission(host_network_allowed, &configured)?;
            let mut request: SyncAdvisoryCorpusRequest = parse(&request, INVALID_SYNC)?;
            for ecosystem in &request.ecosystems {
                configured.ecosystem_enabled(*ecosystem)?;
            }
            request.budget_bytes = configured.corpus_budget_bytes;
            let transport = providers::advisory::ReqwestAdvisoryTransport::new()?;
            let sync = gitvane_core::dependency_corpus::AdvisoryCorpusSync::new()?;
            let result = sync.sync(directory, request, &transport).await?;
            output(SYNC_COMMAND, "sync", &result)
        }
        CorpusCommand::Scan { .. } => {
            Err(Error::Validation { reason: INVALID_VISIBLE.to_owned() }.into())
        }
    }
}

fn bounded_report(
    mut report: shared_types::DependencyInsightReport,
) -> shared_types::DependencyInsightReport {
    if report.insights.len() > REPORT_ROW_LIMIT {
        report.insights.truncate(REPORT_ROW_LIMIT);
        report.truncated = true;
    }
    for insight in &mut report.insights {
        if insight.findings.len() > REPORT_FINDINGS_PER_ROW {
            insight.findings.truncate(REPORT_FINDINGS_PER_ROW);
            report.truncated = true;
        }
    }
    report
}

fn bounded_insight(
    insight: shared_types::DependencyInsight,
) -> Result<shared_types::DependencyInsight, Error> {
    if insight.findings.len() > REPORT_FINDINGS_PER_ROW {
        return Err(Error::Validation { reason: TOO_MANY_FINDINGS.to_owned() });
    }
    Ok(insight)
}

fn text<T: Serialize>(value: &T) -> Result<String, Error> {
    let serialized = serde_json::to_value(value)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let rendered = serde_json::to_string_pretty(&serialized)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    Ok(views::bounded_report(&rendered, REPORT_FIELD_LIMIT * REPORT_ROW_LIMIT))
}

pub async fn run(
    command: DependencyCommand,
    target: &Target,
    host_network_allowed: bool,
) -> Result<Output, Failure> {
    let local = target.local()?;
    let root = local.path();
    let _path = root
        .to_str()
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_PATH_INVALID.to_owned() })?;
    let admission = local.admission()?;
    let repository_scope = local.scope();
    repository_scope.validate_repository_admission(&admission)?;
    let (directory, configured) = configured()?;
    match command {
        DependencyCommand::Analyze { scope } => {
            let scope: DependencyAnalysisScope = parse(&scope, INVALID_SCOPE)?;
            let generation = gitvane_core::dependency_requests::begin_request(&scope)?;
            let result = bounded_report(admission.with_binding(|| {
                gitvane_core::dependency_local::analyze(root, scope, &directory, &configured)
            })?);
            gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
            repository_scope.validate_repository_admission(&admission)?;
            output(ANALYZE_COMMAND, "analyze", &result)
        }
        DependencyCommand::Insight { scope, selector } => {
            let scope: DependencyAnalysisScope = parse(&scope, INVALID_SCOPE)?;
            let generation = gitvane_core::dependency_requests::begin_request(&scope)?;
            let selector: DependencyInsightSelector = parse(&selector, INVALID_SELECTOR)?;
            let result = bounded_insight(admission.with_binding(|| {
                gitvane_core::dependency_local::insight(
                    root,
                    &scope,
                    &selector,
                    &directory,
                    &configured,
                )
            })?)?;
            gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
            repository_scope.validate_repository_admission(&admission)?;
            output(INSIGHT_COMMAND, "insight", &result)
        }
        DependencyCommand::Compare { scope } => {
            let scope: DependencyAnalysisScope = parse(&scope, INVALID_SCOPE)?;
            let generation = gitvane_core::dependency_requests::begin_request(&scope)?;
            let result = admission.with_binding(|| {
                gitvane_core::dependency_local::compare(root, &scope, &directory, &configured)
            })?;
            gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
            repository_scope.validate_repository_admission(&admission)?;
            let count = result.introduced.len()
                + result.fixed.len()
                + result.unchanged.len()
                + result.added.len()
                + result.removed.len()
                + result.incomparable.len();
            if count > FINDINGS_LIMIT {
                return Err(Error::Validation { reason: TOO_MANY_FINDINGS.to_owned() }.into());
            }
            output(COMPARE_COMMAND, "compare", &result)
        }
        DependencyCommand::Corpus { command: CorpusCommand::Scan { scope, visible } } => {
            gitvane_core::dependency_local::require_online_with_host(
                &configured,
                host_network_allowed,
            )?;
            let scope: DependencyAnalysisScope = parse(&scope, INVALID_SCOPE)?;
            let generation = gitvane_core::dependency_requests::begin_online_scan(&scope)?;
            let visible: Vec<DependencyInsightSelector> = parse(&visible, INVALID_VISIBLE)?;
            if visible.len() > ONLINE_SCAN_SELECTION_LIMIT {
                return Err(
                    Error::Validation { reason: INVALID_VISIBLE_SELECTION.to_owned() }.into()
                );
            }
            let state = store::open_peer_sql_store(&directory)?;
            let (_, head) = admission.with_binding(|| {
                gitvane_core::dependency_local::analyze_pair(root, &scope, &directory, &configured)
            })?;
            let result = gitvane_core::dependency_local::scan_prepared(
                scope,
                head,
                &visible,
                &configured,
                &state,
                host_network_allowed,
            )
            .await?;
            gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
            repository_scope.validate_repository_admission(&admission)?;
            let result = bounded_report(result);
            output(SCAN_COMMAND, "scan", &result)
        }
        DependencyCommand::Corpus { command } => run_global(command, host_network_allowed).await,
    }
}
