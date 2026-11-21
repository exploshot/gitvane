use std::cell::RefCell;
use std::path::Path;

use clap::{Subcommand, ValueEnum};
use gitvane_core::dependency_local::routed_pair;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::{
    DependencyInsight, DependencyInsightSelector, DependencyInsightSettings,
    DependencyInsightStatus, DependencyInventoryOutcome, DependencyNode, DependencyOriginOutcome,
    DependencyRelation, DependencyRevision, DependencyUnavailable, Ecosystem, PackageSource,
    ReleaseState, SyncAdvisoryCorpusRequest,
};
use workspace_runtime::dependency_reads::{fetch_dependency_inventory, fetch_dependency_origin};
use workspace_runtime::reads::ReadOperation;

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

const DEFAULT_REVISION: &str = "HEAD";
const LIST_COMMAND: &str = "dependency.list";
const DIFF_COMMAND: &str = "dependency.diff";
const ORIGIN_COMMAND: &str = "dependency.origin";
const STATUS_COMMAND: &str = "dependency.corpus.status";
const SCHEDULED_COMMAND: &str = "dependency.corpus.scheduled";
const SYNC_COMMAND: &str = "dependency.corpus.sync";
const INVALID_SYNC: &str = "advisory corpus sync request is invalid";
const DEPENDENCY_NOT_FOUND: &str = "no dependency with that name at the revision";
const DEPENDENCY_AMBIGUOUS: &str = "dependency name is ambiguous; pass --manifest";
const NETWORK_PERMISSION_REQUIRED: &str = "explicit network permission is required";
const SCHEDULED_UNAVAILABLE: &str = "scheduled advisory corpus snapshot is unavailable";
const REPORT_ROW_LIMIT: usize = 256;
const REPORT_FINDINGS_PER_ROW: usize = 16;
const REPORT_FIELD_LIMIT: usize = 160;
const ONLINE_SCAN_SELECTION_LIMIT: usize = gitvane_core::dependency_local::MAX_ONLINE_SCAN_ROWS;
const FINDINGS_LIMIT: usize = 1024;
const TOO_MANY_FINDINGS: &str = "dependency comparison exceeds the output bound";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EcosystemArg {
    Npm,
    CratesIo,
}

