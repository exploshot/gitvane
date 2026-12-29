mod input;
mod lockfile;
mod manifest;

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use shared_errors::Result;
use shared_types::dependency_insights::{
    AdvisoryProvenance, DeclaredConstraint, DependencyIdentity, DependencyInsight,
    DependencyInsightStatus, Ecosystem, PackageSource, ReleaseAvailability, ResolutionState,
};

use crate::inventory::LockGraph;

const MANIFEST_NOT_PARSED: &str = "manifest was not parsed";
const LOCKFILE_NOT_PARSED: &str = "lockfile was not parsed";

pub(crate) use input::validate_document;
pub use input::{MAX_CARGO_DOCUMENT_BYTES, MAX_CARGO_TOML_DEPTH, MAX_CARGO_TOML_NODES};

#[derive(Debug, Clone, Copy)]
pub struct CargoLockfile<'a> {
    pub path: &'a str,
    pub text: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct CargoAnalysisInput<'a> {
    pub manifest_path: &'a str,
    pub manifest_text: &'a str,
    pub workspace_root: &'a str,
    pub workspace_manifest: Option<&'a str>,
    pub lockfile: Option<CargoLockfile<'a>>,
}

pub struct ParsedCargoManifest(manifest::Manifest);

pub struct ParsedCargoLockfile(lockfile::LockedPackages);

pub trait CargoDocumentParser {
    fn parse_manifest(&mut self, text: &str, path: &str) -> Result<ParsedCargoManifest>;
    fn parse_lockfile(&mut self, input: CargoLockfile<'_>) -> Result<ParsedCargoLockfile>;
}

pub struct StandardCargoDocumentParser;

impl CargoDocumentParser for StandardCargoDocumentParser {
    fn parse_manifest(&mut self, text: &str, path: &str) -> Result<ParsedCargoManifest> {
        manifest::document(text, path).map(ParsedCargoManifest)
    }

    fn parse_lockfile(&mut self, input: CargoLockfile<'_>) -> Result<ParsedCargoLockfile> {
        lockfile::parse(input).map(ParsedCargoLockfile)
    }
}

#[derive(Default)]
pub(crate) struct CargoDocumentCache {
    manifests: BTreeMap<String, ParsedCargoManifest>,
    lockfiles: BTreeMap<String, ParsedCargoLockfile>,
    unreadable_members: BTreeSet<String>,
}

impl CargoDocumentCache {
    pub(crate) fn has_workspace(
        &mut self,
        text: &str,
        path: &str,
        parser: &mut impl CargoDocumentParser,
    ) -> Result<bool> {
        manifest::cached_has_workspace(text, path, &mut self.manifests, parser)
    }

    pub(crate) fn unreadable_member(&self, path: &str) -> bool {
        self.unreadable_members.contains(path)
    }

    pub(crate) fn package_license(
        &self,
        path: &str,
        root: &str,
    ) -> Result<Option<(String, String, String)>> {
        let manifest = self
            .manifests
            .get(path)
            .ok_or_else(|| input::manifest_error(path, MANIFEST_NOT_PARSED))?;
        let workspace =
            self.manifests.get(&manifest::root_manifest_path(root)).map(|document| &document.0);
        let Some((name, Some(version))) = manifest::package_identity(&manifest.0, workspace, path)?
        else {
            return Ok(None);
        };
        Ok(manifest::package_license(&manifest.0, workspace, path)?
            .map(|license| (name.to_owned(), version.to_owned(), license.to_owned())))
    }

