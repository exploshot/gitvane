use std::cell::RefCell;
use std::future::Future;
use std::path::Path;

use clap::{Args, Subcommand, ValueEnum};
use gitvane_core::dependency_local::{
    RoutedRead, diff_scope, distinct_rows, filter_rows, inventory_identities, registry_selectors,
    require_complete, require_readable, resolve_origin_identity, routed_read, unavailable,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::{
    BumpTarget, DependencyAnalysisScope, DependencyIdentity, DependencyInsight,
    DependencyInsightSettings, DependencyLocations, DependencyNode, DependencyOriginOutcome,
    DependencyPath, DependencyRelation, DependencyRevision, DependencyUsageQuery, Ecosystem,
    ProjectFileWrite, SyncAdvisoryCorpusRequest,
};
use workspace_runtime::dependency_reads::{
    fetch_dependency_bump_plan, fetch_dependency_locations, fetch_dependency_origin,
    fetch_dependency_paths, fetch_dependency_tree, fetch_dependency_usages,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use crate::data_dir;
use crate::reply::{Failure, OperationResult, Output, expect_mutation};
use crate::target::Target;
use crate::views;

const DEFAULT_REVISION: &str = "HEAD";
const LIST_COMMAND: &str = "dependency.list";
const DIFF_COMMAND: &str = "dependency.diff";
const ORIGIN_COMMAND: &str = "dependency.origin";
const TREE_COMMAND: &str = "dependency.tree";
const WHY_COMMAND: &str = "dependency.why";
const USAGES_COMMAND: &str = "dependency.usages";
const BUMP_COMMAND: &str = "dependency.bump";
const STATUS_COMMAND: &str = "dependency.corpus.status";
const SCHEDULED_COMMAND: &str = "dependency.corpus.scheduled";
const CONFIG_COMMAND: &str = "dependency.config";
const SYNC_COMMAND: &str = "dependency.corpus.sync";
const INVALID_SYNC: &str = "advisory corpus sync request is invalid";
const SCHEDULED_UNAVAILABLE: &str = "scheduled advisory corpus snapshot is unavailable";
const REPORT_ROW_LIMIT: usize = 256;
const REPORT_FINDINGS_PER_ROW: usize = 16;
const REPORT_FIELD_LIMIT: usize = 160;
const FINDINGS_LIMIT: usize = 1024;
const UNROUTED_READ: &str = "dependency command issued a read that is not a dependency read";
const TOO_MANY_FINDINGS: &str = "dependency comparison exceeds the output bound";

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

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct PackageArgs {
    #[arg(value_parser = crate::parse_text, help = "Dependency name")]
    name: String,
    #[arg(long, value_parser = crate::parse_text, help = "Manifest path when the name occurs in several")]
    manifest: Option<String>,
    #[arg(long, default_value = DEFAULT_REVISION, value_parser = crate::parse_text, help = "Revision to read")]
    rev: String,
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
        #[command(flatten)]
        package: PackageArgs,
    },
    #[command(about = "Show the resolved dependency tree of one manifest")]
    Tree {
        #[arg(value_parser = crate::parse_text, help = "Manifest path, for example Cargo.toml")]
        manifest: String,
        #[arg(long, default_value = DEFAULT_REVISION, value_parser = crate::parse_text, help = "Revision to read")]
        rev: String,
    },
    #[command(about = "Explain which dependencies pull in a package and where it is pinned")]
    Why {
        #[command(flatten)]
        package: PackageArgs,
    },
    #[command(about = "List the source lines that import a direct dependency")]
    Usages {
        #[command(flatten)]
        package: PackageArgs,
    },
    #[command(about = "Preview or write a newer version of a direct dependency to its manifest")]
    Bump {
        #[command(flatten)]
        package: PackageArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Exact version; defaults to the latest stable release found by list --outdated")]
        to: Option<String>,
        #[arg(long, conflicts_with = "to", help = "Stay within the declared constraint")]
        wanted: bool,
        #[arg(long, help = "Write the manifest instead of only previewing")]
        write: bool,
    },
    #[command(about = "Preview or write the cooldown, defer and waiver policy as project config")]
    Config {
        #[arg(long, help = "Write every available file instead of only previewing")]
        write: bool,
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

pub async fn run_global(command: CorpusCommand) -> Result<Output, Failure> {
    match command {
        CorpusCommand::Status => {
            let (directory, configured) = configured()?;
            let result = gitvane_core::dependency_local::corpus_status(&directory, &configured)?;
            output(STATUS_COMMAND, "status", &result)
        }
        CorpusCommand::Scheduled => output(SCHEDULED_COMMAND, "scheduled", &scheduled_status()?),
        CorpusCommand::Sync { request } => {
            let (directory, configured) = configured()?;
            gitvane_core::dependency_local::require_online(&configured)?;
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

fn read_revision(operation: &ReadOperation) -> Result<String, Error> {
    match operation {
        ReadOperation::DependencyInventory { revision, .. }
        | ReadOperation::DependencyOrigin { revision, .. }
        | ReadOperation::DependencyTree { revision, .. }
        | ReadOperation::DependencyPaths { revision, .. }
        | ReadOperation::DependencyLocations { revision, .. }
        | ReadOperation::DependencyBumpPlan { revision, .. } => Ok(revision.as_str().to_owned()),
        ReadOperation::DependencyUsages {
            query: DependencyUsageQuery { revision: Some(revision), .. },
        } => Ok(revision.clone()),
        _ => Err(Error::Validation { reason: UNROUTED_READ.to_owned() }),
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    revision: String,
    dependencies: Vec<DependencyInsight>,
    transitive: Vec<DependencyNode>,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Explanation {
    identity: DependencyIdentity,
    paths: Vec<DependencyPath>,
    locations: DependencyLocations,
}

struct PackageRead<'a> {
    target: &'a Target,
    root: &'a Path,
    directory: &'a Path,
    configured: &'a DependencyInsightSettings,
    failed: &'a Failures,
}

impl PackageRead<'_> {
    async fn load<R, F>(
        &self,
        read: &R,
        rev: &str,
        scope: &DependencyAnalysisScope,
    ) -> Result<RoutedRead, Failure>
    where
        R: Fn(ReadOperation) -> F,
        F: Future<Output = Result<ReadResult, Error>>,
    {
        let routed = routed_read(read, self.root, scope, self.directory, self.configured)
            .await
            .map_err(|error| settled(self.failed, rev, error))?;
        require_readable(&routed.notices)?;
        Ok(routed)
    }

    fn manifest(&self, package: &PackageArgs) -> Result<Option<String>, Failure> {
        package
            .manifest
            .as_deref()
            .map(|path| self.target.repository_tree_path_argument(path))
            .transpose()
    }

    async fn direct<R, F>(
        &self,
        read: &R,
        package: &PackageArgs,
    ) -> Result<(DependencyRevision, DependencyIdentity), Failure>
    where
        R: Fn(ReadOperation) -> F,
        F: Future<Output = Result<ReadResult, Error>>,
    {
        let scope = diff_scope(&package.rev, None, self.configured);
        let routed = self.load(read, &package.rev, &scope).await?;
        require_complete(routed.incomplete)?;
        let manifest = self.manifest(package)?;
        let identity = resolve_origin_identity(routed.head, &package.name, manifest.as_deref())?;
        Ok((DependencyRevision::try_new(package.rev.clone())?, identity))
    }
}

pub async fn run(command: DependencyCommand, target: &Target) -> Result<Output, Failure> {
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
    let read = move |operation: ReadOperation| async move {
        let revision = read_revision(&operation)?;
        target.read(operation).await.map_err(|failure| {
            let error = Error::Validation { reason: failure.message() };
            failures.borrow_mut().push((revision, failure));
            error
        })
    };
    let packages = PackageRead {
        target,
        root,
        directory: &directory,
        configured: &configured,
        failed: &failed,
    };
    match command {
        DependencyCommand::List { rev, ecosystem, transitive, outdated, vulnerable } => {
            let mut scope = diff_scope(&rev, None, &configured);
            if let Some(ecosystem) = ecosystem {
                scope.ecosystems = vec![ecosystem.into()];
            }
            let generation = if outdated {
                gitvane_core::dependency_local::require_online(&configured)?;
                Some(gitvane_core::dependency_requests::begin_online_scan(&scope)?)
            } else {
                None
            };
            let RoutedRead { head: mut dependencies, inventory, incomplete, .. } =
                packages.load(&read, &rev, &scope).await?;
            distinct_rows(&mut dependencies);
            let mut nodes: Vec<DependencyNode> = if transitive {
                inventory
                    .nodes
                    .into_iter()
                    .filter(|node| matches!(node.relation, DependencyRelation::Transitive { .. }))
                    .collect()
            } else {
                Vec::new()
            };
            let mut scan_capped = false;
            if let Some(generation) = generation {
                let (selectors, capped) = registry_selectors(&dependencies);
                scan_capped = capped;
                let state = store::open_peer_sql_store(&directory)?;
                let scanned = gitvane_core::dependency_local::scan_prepared(
                    scope,
                    dependencies,
                    &selectors,
                    &configured,
                    &state,
                )
                .await?;
                gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
                dependencies = scanned.insights;
            }
            filter_rows(&mut dependencies, vulnerable, outdated)?;
            let truncated = scan_capped
                || incomplete.is_some()
                || (transitive && inventory.truncated)
                || dependencies.len() > REPORT_ROW_LIMIT
                || nodes.len() > REPORT_ROW_LIMIT
                || dependencies.iter().any(|row| row.findings.len() > REPORT_FINDINGS_PER_ROW);
            dependencies.truncate(REPORT_ROW_LIMIT);
            nodes.truncate(REPORT_ROW_LIMIT);
            for row in &mut dependencies {
                row.findings.truncate(REPORT_FINDINGS_PER_ROW);
            }
            recheck()?;
            let listing = Listing {
                revision: inventory.revision_oid,
                dependencies,
                transitive: nodes,
                truncated,
            };
            output(LIST_COMMAND, "list", &listing)
        }
        DependencyCommand::Diff { base, head } => {
            let scope = diff_scope(&head, Some(&base), &configured);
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
        DependencyCommand::Origin { package } => {
            let (revision, identity) = packages.direct(&read, &package).await?;
            let outcome = fetch_dependency_origin(&read, revision, identity)
                .await
                .map_err(|error| settled(&failed, &package.rev, error))?;
            if let DependencyOriginOutcome::Unavailable { reason } = outcome {
                return Err(unavailable(reason, root, &package.rev).into());
            }
            recheck()?;
            output(ORIGIN_COMMAND, "origin", &outcome)
        }
        DependencyCommand::Tree { manifest, rev } => {
            let manifest = target.repository_tree_path_argument(&manifest)?;
            let revision = DependencyRevision::try_new(rev.clone())?;
            let tree = fetch_dependency_tree(&read, revision, manifest)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            recheck()?;
            output(TREE_COMMAND, "tree", &tree)
        }
        DependencyCommand::Why { package } => {
            let scope = diff_scope(&package.rev, None, &configured);
            let inventory = packages.load(&read, &package.rev, &scope).await?.inventory;
            let manifest = packages.manifest(&package)?;
            let revision = DependencyRevision::try_new(package.rev.clone())?;
            let mut explained = Vec::new();
            for identity in inventory_identities(&inventory, &package.name, manifest.as_deref())? {
                let paths = fetch_dependency_paths(&read, revision.clone(), identity.clone())
                    .await
                    .map_err(|error| settled(&failed, &package.rev, error))?;
                let locations =
                    fetch_dependency_locations(&read, revision.clone(), identity.clone())
                        .await
                        .map_err(|error| settled(&failed, &package.rev, error))?;
                explained.push(Explanation { identity, paths, locations });
            }
            recheck()?;
            output(WHY_COMMAND, "why", &explained)
        }
        DependencyCommand::Usages { package } => {
            let (revision, identity) = packages.direct(&read, &package).await?;
            let query = DependencyUsageQuery {
                revision: Some(revision.as_str().to_owned()),
                identity,
                roots: Vec::new(),
            };
            let report = fetch_dependency_usages(&read, query)
                .await
                .map_err(|error| settled(&failed, &package.rev, error))?;
            recheck()?;
            output(USAGES_COMMAND, "usages", &report)
        }
        DependencyCommand::Bump { package, to, wanted, write } => {
            if write {
                target.local()?;
            }
            let (revision, identity) = packages.direct(&read, &package).await?;
            let bump = match to {
                Some(version) => BumpTarget::Fixed(version),
                None if wanted => BumpTarget::Wanted,
                None => BumpTarget::Latest,
            };
            let plan = fetch_dependency_bump_plan(&read, revision, identity, bump)
                .await
                .map_err(|error| settled(&failed, &package.rev, error))?;
            recheck()?;
            if !write {
                return output(BUMP_COMMAND, "preview", &plan);
            }
            let operation = MutationOperation::WriteDependencyBump { plan: plan.clone() };
            let result = target.mutate(operation).await?;
            expect_mutation!(result, WriteDependencyBump(_), BUMP_COMMAND);
            recheck()?;
            output(BUMP_COMMAND, "write", &plan)
        }
        DependencyCommand::Config { write } => {
            let local = target.local()?;
            let sql = store::open_peer_sql_store(&directory)?;
            let scope = diff_scope(DEFAULT_REVISION, None, &configured);
            let RoutedRead { head: mut dependencies, incomplete, .. } =
                packages.load(&read, DEFAULT_REVISION, &scope).await?;
            require_complete(incomplete)?;
            distinct_rows(&mut dependencies);
            let preview = gitvane_core::dependency_config::preview(
                &sql,
                local.common_directory(),
                root,
                gitvane_core::dependency_config::today()?,
                gitvane_core::dependency_config::advisory_npm_packages(&dependencies),
            )?;
            if !write {
                return output(CONFIG_COMMAND, "preview", &preview);
            }
            let files: Vec<ProjectFileWrite> = preview
                .sections
                .iter()
                .flat_map(|section| &section.files)
                .map(|file| ProjectFileWrite {
                    path: file.path.clone(),
                    content: file.content.clone(),
                    preimage: file.preimage.clone(),
                })
                .collect();
            let result = target.mutate(MutationOperation::WriteProjectConfig { files }).await?;
            expect_mutation!(result, WriteProjectConfig(written), CONFIG_COMMAND);
            recheck()?;
            output(CONFIG_COMMAND, "write", &written)
        }
        DependencyCommand::Corpus { command } => run_global(command).await,
    }
}