impl From<EcosystemArg> for Ecosystem {
    fn from(value: EcosystemArg) -> Self {
        match value {
            EcosystemArg::Npm => Self::Npm,
            EcosystemArg::CratesIo => Self::CratesIo,
        }
    }
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum DependencyCommand {
    #[command(about = "List the dependencies of a Git revision")]
    List {
        #[arg(long, default_value = DEFAULT_REVISION, value_parser = crate::parse_text, help = "Revision to read")]
        rev: String,
        #[arg(long, value_enum, help = "Limit the listing to one ecosystem")]
        ecosystem: Option<EcosystemArg>,
        #[arg(long, help = "Include transitive dependencies from the lockfile inventory")]
        transitive: bool,
        #[arg(long, help = "Keep only dependencies with a newer stable release; scans online")]
        outdated: bool,
        #[arg(long, help = "Keep only dependencies with advisories in the local corpus")]
        vulnerable: bool,
    },
    #[command(about = "Compare dependencies between two Git revisions")]
    Diff {
        #[arg(long, value_parser = crate::parse_text, help = "Base revision")]
        base: String,
        #[arg(long, value_parser = crate::parse_text, help = "Head revision")]
        head: String,
    },
    #[command(about = "Find the commit that introduced a dependency")]
    Origin {
        #[arg(value_parser = crate::parse_text, help = "Dependency name")]
        name: String,
        #[arg(long, value_parser = crate::parse_text, help = "Manifest path when the name occurs in several")]
        manifest: Option<String>,
        #[arg(long, default_value = DEFAULT_REVISION, value_parser = crate::parse_text, help = "Revision to walk back from")]
        rev: String,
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

fn scheduled_status() -> Result<ScheduledStatus, Error> {
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    Ok(match gitvane_core::dependency_corpus::read_scheduled_snapshot(&store)? {
        Some(snapshot) => ScheduledStatus::Available { snapshot: Box::new(snapshot) },
        None => ScheduledStatus::Unavailable { reason: SCHEDULED_UNAVAILABLE },
    })
}

fn parse<T: DeserializeOwned>(value: &str, label: &str) -> Result<T, Error> {
    crate::commands::json_payload::parse(value, label, None)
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
        CorpusCommand::Scheduled => output(SCHEDULED_COMMAND, "scheduled", &scheduled_status()?),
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
    }
}

fn text<T: Serialize>(value: &T) -> Result<String, Error> {
    let serialized = serde_json::to_value(value)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let rendered = serde_json::to_string_pretty(&serialized)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    Ok(views::bounded_report(&rendered, REPORT_FIELD_LIMIT * REPORT_ROW_LIMIT))
}

type Failures = RefCell<Vec<(String, Failure)>>;

fn read_revision(operation: &ReadOperation) -> String {
    match operation {
        ReadOperation::DependencyInventory { revision, .. }
        | ReadOperation::DependencyOrigin { revision, .. } => revision.as_str().to_owned(),
        _ => String::new(),
    }
}

fn settled(failed: &Failures, head: &str, error: Error) -> Failure {
    let mut failures = failed.take();
    match failures.iter().position(|(revision, _)| revision == head) {
        Some(index) => failures.swap_remove(index).1,
        None => match failures.into_iter().next() {
            Some((_, failure)) => failure,
            None => Failure::from(error),
        },
    }
}

fn unavailable(reason: DependencyUnavailable, root: &Path, revision: &str) -> Error {
    match reason {
        DependencyUnavailable::Repository => {
            Error::RepositoryPathUnavailable { path: root.to_path_buf() }
        }
        DependencyUnavailable::Revision => {
            Error::RevisionNotFound { revision: revision.to_owned() }
        }
    }
}

fn is_outdated(row: &DependencyInsight) -> bool {
    row.releases.state == ReleaseState::Known
        && matches!(
            (&row.releases.latest_stable_overall, &row.resolved),
            (Some(latest), Some(resolved)) if *latest != resolved.version
        )
}

fn scan_selectors(rows: &[DependencyInsight]) -> Vec<DependencyInsightSelector> {
    rows.iter()
        .filter(|row| row.identity.source == PackageSource::Registry)
        .map(|row| DependencyInsightSelector {
            identity: row.identity.clone(),
            version: row.resolved.as_ref().map(|resolved| resolved.version.clone()),
        })
        .filter(|candidate| rows.iter().filter(|row| candidate.matches(row)).count() == 1)
        .take(ONLINE_SCAN_SELECTION_LIMIT)
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    revision: String,
    dependencies: Vec<DependencyInsight>,
    transitive: Vec<DependencyNode>,
    truncated: bool,
}

pub async fn run(
    command: DependencyCommand,
    target: &Target,
    host_network_allowed: bool,
) -> Result<Output, Failure> {
    let root = Path::new(target.repository_path()?);
    let guard = match target {
        Target::Local(local) => Some((local.scope(), local.admission()?)),
        Target::Remote(_) => None,
    };
    let recheck = || -> Result<(), Failure> {
        if let Some((scope, admission)) = &guard {
            scope.validate_repository_admission(admission)?;
        }
        Ok(())
    };
    recheck()?;
    let (directory, configured) = configured()?;
    let failed = Failures::default();
    let failures = &failed;
    let read = move |operation: ReadOperation| {
        let revision = read_revision(&operation);
        async move {
            target.read(operation).await.map_err(|failure| {
                let error = Error::Validation { reason: failure.message() };
                failures.borrow_mut().push((revision, failure));
                error
            })
        }
    };
    match command {
        DependencyCommand::List { rev, ecosystem, transitive, outdated, vulnerable } => {
            let mut scope = gitvane_core::dependency_local::diff_scope(&rev, None, &configured);
            if let Some(ecosystem) = ecosystem {
                scope.ecosystems = vec![ecosystem.into()];
            }
            let generation = if outdated {
                gitvane_core::dependency_local::require_online_with_host(
                    &configured,
                    host_network_allowed,
                )?;
                Some(gitvane_core::dependency_requests::begin_online_scan(&scope)?)
            } else {
                None
            };
            let (_, mut dependencies) = routed_pair(&read, root, &scope, &directory, &configured)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            let mut nodes = Vec::new();
            if transitive {
                let revision = DependencyRevision::try_new(rev.clone())?;
                match fetch_dependency_inventory(&read, revision, scope.ecosystems.clone())
                    .await
                    .map_err(|error| settled(&failed, &rev, error))?
                {
                    DependencyInventoryOutcome::Ready(inventory) => {
                        nodes.extend(inventory.inventory.nodes.into_iter().filter(|node| {
                            matches!(node.relation, DependencyRelation::Transitive { .. })
                        }))
                    }
                    DependencyInventoryOutcome::Unavailable { reason } => {
                        return Err(unavailable(reason, root, &rev).into());
                    }
                }
            }
            if let Some(generation) = generation {
                let selectors = scan_selectors(&dependencies);
                let state = store::open_peer_sql_store(&directory)?;
                let scanned = gitvane_core::dependency_local::scan_prepared(
                    scope,
                    dependencies,
                    &selectors,
                    &configured,
                    &state,
                    host_network_allowed,
                )
                .await?;
                gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
                dependencies = scanned.insights;
            }
            dependencies.retain(|row| {
                (!vulnerable || row.status == DependencyInsightStatus::Vulnerable)
                    && (!outdated || is_outdated(row))
            });
            let truncated = dependencies.len() > REPORT_ROW_LIMIT
                || nodes.len() > REPORT_ROW_LIMIT
                || dependencies.iter().any(|row| row.findings.len() > REPORT_FINDINGS_PER_ROW);
            dependencies.truncate(REPORT_ROW_LIMIT);
            nodes.truncate(REPORT_ROW_LIMIT);
            for row in &mut dependencies {
                row.findings.truncate(REPORT_FINDINGS_PER_ROW);
            }
            recheck()?;
            let listing = Listing { revision: rev, dependencies, transitive: nodes, truncated };
            output(LIST_COMMAND, "list", &listing)
        }
        DependencyCommand::Diff { base, head } => {
            let scope = gitvane_core::dependency_local::diff_scope(&head, Some(&base), &configured);
            let result = gitvane_core::dependency_local::compare(
                &read,
                root,
                &scope,
                &directory,
                &configured,
            )
            .await
            .map_err(|error| settled(&failed, &head, error))?;
            recheck()?;
            let count = result.introduced.len()
                + result.fixed.len()
                + result.unchanged.len()
                + result.added.len()
                + result.removed.len()
                + result.incomparable.len();
            if count > FINDINGS_LIMIT {
                return Err(Error::Validation { reason: TOO_MANY_FINDINGS.to_owned() }.into());
            }
            output(DIFF_COMMAND, "diff", &result)
        }
        DependencyCommand::Origin { name, manifest, rev } => {
            let scope = gitvane_core::dependency_local::diff_scope(&rev, None, &configured);
            let (_, head) = routed_pair(&read, root, &scope, &directory, &configured)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            let mut matches = head.into_iter().map(|row| row.identity).filter(|identity| {
                identity.name == name
                    && manifest.as_ref().is_none_or(|path| *path == identity.manifest_path)
            });
            let identity = matches
                .next()
                .ok_or_else(|| Error::Validation { reason: DEPENDENCY_NOT_FOUND.to_owned() })?;
            if matches.next().is_some() {
                return Err(Error::Validation { reason: DEPENDENCY_AMBIGUOUS.to_owned() }.into());
            }
            let revision = DependencyRevision::try_new(rev.clone())?;
            let outcome = fetch_dependency_origin(&read, revision, identity)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            if let DependencyOriginOutcome::Unavailable { reason } = outcome {
                return Err(unavailable(reason, root, &rev).into());
            }
            recheck()?;
            output(ORIGIN_COMMAND, "origin", &outcome)
        }
        DependencyCommand::Corpus { command } => run_global(command, host_network_allowed).await,
    }
}
