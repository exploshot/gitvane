use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, RelaySpaceError, Result, TeamDocumentRejection};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanCiStatus, MultiplanDependency, MultiplanDependencyKind,
    MultiplanGroup, MultiplanPr, MultiplanPrLiveState, MultiplanPrSource, MultiplanPrStatus,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSnapshot, MultiplanStep,
};
use store::{ForeignOwner, RecordId, SpaceHash, SpaceKey, SqlStore, StoredSpaceDocument};
use team_docs::{
    DeviceKey, DocumentIdentity, KeyVault, MultiplanDocument, PlanFacts, Programme,
    ProgrammeDependency, ProgrammeGroup, ProgrammeOutline, ProgrammePlan, ProgrammeStatement,
    ProgrammeStep, ReportedPlan, SpaceId, SpaceIdentity, TeamDocumentKind,
};

use crate::blocking::run_blocking;
use crate::multiplan::analyse_multiplan;
use crate::multiplan_imports::refresh_provider_facts;
use crate::repository_scope::repository_identity_from_directory;
use crate::space_replica::{OpenSpace, document_identity};
use crate::team_identity::local_device;

const OPERATION: &str = "space_programmes";
const SHARED_PROGRAMME_PREFIX: &str = "shared:";
const REPOSITORY_SEPARATOR: char = '/';
const SHARED_REVISION: i64 = 1;
const UNDATED: i64 = 0;
const UNREAD_PROGRAMME: &str = "a programme could not be read for its space";

struct LocalProgramme {
    id: String,
    roots: BTreeSet<String>,
    statement: ProgrammeStatement,
}