    pub(crate) fn lock_graph(&self, path: &str) -> Result<LockGraph> {
        let packages = self
            .lockfiles
            .get(path)
            .ok_or_else(|| input::lockfile_error(path, LOCKFILE_NOT_PARSED))?;
        lockfile::graph(path, &packages.0)
    }
}

pub(crate) fn analyze_cargo_cached(
    input: CargoAnalysisInput<'_>,
    cache: &mut CargoDocumentCache,
    parser: &mut impl CargoDocumentParser,
    revision_documents: Option<&BTreeMap<String, Vec<u8>>>,
) -> Result<Vec<DependencyInsight>> {
    input::validate_scope(&input)?;
    let declarations = manifest::parse(&input, &mut cache.manifests, parser)?;
    let root_path = manifest::root_manifest_path(input.workspace_root);
    let member_patterns = cache
        .manifests
        .get(&root_path)
        .and_then(|document| manifest::workspace_member_patterns(&document.0))
        .map(|(members, exclude)| (members.to_vec(), exclude.to_vec()));
    let workspace_members = match member_patterns.as_ref() {
        Some((members, exclude)) => manifest::workspace_members(
            input.workspace_root,
            members,
            exclude,
            revision_documents,
            &mut cache.manifests,
            &mut cache.unreadable_members,
            parser,
        )?,
        None => None,
    };
    let manifest = cache
        .manifests
        .get(input.manifest_path)
        .ok_or_else(|| input::manifest_error(input.manifest_path, "manifest was not parsed"))?;
    let workspace_manifest = cache.manifests.get(&root_path).map(|document| &document.0);
    let package_identity =
        manifest::package_identity(&manifest.0, workspace_manifest, input.manifest_path)?;
    let locked = input
        .lockfile
        .map(|lock| match cache.lockfiles.entry(lock.path.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => Ok(entry.insert(parser.parse_lockfile(lock)?)),
        })
        .transpose()?;
    let mut insights = Vec::new();
    for declaration in declarations {
        let base = DependencyInsight {
            identity: DependencyIdentity {
                ecosystem: Ecosystem::CratesIo,
                name: declaration.name.clone(),
                alias_of: declaration.alias_of.clone(),
                source: declaration.package_source,
                version: None,
                manifest_path: input.manifest_path.to_owned(),
                workspace_root: input.workspace_root.to_owned(),
            },
            declared: DeclaredConstraint {
                raw: declaration.requirement.clone(),
                span: Some(declaration.span),
                kind: declaration.kind,
                section: Some(declaration.section.clone()),
            },
            resolved: None,
            resolution_state: ResolutionState::Unresolved,
            unsupported_reason: None,
            failure_reason: None,
            findings: Vec::new(),
            releases: ReleaseAvailability::default(),
            provenance: AdvisoryProvenance::default(),
            status: DependencyInsightStatus::Unknown,
        };
        if declaration.package_source != PackageSource::Registry {
            push(&mut insights, unsupported(base), input.manifest_path)?;
            continue;
        }
        let Some(packages) = locked.as_deref() else {
            let mut insight = base;
            insight.resolution_state = ResolutionState::LockfileMissing;
            push(&mut insights, insight, input.manifest_path)?;
            continue;
        };
        let matches = lockfile::resolve(
            &declaration,
            &packages.0,
            package_identity,
            workspace_members.as_ref(),
            input.manifest_path,
        )?;
        if matches.is_empty() {
            push(&mut insights, base, input.manifest_path)?;
        } else {
            for package in matches {
                let mut insight = base.clone();
                insight.identity.source = package.package_source;
                if package.package_source == PackageSource::Registry {
                    insight.resolved = Some(package.resolved.clone());
                    insight.resolution_state = ResolutionState::Resolved;
                } else {
                    insight = unsupported(insight);
                }
                push(&mut insights, insight, input.manifest_path)?;
            }
        }
    }
    Ok(insights)
}

fn unsupported(mut insight: DependencyInsight) -> DependencyInsight {
    insight.resolution_state = ResolutionState::UnsupportedSource;
    insight.status = DependencyInsightStatus::Unsupported;
    insight
}

fn push(
    insights: &mut Vec<DependencyInsight>,
    insight: DependencyInsight,
    path: &str,
) -> Result<()> {
    if insights.len() >= shared_types::dependency_insights::MAX_DEPENDENCY_INSIGHTS {
        return Err(input::manifest_error(path, input::DEPENDENCY_LIMIT));
    }
    insights.push(insight);
    Ok(())
}
