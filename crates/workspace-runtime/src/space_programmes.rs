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
use shared_types::provider::ProviderKind;
use store::{
    ForeignOwner, ProviderAccountRecord, RecordId, RepositoryRecord, SpaceHash, SpacePendingReason,
    SqlStore, StoredProviderKind, StoredSpaceDocument, StoredSpaceEntryState, StoredSpaceLink,
};
use team_docs::{
    DeviceId, DeviceKey, DocumentIdentity, KeyVault, MultiplanDocument, PROGRAMME_HISTORY_SHARE,
    PROGRAMME_ROTATION_BYTES, PlanFacts, Programme, ProgrammeDependency, ProgrammeGroup,
    ProgrammeOutline, ProgrammePlan, ProgrammeStatement, ProgrammeStep, ReportedPlan, Schema,
    SpaceId, SpaceIdentity, SpaceKeys, StateOutcome, TeamDocument, TeamDocumentKind,
};
use url::Url;

use crate::blocking::run_blocking;
use crate::multiplan::analyse_multiplan;
use crate::multiplan_imports::refresh_provider_facts;
use crate::repository_scope::repository_identity_from_directory;
use crate::space_replica::{OpenSpace, document_identity};
use crate::team_identity::{RepositoryMark, local_device, recognise};

const OPERATION: &str = "space_programmes";
const SHARED_PROGRAMME_PREFIX: &str = "shared:";
const REPOSITORY_SEPARATOR: char = '/';
const BRANCH_SEPARATOR: char = ':';
const SHARED_REVISION: i64 = 1;
const UNDATED: i64 = 0;
const MAX_FIRST_GENERATION: u32 = 1_000;
const UNREAD_PROGRAMME: &str = "a programme could not be read for its space";
const UNREAD_REPOSITORY: &str = "a repository of a shared programme is not available";

struct LocalProgramme {
    id: String,
    roots: BTreeSet<String>,
    statement: ProgrammeStatement,
    unavailable: Option<String>,
}

#[derive(Default)]
pub(crate) struct LocalProgrammes {
    stated: Vec<LocalProgramme>,
    unread: BTreeMap<String, String>,
}

#[derive(Default)]
pub(crate) struct StatedProgrammes {
    pub(crate) held: Vec<String>,
    pub(crate) facts_wait: bool,
    pub(crate) unread: BTreeSet<String>,
    pub(crate) oversized: BTreeSet<String>,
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
    pub cut: bool,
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
            if !merged.multiplan.repository_ids.contains(&pr.repository_id) {
                merged.multiplan.repository_ids.push(pr.repository_id.clone());
            }
            merged.prs.push(pr.clone());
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

    fn join(&mut self, other: Self) {
        for author in other.authors {
            if self.authors.iter().all(|held| held.device_id != author.device_id) {
                self.authors.push(author);
            }
        }
        let held = &mut self.snapshot;
        for group in other.snapshot.groups {
            if held.groups.iter().all(|known| known.id != group.id) {
                held.groups.push(group);
            }
        }
        for repository in other.snapshot.multiplan.repository_ids {
            if !held.multiplan.repository_ids.contains(&repository) {
                held.multiplan.repository_ids.push(repository);
            }
        }
        let missing = |pr: &MultiplanPr| !self.plans.contains_key(&pr.id);
        held.prs.extend(other.snapshot.prs.into_iter().filter(missing));
        held.dependencies.extend(other.snapshot.dependencies);
        for (id, report) in other.plans {
            self.plans.entry(id).or_insert(report);
        }
        self.cut |= other.cut;
    }
}

type SpaceLinks = Vec<(String, StoredSpaceLink)>;

pub(crate) fn linked_roots(links: SpaceLinks, space: SpaceId) -> BTreeMap<String, String> {
    links
        .into_iter()
        .filter(|(_, link)| link.space == *space.as_bytes())
        .map(|(repository, link)| (repository, link.root))
        .collect()
}

