use std::cell::RefCell;
use std::path::Path;

use clap::{Args, Subcommand};
use gitvane_core::dependency_local::{
    LIST_ROW_LIMIT, RoutedRead, distinct_rows, filter_rows, list_nodes, locked_identities,
    matched_dependency_tree, registry_selectors, require_complete, require_listed,
    require_readable, resolve_identity, routed_read, truncate_listing, unavailable,
};
use gitvane_core::dependency_policy;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::{
    BumpTarget, DependencyComparison, DependencyDelta, DependencyIdentity, DependencyInsight,
    DependencyInsightSettings, DependencyLicense, DependencyLocations, DependencyNode,
    DependencyNotice, DependencyOriginOutcome, DependencyPath, DependencyRevision,
    DependencyUsageQuery, Ecosystem, LockRewriteBlocker, ProjectFileWrite,
    SyncAdvisoryCorpusRequest,
};
use workspace_runtime::dependency_reads::{
    fetch_dependency_bump_plan, fetch_dependency_locations, fetch_dependency_origin,
    fetch_dependency_paths, fetch_dependency_usages,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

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
const LOCATE_COMMAND: &str = "dependency.locate";
const USAGES_COMMAND: &str = "dependency.usages";
const BUMP_COMMAND: &str = "dependency.bump";
const STATUS_COMMAND: &str = "dependency.corpus.status";
const SCHEDULED_COMMAND: &str = "dependency.corpus.scheduled";
const CONFIG_COMMAND: &str = "dependency.config";
const SYNC_COMMAND: &str = "dependency.corpus.sync";
const INVALID_SYNC: &str = "advisory corpus sync request is invalid";
const SCHEDULED_UNAVAILABLE: &str = "scheduled advisory corpus snapshot is unavailable";
const REPORT_FIELD_LIMIT: usize = 160;
const FINDINGS_LIMIT: usize = 1024;
const UNROUTED_READ: &str = "dependency command issued a read that is not a dependency read";
const TOO_MANY_FINDINGS: &str = "dependency comparison exceeds the output bound";

fn output<T: Serialize>(
    command: &'static str,
    operation: &'static str,
    value: &T,
) -> Result<Output, Failure> {
    report(command, operation, value, text(value)?)
}

fn report<T: Serialize>(
    command: &'static str,
    operation: &'static str,
    value: &T,
    text: String,
) -> Result<Output, Failure> {
    Output::new(command, &OperationResult { operation, data: value }, text)
}

crate::value_enum! { pub enum EcosystemArg => Ecosystem { Npm, CratesIo, #[value(name = "nuget")] NuGet, #[value(name = "pypi")] PyPi, Go, Maven, Conan, Vcpkg, Other, } }

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct PackageArgs {
    #[arg(value_parser = crate::parse_text, help = "Dependency name")]
    name: String,
    #[arg(long, value_parser = crate::parse_text, help = "Manifest path when the name occurs in several")]
    manifest: Option<String>,
    #[arg(long, value_name = "VERSION", value_parser = crate::parse_text, help = "Resolved version when the lockfile holds several")]
    resolved: Option<String>,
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
    Origin(PackageArgs),
    #[command(about = "Show the dependency tree of a manifest")]
    Tree {
        #[arg(value_parser = crate::parse_text, help = "Manifest path")]
        manifest: String,
        #[arg(long, default_value = DEFAULT_REVISION, value_parser = crate::parse_text, help = "Revision to read")]
        rev: String,
    },
    #[command(about = "Show the paths and locations of every locked version of a package")]
    Why(PackageArgs),
    #[command(about = "Show where the manifest and the lockfile name a package")]
    Locate(PackageArgs),
    #[command(about = "List the source lines that use a package")]
    Usages(PackageArgs),
    #[command(about = "Preview or apply a manifest update of a direct dependency")]
    Bump {
        #[command(flatten)]
        package: PackageArgs,
        #[arg(long, value_parser = crate::parse_text, help = "Exact version instead of the latest release")]
        to: Option<String>,
        #[arg(long, conflicts_with = "to", help = "Newest release the manifest range allows")]
        wanted: bool,
        #[arg(long, help = "Write the manifest instead of only previewing")]
        apply: bool,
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
            let mut request: SyncAdvisoryCorpusRequest = parse(&request, INVALID_SYNC)?;
            for ecosystem in &request.ecosystems {
                configured.ecosystem_enabled(*ecosystem)?;
            }
            request.budget_bytes = configured.corpus_budget_bytes;
            let transport = providers::advisory::ReqwestAdvisoryTransport::new()?;
            let sync = gitvane_core::dependency_corpus::AdvisoryCorpusSync::default();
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
    Ok(views::bounded_report(&rendered, REPORT_FIELD_LIMIT * LIST_ROW_LIMIT))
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
        ReadOperation::ListTree { revision, .. }
        | ReadOperation::FileAtRevision { revision, .. } => Ok(revision.clone()),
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped: Vec<DependencyNotice>,
}

#[derive(Serialize)]
struct Compared {
    #[serde(flatten)]
    comparison: DependencyComparison,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    licenses: Vec<DependencyDelta>,
    #[serde(rename = "licensesTruncated", skip_serializing_if = "std::ops::Not::not")]
    licenses_truncated: bool,
    #[serde(rename = "licensesNotJudged", skip_serializing_if = "Vec::is_empty")]
    licenses_not_judged: Vec<DependencyIdentity>,
    #[serde(rename = "licensesUnread", skip_serializing_if = "Option::is_none")]
    licenses_unread: Option<String>,
    #[serde(rename = "denyTomlChanged", skip_serializing_if = "std::ops::Not::not")]
    deny_toml_changed: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped: Vec<DependencyNotice>,
}

#[derive(Serialize)]
struct ExplainedVersion {
    identity: DependencyIdentity,
    paths: Vec<DependencyPath>,
    locations: DependencyLocations,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BumpApplied {
    files_written: usize,
    lockfile_unchanged: LockRewriteBlocker,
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
    let route = |rev: String| {
        let (read, failed, directory, configured) = (&read, &failed, &directory, &configured);
        async move {
            let scope = gitvane_core::dependency_local::diff_scope(&rev, None, configured);
            let routed = routed_read(read, root, &scope, directory, configured)
                .await
                .map_err(|error| settled(failed, &rev, error))?;
            require_complete(routed.incomplete)?;
            require_readable(&routed.notices)?;
            Ok::<_, Failure>(routed)
        }
    };
    let resolve = |package: PackageArgs| {
        let route = &route;
        async move {
            let PackageArgs { name, manifest, resolved, rev } = package;
            let routed = route(rev.clone()).await?;
            let manifest =
                manifest.map(|path| target.repository_tree_path_argument(&path)).transpose()?;
            let identity = resolve_identity(
                routed.head,
                routed.inventory.nodes,
                &name,
                manifest.as_deref(),
                resolved.as_deref(),
                routed.incomplete,
            )?;
            require_listed(routed.incomplete, identity.ecosystem)?;
            Ok::<_, Failure>((identity, DependencyRevision::try_new(rev.clone())?, rev))
        }
    };
    match command {
        DependencyCommand::List { rev, ecosystem, transitive, outdated, vulnerable } => {
            let mut scope = gitvane_core::dependency_local::diff_scope(&rev, None, &configured);
            let wanted = ecosystem.map(Ecosystem::from);
            if let Some(wanted) = wanted {
                scope.ecosystems.retain(|&kept| kept == Ecosystem::Other && wanted != kept);
                scope.ecosystems.push(wanted);
            }
            let generation = if outdated {
                gitvane_core::dependency_local::require_online(&configured)?;
                Some(gitvane_core::dependency_requests::begin_online_scan(&scope)?)
            } else {
                None
            };
            let RoutedRead { head: mut dependencies, inventory, incomplete, notices, .. } =
                routed_read(&read, root, &scope, &directory, &configured)
                    .await
                    .map_err(|error| settled(&failed, &rev, error))?;
            require_readable(&notices)?;
            distinct_rows(&mut dependencies);
            let mut nodes = list_nodes(inventory.nodes, transitive);
            let listed = |found: Ecosystem| wanted.is_none_or(|wanted| wanted == found);
            dependencies.retain(|row| listed(row.identity.ecosystem));
            nodes.retain(|node| listed(node.identity.ecosystem));
            let mut scan_capped = false;
            if let Some(generation) = generation {
                let (selectors, capped) = registry_selectors(&dependencies);
                scan_capped = capped;
                let state = store::open_peer_sql_store(&directory)?;
                let include_release_times = match target {
                    Target::Local(local) => {
                        let policies = dependency_policy::read(&state, local.common_directory())?;
                        policies.cooldown.days_for(Ecosystem::Npm) > 0
                    }
                    Target::Remote(_) => false,
                };
                let scanned = gitvane_core::dependency_local::scan_prepared(
                    scope,
                    dependencies,
                    &selectors,
                    &configured,
                    &state,
                    include_release_times,
                )
                .await?;
                gitvane_core::dependency_requests::requests().checkpoint(&generation)?;
                dependencies = scanned.insights;
            }
            filter_rows(&mut dependencies, vulnerable, outdated)?;
            let rows_truncated = truncate_listing(&mut dependencies, &mut nodes);
            let truncated = rows_truncated
                || scan_capped
                || incomplete.is_some()
                || (transitive && inventory.truncated);
            recheck()?;
            let listing = Listing {
                revision: inventory.revision_oid,
                dependencies,
                transitive: nodes,
                truncated,
                skipped: notices.into_iter().filter(|it| it.skipped_file().is_some()).collect(),
            };
            let text = views::dependency::list(
                &listing.dependencies,
                &listing.transitive,
                &listing.skipped,
                listing.truncated,
            );
            report(LIST_COMMAND, "list", &listing, text)
        }
        DependencyCommand::Diff { base, head } => {
            let scope = gitvane_core::dependency_local::diff_scope(&head, Some(&base), &configured);
            let (diff, skipped) = gitvane_core::dependency_local::compare(
                &read,
                root,
                &scope,
                &directory,
                &configured,
            )
            .await
            .map_err(|error| settled(&failed, &head, error))?;
            recheck()?;
            let result = diff.comparison;
            let mut licenses: Vec<DependencyDelta> = diff
                .changed
                .into_iter()
                .filter(|it| it.license.as_ref().is_some_and(DependencyLicense::is_noteworthy))
                .collect();
            licenses.sort_by_key(|it| it.license.as_ref().is_none_or(|it| it.concern.is_none()));
            let licenses_truncated = licenses.len() > FINDINGS_LIMIT;
            licenses.truncate(FINDINGS_LIMIT);
            let count = result.introduced.len()
                + result.fixed.len()
                + result.unchanged.len()
                + result.added.len()
                + result.removed.len()
                + result.incomparable.len();
            if count > FINDINGS_LIMIT {
                return Err(Error::Validation { reason: TOO_MANY_FINDINGS.to_owned() }.into());
            }
            let mut text = views::dependency::comparison(&result, &skipped);
            let licenses_not_judged = diff.licenses_not_judged;
            text.push_str(&views::dependency::licenses(
                &licenses,
                &licenses_not_judged,
                licenses_truncated,
            ));
            let licenses_unread = diff.licenses_unread;
            let deny_toml_changed = diff.deny_toml_changed;
            text.push_str(&views::dependency::license_notes(
                licenses_unread.as_deref(),
                deny_toml_changed,
            ));
            let compared = Compared {
                comparison: result,
                licenses,
                licenses_truncated,
                licenses_not_judged,
                licenses_unread,
                deny_toml_changed,
                skipped,
            };
            report(DIFF_COMMAND, "diff", &compared, text)
        }
        DependencyCommand::Origin(package) => {
            let (identity, revision, rev) = resolve(package).await?;
            let outcome = fetch_dependency_origin(&read, revision, identity)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            if let DependencyOriginOutcome::Unavailable { reason } = outcome {
                return Err(unavailable(reason, root, &rev).into());
            }
            recheck()?;
            output(ORIGIN_COMMAND, "origin", &outcome)
        }
        DependencyCommand::Tree { manifest, rev } => {
            let manifest = target.repository_tree_path_argument(&manifest)?;
            let tree = matched_dependency_tree(
                &read,
                root,
                &directory,
                &configured,
                rev.clone(),
                manifest,
            )
            .await
            .map_err(|error| settled(&failed, &rev, error))?;
            recheck()?;
            let text = views::dependency::tree(&tree)?;
            report(TREE_COMMAND, "tree", &tree, text)
        }
        DependencyCommand::Why(package) => {
            let PackageArgs { name, manifest, resolved, rev } = package;
            let routed = route(rev.clone()).await?;
            let manifest =
                manifest.map(|path| target.repository_tree_path_argument(&path)).transpose()?;
            let identities = locked_identities(
                routed.head,
                routed.inventory,
                &name,
                manifest.as_deref(),
                resolved.as_deref(),
                routed.incomplete,
            )?;
            let revision = DependencyRevision::try_new(rev.clone())?;
            let mut versions = Vec::with_capacity(identities.len());
            for identity in identities {
                require_listed(routed.incomplete, identity.ecosystem)?;
                let mut asked = identity.clone();
                if let Some(wanted) = manifest.as_ref() {
                    asked.manifest_path.clone_from(wanted);
                }
                let mut paths = fetch_dependency_paths(&read, revision.clone(), asked)
                    .await
                    .map_err(|error| settled(&failed, &rev, error))?;
                if let Some(wanted) = manifest.as_deref() {
                    paths.retain(|path| {
                        path.hops.first().is_some_and(|hop| hop.manifest_path == wanted)
                    });
                }
                let locations =
                    fetch_dependency_locations(&read, revision.clone(), identity.clone())
                        .await
                        .map_err(|error| settled(&failed, &rev, error))?;
                versions.push(ExplainedVersion { identity, paths, locations });
            }
            recheck()?;
            let text = views::dependency::why(
                versions.iter().map(|it| (&it.identity, it.paths.as_slice(), &it.locations)),
            );
            report(WHY_COMMAND, "why", &versions, text)
        }
        DependencyCommand::Locate(package) => {
            let (identity, revision, rev) = resolve(package).await?;
            let locations = fetch_dependency_locations(&read, revision, identity.clone())
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            recheck()?;
            let text = views::dependency::locations(&identity, &locations);
            report(LOCATE_COMMAND, "locate", &locations, text)
        }
        DependencyCommand::Usages(package) => {
            let (identity, _, rev) = resolve(package).await?;
            let query =
                DependencyUsageQuery { revision: Some(rev.clone()), identity, roots: Vec::new() };
            let usages = fetch_dependency_usages(&read, query)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            recheck()?;
            let text = views::dependency::usages(&usages);
            report(USAGES_COMMAND, "usages", &usages, text)
        }
        DependencyCommand::Bump { package, to, wanted, apply } => {
            let (identity, revision, rev) = resolve(package).await?;
            let unpinned = if wanted { BumpTarget::Wanted } else { BumpTarget::Latest };
            let goal = to.map_or(unpinned, BumpTarget::Fixed);
            let plan = fetch_dependency_bump_plan(&read, revision, identity, goal)
                .await
                .map_err(|error| settled(&failed, &rev, error))?;
            recheck()?;
            if !apply {
                return output(BUMP_COMMAND, "preview", &plan);
            }
            let lockfile = plan.lockfile;
            let result = target.mutate(MutationOperation::WriteDependencyBump { plan }).await?;
            expect_mutation!(result, WriteDependencyBump(files_written), BUMP_COMMAND);
            recheck()?;
            let applied = BumpApplied { files_written, lockfile_unchanged: lockfile };
            output(BUMP_COMMAND, "apply", &applied)
        }
        DependencyCommand::Config { write } => {
            let local = target.local()?;
            let sql = store::open_peer_sql_store(&directory)?;
            let scope =
                gitvane_core::dependency_local::diff_scope(DEFAULT_REVISION, None, &configured);
            let RoutedRead { head: mut dependencies, incomplete, notices, .. } =
                routed_read(&read, root, &scope, &directory, &configured)
                    .await
                    .map_err(|error| settled(&failed, DEFAULT_REVISION, error))?;
            require_complete(incomplete)?;
            require_readable(&notices)?;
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