#[derive(Default)]
pub(crate) struct LocalProgrammes {
    stated: Vec<LocalProgramme>,
    unread: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgrammeAuthor {
    pub device_id: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FactReport {
    pub reporter: ProgrammeAuthor,
    pub reported_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanReport {
    pub author: ProgrammeAuthor,
    pub facts: Option<FactReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedProgramme {
    pub snapshot: MultiplanSnapshot,
    pub authors: Vec<ProgrammeAuthor>,
    pub plans: BTreeMap<String, PlanReport>,
}

impl SharedProgramme {
    pub fn id(&self) -> &str {
        &self.snapshot.multiplan.id
    }

    pub fn analysis(&self) -> Result<MultiplanAnalysis> {
        analyse_multiplan(&self.snapshot, None)
    }

    pub fn beside(&self, local: &MultiplanSnapshot) -> Result<MultiplanAnalysis> {
        let mut merged = local.clone();
        for pr in &self.snapshot.prs {
            let mut pr = pr.clone();
            let same = |held: &&MultiplanPr| {
                (&held.repository.owner, &held.repository.name)
                    == (&pr.repository.owner, &pr.repository.name)
            };
            if let Some(held) = local.prs.iter().find(same) {
                pr.repository_id = held.repository_id.clone();
            }
            if !merged.multiplan.repository_ids.contains(&pr.repository_id) {
                merged.multiplan.repository_ids.push(pr.repository_id.clone());
            }
            merged.prs.push(pr);
        }
        let shown: BTreeSet<&str> = merged.prs.iter().map(|pr| pr.id.as_str()).collect();
        let known = |edge: &&MultiplanDependency| {
            shown.contains(edge.from_pr_id.as_str()) && shown.contains(edge.to_pr_id.as_str())
        };
        merged.dependencies.extend(self.snapshot.dependencies.iter().filter(known).cloned());
        let groups: BTreeSet<&str> = local.groups.iter().map(|group| group.id.as_str()).collect();
        let missing = |group: &&MultiplanGroup| !groups.contains(group.id.as_str());
        merged.groups.extend(self.snapshot.groups.iter().filter(missing).cloned());
        analyse_multiplan(&merged, None)
    }
}

fn linked_roots(store: &SqlStore, space: &SpaceKey) -> Result<BTreeMap<String, String>> {
    Ok(store::list_space_links(store)?
        .into_iter()
        .filter(|(_, link)| link.space == *space)
        .map(|(repository, link)| (repository, link.root))
        .collect())
}

pub(crate) async fn local_programmes(
    store: &SqlStore,
    space: SpaceId,
    reported_at_ms: i64,
) -> Result<LocalProgrammes> {
    let roots = linked_roots(store, space.as_bytes())?;
    let mut programmes = LocalProgrammes::default();
    if roots.is_empty() {
        return Ok(programmes);
    }
    for multiplan in store::list_multiplans(store)? {
        match stated_programme(store, &multiplan.id, &roots, reported_at_ms).await {
            Ok(stated) => programmes.stated.extend(stated),
            Err(error) => {
                tracing::warn!(programme = %multiplan.id, %error, "{UNREAD_PROGRAMME}");
                programmes.unread.insert(multiplan.id);
            }
        }
    }
    Ok(programmes)
}

pub(crate) async fn programme_digest(store: &SqlStore, space: SpaceId) -> Result<SpaceHash> {
    let mut contents = Sha256::new();
    for programme in local_programmes(store, space, UNDATED).await?.stated {
        let text = serde_json::to_vec(&(programme.id, programme.statement))
            .map_err(|_| team_docs::rejected(TeamDocumentRejection::Encode))?;
        contents.update(Sha256::digest(text));
    }
    Ok(contents.finalize().into())
}

async fn linked_root(
    store: &SqlStore,
    repository_id: &str,
    roots: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let id = match RecordId::parse(repository_id) {
        Err(Error::Validation { .. }) => return Ok(None),
        parsed => parsed?,
    };
    let Some(record) = store.find_repository(id).await? else {
        return Ok(None);
    };
    let directory = PathBuf::from(record.canonical_git_dir.as_str());
    let identity = run_blocking(OPERATION, move || {
        if git_engine::git_directory_unavailable_reason(&directory).is_some() {
            return Ok(None);
        }
        repository_identity_from_directory(&directory).map(Some)
    })
    .await?;
    Ok(identity.and_then(|identity| roots.get(identity.as_str()).cloned()))
}

async fn linked_repositories(
    store: &SqlStore,
    snapshot: &MultiplanSnapshot,
    roots: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
    let repositories: BTreeSet<&String> = snapshot.prs.iter().map(|pr| &pr.repository_id).collect();
    let mut linked = BTreeMap::new();
    for repository in repositories {
        if let Some(root) = linked_root(store, repository, roots).await? {
            linked.insert(repository.clone(), root);
        }
    }
    Ok(linked)
}

async fn stated_programme(
    store: &SqlStore,
    id: &str,
    roots: &BTreeMap<String, String>,
    reported_at_ms: i64,
) -> Result<Option<LocalProgramme>> {
    let Some(mut snapshot) = store::load_multiplan(store, id)? else {
        return Ok(None);
    };
    let heads = store::load_multiplan_pr_heads(store, id)?;
    refresh_provider_facts(store, &mut snapshot, &heads).await?;
    let linked = linked_repositories(store, &snapshot, roots).await?;
    let shared: BTreeMap<&str, (String, &MultiplanPr)> = snapshot
        .prs
        .iter()
        .filter_map(|pr| {
            let root = linked.get(&pr.repository_id)?;
            Some((pr.id.as_str(), (plan_id(root, &pr.source), pr)))
        })
        .collect();
    if shared.is_empty() {
        return Ok(None);
    }
    let plan = |pr_id: &str| shared.get(pr_id).map(|(plan, _)| plan.clone());
    let statement = ProgrammeStatement {
        outline: ProgrammeOutline {
            title: snapshot.multiplan.title.clone(),
            goal: snapshot.multiplan.goal.clone(),
        },
        groups: snapshot
            .groups
            .iter()
            .filter(|group| shared.values().any(|(_, pr)| pr.group_id == group.id))
            .map(|group| ProgrammeGroup {
                id: group.id.clone(),
                label: group.label.clone(),
                order: group.order,
            })
            .collect(),
        plans: shared.values().map(|(id, pr)| stated_plan(id, pr)).collect(),
        dependencies: snapshot
            .dependencies
            .iter()
            .filter_map(|edge| {
                let (from, to) = plan(&edge.from_pr_id).zip(plan(&edge.to_pr_id))?;
                Some(ProgrammeDependency { from, to, kind: edge.kind })
            })
            .collect(),
        facts: shared
            .values()
            .map(|(id, pr)| PlanFacts {
                plan: id.clone(),
                status: pr.status,
                checks: pr.ci,
                review: pr.live_state.and_then(|live| live.review_decision),
                mergeable: pr.live_state.and_then(|live| live.mergeable),
                reported_at_ms,
            })
            .collect(),
    };
    let roots = linked.into_values().collect();
    Ok(Some(LocalProgramme { id: id.to_owned(), roots, statement }))
}

fn plan_id(root: &str, source: &MultiplanPrSource) -> String {
    match source {
        MultiplanPrSource::Provider { identity } => {
            format!("{root}/{}/{}", identity.repository_remote_id, identity.remote_pull_request_id)
        }
        MultiplanPrSource::Local { branch_ref } => format!("{root}:{branch_ref}"),
    }
}

fn stated_plan(id: &str, pr: &MultiplanPr) -> ProgrammePlan {
    let MultiplanRepository { owner, name, .. } = &pr.repository;
    ProgrammePlan {
        id: id.to_owned(),
        key: pr.key.clone(),
        title: pr.title.clone(),
        repository: if owner.is_empty() {
            name.clone()
        } else {
            format!("{owner}{REPOSITORY_SEPARATOR}{name}")
        },
        group: pr.group_id.clone(),
        steps: pr
            .steps
            .iter()
            .map(|step| ProgrammeStep { label: step.label.clone(), done: step.done })
            .collect(),
        size: pr.size,
        estimated_minutes: pr.estimated_minutes,
    }
}

pub(crate) fn state_programmes(open: &OpenSpace, local: LocalProgrammes) -> Result<Vec<String>> {
    let mut registered = Vec::new();
    for document in store::list_space_documents(&open.store, open.space.as_bytes())? {
        let identity = document_identity(&document)?;
        if identity.kind() == TeamDocumentKind::Multiplan {
            registered.push(identity);
        }
    }
    let mut held = Vec::new();
    let mut settled = local.unread;
    for LocalProgramme { id, roots, statement } in local.stated {
        let known = registered
            .iter()
            .find(|identity| identity.scope() == id && roots.contains(identity.root()));
        let identity = match (known, roots.first()) {
            (Some(identity), _) => identity.clone(),
            (None, Some(root)) => DocumentIdentity::new(root, TeamDocumentKind::Multiplan, &id)?,
            (None, None) => continue,
        };
        match state(open, &identity, Some(&statement)) {
            Err(Error::TeamDocument { .. }) => held.push(identity.name()),
            stated => stated?,
        }
        settled.insert(id);
    }
    for identity in registered.iter().filter(|identity| !settled.contains(identity.scope())) {
        state(open, identity, None)?;
    }
    Ok(held)
}

fn state(
    open: &OpenSpace,
    identity: &DocumentIdentity,
    statement: Option<&ProgrammeStatement>,
) -> Result<()> {
    let Some(owner) = open.owner(identity)? else {
        return Ok(());
    };
    let name = identity.name();
    let document = stored_programme(&open.store, &name)?;
    let changed = document.state(open.identity.signing(), statement)?;
    if !store::claim_team_document(&open.store, &name, &owner, ForeignOwner::Keep)? {
        return Ok(());
    }
    let registered = StoredSpaceDocument {
        name: name.clone(),
        root: identity.root().to_owned(),
        scope: identity.scope().to_owned(),
    };
    store::register_linked_document(&open.store, &owner, &registered)?;
    if !changed {
        return Ok(());
    }
    store::merge_team_snapshot(&open.store, &name, |stored| {
        for update in stored {
            document.merge(update)?;
        }
        let snapshot = document.snapshot()?;
        if snapshot.len() > MAX_TEAM_DOCUMENT_BYTES {
            return Err(team_docs::rejected(TeamDocumentRejection::TooLarge));
        }
        Ok(snapshot)
    })
}

fn stored_programme(store: &SqlStore, name: &str) -> Result<MultiplanDocument> {
    let document = MultiplanDocument::named(name, store::fresh_team_document_peer()?)?;
    for update in store::list_team_changes(store, name)? {
        document.merge(&update)?;
    }
    Ok(document)
}

pub fn is_shared_programme(id: &str) -> bool {
    id.starts_with(SHARED_PROGRAMME_PREFIX)
}

struct ReadProgramme {
    space: SpaceKey,
    id: String,
    programme: Programme,
    own: String,
    labels: Arc<BTreeMap<String, String>>,
    held: Option<MultiplanSnapshot>,
}

fn read_programmes(
    store: &Arc<SqlStore>,
    vault: &dyn KeyVault,
    wanted: Option<&str>,
) -> Result<Vec<ReadProgramme>> {
    let mut read = Vec::new();
    for (space, _) in store::list_spaces(store)? {
        let roots: BTreeSet<String> = linked_roots(store, &space)?.into_values().collect();
        let mut programmes = Vec::new();
        for document in store::list_space_documents(store, &space)? {
            let identity = document_identity(&document)?;
            let id = identity.scope();
            let asked = wanted.is_none_or(|wanted| wanted == id || wanted == shared_id(&document));
            if identity.kind() != TeamDocumentKind::Multiplan
                || !roots.contains(identity.root())
                || !asked
            {
                continue;
            }
            let Some(programme) = stored_programme(store, &document.name)?.programme()? else {
                continue;
            };
            let held = store::load_multiplan(store, id)?;
            if held.is_none() || programme.authors.len() > 1 {
                programmes.push((document, programme, held));
            }
        }
        if programmes.is_empty() {
            continue;
        }
        let key = local_device(vault)?;
        let labels = Arc::new(device_labels(store, &key, SpaceId::from_bytes(space))?);
        for (document, programme, held) in programmes {
            read.push(ReadProgramme {
                space,
                id: if held.is_some() { document.scope } else { shared_id(&document) },
                programme,
                own: key.device_id().to_hex(),
                labels: Arc::clone(&labels),
                held,
            });
        }
    }
    Ok(read)
}

fn shared_id(document: &StoredSpaceDocument) -> String {
    format!("{SHARED_PROGRAMME_PREFIX}{}", document.name)
}

pub async fn shared_programmes(
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
) -> Result<Vec<SharedProgramme>> {
    select_programmes(store, vault, None).await
}

pub async fn find_shared_programme(
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    id: &str,
) -> Result<Option<SharedProgramme>> {
    Ok(select_programmes(store, vault, Some(id.to_owned())).await?.pop())
}

async fn select_programmes(
    store: Arc<SqlStore>,
    vault: Arc<dyn KeyVault + Send + Sync>,
    wanted: Option<String>,
) -> Result<Vec<SharedProgramme>> {
    let reading = Arc::clone(&store);
    let read = run_blocking(OPERATION, move || {
        read_programmes(&reading, vault.as_ref(), wanted.as_deref())
    })
    .await?;
    let mut shared = Vec::new();
    for mut programme in read {
        if let Some(held) = programme.held.take() {
            let roots = linked_roots(&store, &programme.space)?;
            let linked = linked_repositories(&store, &held, &roots).await?;
            keep_foreign_plans(&mut programme, &held, &linked);
        }
        shared.push(shared_programme(programme));
    }
    Ok(shared)
}

fn keep_foreign_plans(
    read: &mut ReadProgramme,
    held: &MultiplanSnapshot,
    linked: &BTreeMap<String, String>,
) {
    let local: BTreeMap<String, &String> = held
        .prs
        .iter()
        .filter_map(|pr| Some((plan_id(linked.get(&pr.repository_id)?, &pr.source), &pr.id)))
        .collect();
    let ReadProgramme { programme, own, .. } = read;
    let ids: BTreeSet<&String> = held.prs.iter().map(|pr| &pr.id).collect();
    programme.plans.retain(|reported| {
        let id = &reported.plan.id;
        !local.contains_key(id) && !ids.contains(id) && reported.author != *own
    });
    let foreign: BTreeSet<&String> =
        programme.plans.iter().map(|reported| &reported.plan.id).collect();
    programme
        .dependencies
        .retain(|edge| foreign.contains(&edge.from) || foreign.contains(&edge.to));
    for edge in &mut programme.dependencies {
        for end in [&mut edge.from, &mut edge.to] {
            if let Some(id) = local.get(&*end) {
                *end = (*id).clone();
            }
        }
    }
}

fn device_labels(
    store: &Arc<SqlStore>,
    key: &DeviceKey,
    space: SpaceId,
) -> Result<BTreeMap<String, String>> {
    let identity = Arc::new(SpaceIdentity::of_device(key)?);
    let open = match OpenSpace::load(Arc::clone(store), identity, space) {
        Err(Error::RelaySpace { reason: RelaySpaceError::NotAdmitted }) => {
            return Ok(BTreeMap::new());
        }
        open => open?,
    };
    let devices = open.keys.status().devices;
    Ok(devices.into_iter().map(|device| (device.device_id, device.label)).collect())
}

fn shared_programme(read: ReadProgramme) -> SharedProgramme {
    let ReadProgramme { id, programme, labels, .. } = read;
    let author = |device: &String| ProgrammeAuthor {
        device_id: device.clone(),
        label: labels.get(device).cloned(),
    };
    let plans = programme
        .plans
        .iter()
        .map(|reported| {
            let facts = reported.facts.as_ref().map(|held| FactReport {
                reporter: author(&held.reporter),
                reported_at_ms: held.facts.reported_at_ms,
            });
            (reported.plan.id.clone(), PlanReport { author: author(&reported.author), facts })
        })
        .collect();
    let authors = programme.authors.iter().map(author).collect();
    SharedProgramme { snapshot: reported_snapshot(id, programme), authors, plans }
}

fn reported_snapshot(id: String, programme: Programme) -> MultiplanSnapshot {
    let repositories: BTreeSet<&String> =
        programme.plans.iter().map(|reported| &reported.plan.repository).collect();
    let repository_ids = repositories.into_iter().cloned().collect();
    MultiplanSnapshot {
        groups: programme
            .groups
            .into_iter()
            .map(|group| MultiplanGroup {
                id: group.id,
                multiplan_id: id.clone(),
                label: group.label,
                order: group.order,
            })
            .collect(),
        prs: programme.plans.into_iter().map(|reported| reported_pr(&id, reported)).collect(),
        dependencies: (0..)
            .zip(programme.dependencies)
            .map(|(index, edge)| MultiplanDependency {
                id: format!("{id}:{index}"),
                multiplan_id: id.clone(),
                from_pr_id: edge.from,
                to_pr_id: edge.to,
                kind: match edge.kind {
                    MultiplanDependencyKind::Stack => MultiplanDependencyKind::MergeFirst,
                    kind => kind,
                },
                evidence: None,
            })
            .collect(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
        multiplan: Multiplan {
            id,
            title: programme.outline.title,
            goal: programme.outline.goal,
            revision: SHARED_REVISION,
            content_hash: String::new(),
            repository_ids,
            agent_questions_enabled: false,
            created_at_ms: UNDATED,
            updated_at_ms: UNDATED,
        },
    }
}

fn reported_pr(multiplan_id: &str, reported: ReportedPlan) -> MultiplanPr {
    let plan = reported.plan;
    let (status, ci, live_state) = match reported.facts.map(|held| held.facts) {
        Some(facts) => (
            match facts.status {
                MultiplanPrStatus::WaitsYou => MultiplanPrStatus::NotStarted,
                status => status,
            },
            facts.checks,
            Some(MultiplanPrLiveState {
                review_decision: facts.review,
                mergeable: facts.mergeable,
            }),
        ),
        None => (MultiplanPrStatus::NotStarted, MultiplanCiStatus::Unknown, None),
    };
    MultiplanPr {
        multiplan_id: multiplan_id.to_owned(),
        source: MultiplanPrSource::Local { branch_ref: plan.key.clone() },
        repository: match plan.repository.rsplit_once(REPOSITORY_SEPARATOR) {
            Some((owner, name)) if !owner.is_empty() && !name.is_empty() => MultiplanRepository {
                owner: owner.to_owned(),
                name: name.to_owned(),
                local_path: None,
            },
            _ => MultiplanRepository::unresolved(&plan.repository),
        },
        repository_id: plan.repository,
        repository_state: MultiplanRepositoryState::NotOpenedLocally,
        group_id: plan.group,
        title: plan.title,
        key: plan.key,
        stack_id: None,
        stack_position: None,
        status,
        ci,
        live_state,
        content_hash: String::new(),
        steps: (0..)
            .zip(plan.steps)
            .map(|(index, step)| MultiplanStep {
                id: format!("{}:{index}", plan.id),
                label: step.label,
                done: step.done,
                evidence: None,
                selector: None,
            })
            .collect(),
        id: plan.id,
        verify_checks: Vec::new(),
        size: plan.size,
        estimated_minutes: plan.estimated_minutes,
        updated_at_ms: UNDATED,
    }
}