pub(crate) async fn local_programmes(
    store: &SqlStore,
    space: SpaceId,
    reported_at_ms: i64,
) -> Result<LocalProgrammes> {
    let roots = linked_roots(store::list_programme_links(store)?, space);
    let mut programmes = LocalProgrammes::default();
    if roots.is_empty() {
        return Ok(programmes);
    }
    for multiplan in store::list_multiplans(store)? {
        match stated_programme(store, &multiplan.id, &roots, reported_at_ms).await {
            Ok(stated) => programmes.stated.extend(stated),
            Err(error) => {
                tracing::warn!(programme = %multiplan.id, %error, "{UNREAD_PROGRAMME}");
                programmes.unread.insert(multiplan.id, error.to_string());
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
    repository_root(store, &record, roots).await
}

pub(crate) async fn repository_root(
    store: &SqlStore,
    record: &RepositoryRecord,
    roots: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let directory = PathBuf::from(record.canonical_git_dir.as_str());
    let known = roots.clone();
    let mark = run_blocking(OPERATION, move || {
        if git_engine::git_directory_unavailable_reason(&directory).is_some() {
            return Err(Error::RepositoryPathUnavailable { path: directory });
        }
        if !known.contains_key(repository_identity_from_directory(&directory)?.as_str()) {
            return Ok(None);
        }
        RepositoryMark::of(&directory).map(Some)
    })
    .await?;
    let Some(mark) = mark else {
        return Ok(None);
    };
    let repository = recognise(store, mark)?;
    if store::get_space_link(store, &repository)?.is_none() {
        return Ok(None);
    }
    Ok(roots.get(&repository).cloned())
}

struct LinkedRepositories {
    roots: BTreeMap<String, String>,
    unavailable: Option<Error>,
}

async fn linked_repositories(
    store: &SqlStore,
    snapshot: &MultiplanSnapshot,
    roots: &BTreeMap<String, String>,
) -> Result<LinkedRepositories> {
    let repositories: BTreeSet<&String> = snapshot.prs.iter().map(|pr| &pr.repository_id).collect();
    let mut linked = LinkedRepositories { roots: BTreeMap::new(), unavailable: None };
    for repository in repositories {
        match linked_root(store, repository, roots).await {
            Err(error) if error.is_repository_unavailable() => linked.unavailable = Some(error),
            root => {
                linked.roots.extend(root?.map(|root| (repository.clone(), root)));
            }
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
    let LinkedRepositories { roots: linked, unavailable } =
        linked_repositories(store, &snapshot, roots).await?;
    let mut shared: BTreeMap<&str, (String, &MultiplanPr)> = BTreeMap::new();
    let mut plans = Vec::new();
    for pr in &snapshot.prs {
        if let Some(root) = linked.get(&pr.repository_id) {
            let id = plan_id(root, &pr.source);
            plans.push(stated_plan(&id, pr, provider_view(store, pr).await?));
            shared.insert(&pr.id, (id, pr));
        }
    }
    if shared.is_empty() {
        return unavailable.map_or(Ok(None), Err);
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
        plans,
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
    let unavailable = unavailable.map(|error| error.to_string());
    Ok(Some(LocalProgramme { id: id.to_owned(), roots, statement, unavailable }))
}

fn plan_root(plan: &str) -> Option<&str> {
    plan.split_once([REPOSITORY_SEPARATOR, BRANCH_SEPARATOR]).map(|(root, _)| root)
}

fn plan_id(root: &str, source: &MultiplanPrSource) -> String {
    match source {
        MultiplanPrSource::Provider { identity } => {
            let (repository, request) =
                (&identity.repository_remote_id, &identity.remote_pull_request_id);
            format!("{root}{REPOSITORY_SEPARATOR}{repository}{REPOSITORY_SEPARATOR}{request}")
        }
        MultiplanPrSource::Local { branch_ref } => format!("{root}{BRANCH_SEPARATOR}{branch_ref}"),
    }
}

async fn provider_view(store: &SqlStore, pr: &MultiplanPr) -> Result<(String, Option<String>)> {
    let unknown = (pr.repository.name.clone(), None);
    let MultiplanPrSource::Provider { identity } = &pr.source else {
        return Ok(unknown);
    };
    let account_id = RecordId::parse(&identity.provider_account_id)?;
    let remote = identity.repository_remote_id.clone();
    let Some(repository) =
        store.find_provider_repository_by_remote_id(account_id.clone(), remote).await?
    else {
        return Ok(unknown);
    };
    let request = identity.remote_pull_request_id.clone();
    let record = store
        .find_pull_request_by_provider_repository_and_remote_id(repository.id, request)
        .await?;
    let url = match (store.find_provider_account(account_id).await?, record) {
        (Some(account), Some(record)) => {
            Some(change_request_url(&account, &repository.full_path, record.number)?)
        }
        _ => None,
    };
    Ok((repository.full_path, url))
}

pub(crate) const fn provider_kind(account: &ProviderAccountRecord) -> ProviderKind {
    match account.provider_kind {
        StoredProviderKind::GitHub => ProviderKind::GitHub,
        StoredProviderKind::GitLab => ProviderKind::GitLab,
        StoredProviderKind::Forgejo => ProviderKind::Forgejo,
    }
}

fn change_request_url(
    account: &ProviderAccountRecord,
    full_path: &str,
    number: i32,
) -> Result<String> {
    let kind = provider_kind(account);
    let unreadable = || team_docs::rejected(TeamDocumentRejection::Encode);
    let mut url = Url::parse(&account.origin).map_err(|_| unreadable())?;
    url.path_segments_mut()
        .map_err(|()| unreadable())?
        .pop_if_empty()
        .extend(full_path.split(REPOSITORY_SEPARATOR))
        .extend(kind.change_request_path())
        .push(&number.to_string());
    Ok(url.into())
}

fn stated_plan(
    id: &str,
    pr: &MultiplanPr,
    (repository, url): (String, Option<String>),
) -> ProgrammePlan {
    ProgrammePlan {
        id: id.to_owned(),
        key: pr.key.clone(),
        title: pr.title.clone(),
        repository,
        group: pr.group_id.clone(),
        steps: pr
            .steps
            .iter()
            .map(|step| ProgrammeStep { label: step.label.clone(), done: step.done })
            .collect(),
        size: pr.size,
        estimated_minutes: pr.estimated_minutes,
        url,
    }
}

pub(crate) struct Lineage {
    id: String,
    generation: u32,
    pub(crate) current: DocumentIdentity,
    pub(crate) earlier: Vec<DocumentIdentity>,
}

impl Lineage {
    fn programmes(
        self,
        store: &SqlStore,
        members: &BTreeMap<String, String>,
    ) -> Result<Vec<(String, Programme)>> {
        let mut expected: BTreeSet<String> = members.keys().cloned().collect();
        let mut programmes = Vec::new();
        for document in std::iter::once(self.current).chain(self.earlier) {
            let name = document.name();
            let stored = stored_programme(store, &name)?;
            programmes.extend(stored.programme(&expected)?.map(|programme| (name, programme)));
            let present = stored.present()?;
            expected.retain(|member| !present.contains(member));
            if expected.is_empty() {
                break;
            }
        }
        Ok(programmes)
    }
}

pub(crate) struct RetiredGeneration {
    pub(crate) name: String,
    pub(crate) links_later: bool,
}

impl OpenSpace {
    pub(crate) fn members(&self) -> BTreeMap<String, String> {
        let devices = self.keys.status().devices;
        devices.into_iter().map(|device| (device.device_id, device.label)).collect()
    }

    pub(crate) fn lineages(&self) -> Result<Vec<Lineage>> {
        let (mut handed_over, mut waiting) = (BTreeSet::<String>::new(), BTreeSet::<String>::new());
        for (_, row) in self.rows()? {
            if self.keys.was_admin(DeviceId::from_bytes(row.author)) {
                match row.state {
                    StoredSpaceEntryState::Merged => handed_over.extend(row.document),
                    StoredSpaceEntryState::Pending(SpacePendingReason::Gap) => {
                        waiting.extend(row.document);
                    }
                    _ => {}
                }
            }
        }
        let mut generations: BTreeMap<_, BTreeMap<u32, DocumentIdentity>> = BTreeMap::new();
        for document in store::list_space_documents(&self.store, self.space.as_bytes())? {
            let identity = document_identity(&document)?;
            if let Some((id, generation)) = identity.programme_in(self.space) {
                let lineage = generations.entry((document.root, id.to_owned())).or_default();
                lineage.insert(generation, identity);
            }
        }
        let lineages = generations.into_iter().filter_map(|((_, id), mut earlier)| {
            let mut reached: Option<u32> = None;
            let mut generation = 0;
            for (&held, document) in earlier.range(1..) {
                let name = document.name();
                let follows = reached.map_or(held <= MAX_FIRST_GENERATION, |last| held - 1 == last);
                if follows && handed_over.contains(&name) {
                    reached = Some(held);
                    generation = held;
                } else if follows && held >= MAX_FIRST_GENERATION && waiting.contains(&name) {
                    reached = Some(held);
                } else if self.opened_programmes.contains(&name) {
                    generation = held;
                }
            }
            let current = earlier.split_off(&generation).remove(&generation)?;
            Some(Lineage {
                id,
                generation,
                current,
                earlier: earlier.into_values().rev().collect(),
            })
        });
        Ok(lineages.collect())
    }

    pub(crate) fn keep_opened_programmes(&mut self) -> Result<()> {
        let lineages = self.lineages()?;
        let opened = lineages.iter().filter(|lineage| lineage.generation > 0);
        self.opened_programmes.extend(opened.map(|lineage| lineage.current.name()));
        Ok(())
    }

    fn settled_generations<'a>(&self, lineage: &'a Lineage) -> Result<Vec<&'a DocumentIdentity>> {
        let mut settled = Vec::new();
        if lineage.earlier.is_empty() {
            return Ok(settled);
        }
        let arrived = stored_programme(&self.store, &lineage.current.name())?.present()?;
        let members = self.members();
        for document in lineage.earlier.iter().rev() {
            let authors = stored_programme(&self.store, &document.name())?.present()?;
            if authors
                .iter()
                .any(|author| members.contains_key(author) && !arrived.contains(author))
            {
                break;
            }
            settled.push(document);
        }
        Ok(settled)
    }

    pub(crate) fn retired_programmes(
        &self,
        logged: &BTreeSet<&str>,
    ) -> Result<Vec<(String, Vec<RetiredGeneration>)>> {
        let mut retired = Vec::new();
        for lineage in self.lineages()? {
            if !lineage.earlier.iter().any(|earlier| logged.contains(earlier.name().as_str())) {
                continue;
            }
            let settled = self.settled_generations(&lineage)?.into_iter().map(|document| {
                let generation =
                    document.programme_in(self.space).map(|(_, generation)| generation);
                let links_later = generation >= Some(MAX_FIRST_GENERATION);
                RetiredGeneration { name: document.name(), links_later }
            });
            retired.push((lineage.current.name(), settled.collect()));
        }
        Ok(retired)
    }

    pub(crate) fn superseded_programmes(&self) -> Result<BTreeSet<String>> {
        let mut live = BTreeSet::new();
        for lineage in self.lineages()? {
            let settled = self.settled_generations(&lineage)?;
            let held = lineage.earlier.iter().chain([&lineage.current]);
            let unsettled = held.filter(|document| !settled.contains(document));
            live.extend(unsettled.map(DocumentIdentity::name));
        }
        Ok(store::list_space_documents(&self.store, self.space.as_bytes())?
            .into_iter()
            .map(|document| document.name)
            .filter(|name| {
                TeamDocumentKind::for_document(name) == Some(TeamDocumentKind::Multiplan)
                    && !live.contains(name)
            })
            .collect())
    }

    fn hand_over(&mut self, lineage: &mut Lineage) -> Result<Option<String>> {
        let name = lineage.current.name();
        let stored: usize =
            store::list_team_changes(&self.store, &name)?.iter().map(Vec::len).sum();
        if stored <= PROGRAMME_ROTATION_BYTES || self.owner(&lineage.current)?.is_none() {
            return Ok(None);
        }
        let members = self.members().into_keys().collect();
        let document = stored_programme(&self.store, &name)?;
        let stated = document.stated_bytes(&members)?;
        if stated >= MAX_TEAM_DOCUMENT_BYTES / PROGRAMME_HISTORY_SHARE {
            return Ok(document.programme(&members)?.map(|programme| programme.outline.title));
        }
        if self.is_admin()
            && stated < stored / PROGRAMME_HISTORY_SHARE
            && let Some(next) = lineage.current.next_generation(self.space)
        {
            self.opened_programmes.insert(next.name());
            lineage.earlier.insert(0, std::mem::replace(&mut lineage.current, next));
            lineage.generation += 1;
        }
        Ok(None)
    }
}

pub(crate) fn state_programmes(
    open: &mut OpenSpace,
    local: LocalProgrammes,
) -> Result<StatedProgrammes> {
    let mut lineages = open.lineages()?;
    let mut outcome = StatedProgrammes::default();
    for lineage in &mut lineages {
        outcome.oversized.extend(open.hand_over(lineage)?);
    }
    let mut settled = BTreeSet::new();
    for (id, error) in local.unread {
        if lineages.iter().any(|lineage| lineage.id == id) {
            outcome.unread.insert(error);
        }
        settled.insert(id);
    }
    for LocalProgramme { id, roots, statement, unavailable } in local.stated {
        let known = lineages.iter().find(|lineage| {
            lineage.id == id && (unavailable.is_some() || roots.contains(lineage.current.root()))
        });
        let (identity, arrives) = match (known, roots.first()) {
            (Some(lineage), _) => (lineage.current.clone(), lineage.generation > 0),
            (None, Some(root)) => (DocumentIdentity::programme(open.space, root, &id)?, false),
            (None, None) => continue,
        };
        let kept = unavailable.is_some();
        outcome.unread.extend(unavailable);
        let stated = state(open, &identity, |document: &MultiplanDocument, key| match kept {
            true if arrives && !document.present()?.contains(&key.device_id().to_hex()) => Ok(None),
            true => arrived(document, key, arrives, document.state_readable(key, &statement)?),
            false => arrived(document, key, arrives, document.state(key, Some(&statement))?),
        });
        match stated {
            Err(Error::TeamDocument { .. }) => outcome.held.push(identity.name()),
            stated => outcome.facts_wait |= stated? == StateOutcome::FactsWait,
        }
        settled.insert(id);
    }
    for lineage in lineages.iter().filter(|lineage| !settled.contains(&lineage.id)) {
        state(open, &lineage.current, |document: &MultiplanDocument, key| {
            arrived(document, key, lineage.generation > 0, document.state(key, None)?)
        })?;
    }
    Ok(outcome)
}

fn arrived(
    document: &MultiplanDocument,
    key: &DeviceKey,
    arrives: bool,
    outcome: StateOutcome,
) -> Result<Option<StateOutcome>> {
    Ok(Some(if arrives && document.arrive(key)? { StateOutcome::Stated } else { outcome }))
}

pub(crate) fn state<S: Schema>(
    open: &OpenSpace,
    identity: &DocumentIdentity,
    restate: impl FnOnce(&TeamDocument<S>, &DeviceKey) -> Result<Option<StateOutcome>>,
) -> Result<StateOutcome> {
    let Some(owner) = open.owner(identity)? else {
        return Ok(StateOutcome::Unchanged);
    };
    let name = identity.name();
    let document = stored_document::<S>(&open.store, &name)?;
    let Some(outcome) = restate(&document, open.identity.signing())? else {
        return Ok(StateOutcome::Unchanged);
    };
    if !store::claim_team_document(&open.store, &name, &owner, ForeignOwner::Keep)? {
        return Ok(StateOutcome::Unchanged);
    }
    let registered = StoredSpaceDocument {
        name: name.clone(),
        root: identity.root().to_owned(),
        scope: identity.scope().to_owned(),
    };
    store::register_linked_document(&open.store, &owner, &registered)?;
    if outcome != StateOutcome::Stated {
        return Ok(outcome);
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
    })?;
    Ok(outcome)
}

pub(crate) fn stored_programme(store: &SqlStore, name: &str) -> Result<MultiplanDocument> {
    stored_document(store, name)
}

fn stored_document<S: Schema>(store: &SqlStore, name: &str) -> Result<TeamDocument<S>> {
    let document = TeamDocument::<S>::named(name, store::fresh_team_document_peer()?)?;
    for update in store::list_team_changes(store, name)? {
        document.merge(&update)?;
    }
    Ok(document)
}

pub fn is_shared_programme(id: &str) -> bool {
    id.starts_with(SHARED_PROGRAMME_PREFIX)
}

struct ReadProgramme {
    space: SpaceId,
    id: String,
    document: String,
    programme: Programme,
    own: String,
    labels: Arc<BTreeMap<String, String>>,
    held: Option<MultiplanSnapshot>,
    repositories: BTreeMap<String, String>,
}

fn read_programmes(
    store: &Arc<SqlStore>,
    vault: &dyn KeyVault,
    wanted: Option<&str>,
) -> Result<Vec<ReadProgramme>> {
    let mut read = Vec::new();
    for (space, _) in store::list_spaces(store)? {
        let space = SpaceId::from_bytes(space);
        let linked = linked_roots(store::list_space_links(store)?, space);
        let roots: BTreeSet<String> = linked.into_values().collect();
        if !holds_programme(store, space, &roots, wanted)? {
            continue;
        }
        let key = local_device(vault)?;
        let own = key.device_id().to_hex();
        let identity = Arc::new(SpaceIdentity::of_device(&key)?);
        let Some(open) = admitted_space(store, identity, space)? else {
            continue;
        };
        let labels = Arc::new(open.members());
        for lineage in open.lineages()? {
            if !is_asked(space, &roots, &lineage.current, wanted)? {
                continue;
            }
            let held = store::load_multiplan(store, &lineage.id)?;
            let shown = match &held {
                Some(_) => lineage.id.clone(),
                None => shared_id(&channel_name(space, lineage.current.root(), &lineage.id)?),
            };
            for (document, programme) in lineage.programmes(store, &labels)? {
                if held.is_some() && programme.authors.iter().all(|author| *author == own) {
                    continue;
                }
                read.push(ReadProgramme {
                    space,
                    id: shown.clone(),
                    document,
                    programme,
                    own: own.clone(),
                    labels: Arc::clone(&labels),
                    held: held.clone(),
                    repositories: BTreeMap::new(),
                });
            }
        }
    }
    Ok(read)
}

fn is_asked(
    space: SpaceId,
    roots: &BTreeSet<String>,
    document: &DocumentIdentity,
    wanted: Option<&str>,
) -> Result<bool> {
    let Some((id, _)) = document.programme_in(space) else {
        return Ok(false);
    };
    if !roots.contains(document.root()) {
        return Ok(false);
    }
    let Some(wanted) = wanted else {
        return Ok(true);
    };
    Ok(wanted == id || wanted == shared_id(&channel_name(space, document.root(), id)?))
}

fn holds_programme(
    store: &SqlStore,
    space: SpaceId,
    roots: &BTreeSet<String>,
    wanted: Option<&str>,
) -> Result<bool> {
    for document in store::list_space_documents(store, space.as_bytes())? {
        if is_asked(space, roots, &document_identity(&document)?, wanted)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) struct ProgrammeChannel {
    pub(crate) keys: Arc<SpaceKeys>,
    pub(crate) document: String,
    pub(crate) plans: BTreeMap<String, String>,
    roots: BTreeMap<String, String>,
}

pub(crate) async fn programme_channels(
    store: &Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    shown: String,
) -> Result<Vec<ProgrammeChannel>> {
    let reading = Arc::clone(store);
    let (mut channels, held) = run_blocking(OPERATION, move || {
        let shared = is_shared_programme(&shown);
        let held = if shared { None } else { store::load_multiplan(&reading, &shown)? };
        Ok((read_channels(&reading, &identity, &shown)?, held))
    })
    .await?;
    let Some(held) = held else {
        return Ok(channels);
    };
    for channel in &mut channels {
        let linked = linked_repositories(store, &held, &channel.roots).await?.roots;
        for pr in &held.prs {
            if let Some(root) = linked.get(&pr.repository_id) {
                let plan = plan_id(root, &pr.source);
                channel.plans.remove(&plan);
                channel.plans.insert(pr.id.clone(), plan);
            }
        }
    }
    Ok(channels)
}

fn shown_links(store: &SqlStore, shown: &str) -> Result<SpaceLinks> {
    if is_shared_programme(shown) {
        store::list_space_links(store)
    } else {
        store::list_programme_links(store)
    }
}

pub(crate) fn is_in_a_space(store: &SqlStore, shown: &str) -> Result<bool> {
    let links = shown_links(store, shown)?;
    for (space, _) in store::list_spaces(store)? {
        let space = SpaceId::from_bytes(space);
        let roots = linked_roots(links.clone(), space).into_values().collect();
        if holds_programme(store, space, &roots, Some(shown))? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_channels(
    store: &Arc<SqlStore>,
    identity: &Arc<SpaceIdentity>,
    shown: &str,
) -> Result<Vec<ProgrammeChannel>> {
    let links = shown_links(store, shown)?;
    let mut channels = Vec::new();
    for (space, _) in store::list_spaces(store)? {
        let space = SpaceId::from_bytes(space);
        let roots = linked_roots(links.clone(), space);
        let shared_roots = roots.values().cloned().collect();
        if !holds_programme(store, space, &shared_roots, Some(shown))? {
            continue;
        }
        let Some(open) = admitted_space(store, Arc::clone(identity), space)? else {
            continue;
        };
        let (members, lineages) = (open.members(), open.lineages()?);
        let keys = Arc::new(open.keys);
        for lineage in lineages {
            if !is_asked(space, &shared_roots, &lineage.current, Some(shown))? {
                continue;
            }
            let document = channel_name(space, lineage.current.root(), &lineage.id)?;
            let generations = lineage.programmes(store, &members)?;
            let plans = generations.into_iter().flat_map(|(_, programme)| programme.plans);
            channels.push(ProgrammeChannel {
                keys: Arc::clone(&keys),
                document,
                plans: plans.map(|held| (held.plan.id.clone(), held.plan.id)).collect(),
                roots: roots.clone(),
            });
        }
    }
    Ok(channels)
}

fn channel_name(space: SpaceId, root: &str, id: &str) -> Result<String> {
    Ok(DocumentIdentity::programme(space, root, id)?.name())
}

fn shared_id(channel: &str) -> String {
    format!("{SHARED_PROGRAMME_PREFIX}{channel}")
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
    let found = select_programmes(store, vault, Some(id.to_owned())).await?;
    Ok(found.into_iter().reduce(|mut first, next| {
        first.join(next);
        first
    }))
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
    let mut shared: Vec<SharedProgramme> = Vec::new();
    for mut programme in read {
        if let Some(held) = programme.held.take() {
            let roots = linked_roots(store::list_space_links(&store)?, programme.space);
            let linked = linked_repositories(&store, &held, &roots).await?;
            if let Some(error) = &linked.unavailable {
                tracing::warn!(programme = %programme.id, %error, "{UNREAD_REPOSITORY}");
            }
            keep_foreign_plans(&mut programme, &held, &linked.roots);
            programme.repositories =
                linked.roots.into_iter().map(|(repository, root)| (root, repository)).collect();
        }
        let programme = shared_programme(programme);
        match shared.iter_mut().find(|known| known.id() == programme.id()) {
            Some(known) => known.join(programme),
            None => shared.push(programme),
        }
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

fn admitted_space(
    store: &Arc<SqlStore>,
    identity: Arc<SpaceIdentity>,
    space: SpaceId,
) -> Result<Option<OpenSpace>> {
    match OpenSpace::load(Arc::clone(store), identity, space) {
        Err(Error::RelaySpace { reason: RelaySpaceError::NotAdmitted }) => Ok(None),
        open => open.map(Some),
    }
}

fn shared_programme(read: ReadProgramme) -> SharedProgramme {
    let ReadProgramme { id, document, programme, labels, repositories, .. } = read;
    let cut = programme.cut;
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
    let mut snapshot = reported_snapshot(id, &document, programme);
    for pr in &mut snapshot.prs {
        if let Some(repository) = plan_root(&pr.id).and_then(|root| repositories.get(root)) {
            pr.repository_id = repository.clone();
        }
    }
    SharedProgramme { snapshot, authors, plans, cut }
}

fn reported_snapshot(id: String, document: &str, programme: Programme) -> MultiplanSnapshot {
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
                id: format!("{document}:{index}"),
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
