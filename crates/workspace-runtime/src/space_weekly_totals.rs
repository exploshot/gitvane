use std::collections::{BTreeMap, BTreeSet, HashMap};

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::repository_insights::AgentToolRunStats;
use store::{
    AgentRunTool, ProviderRepositoryRecord, RepositoryRecord, SpaceHash, SqlStore,
    StoredAgentRunDelivery,
};
use team_docs::{
    DocumentIdentity, SpaceId, StateOutcome, TeamDocumentKind, WEEK_MS, WeeklyRepository,
    WeeklyTotal, WeeklyTotalsDocument, week_start_ms,
};

use crate::agent_deliveries::is_checkout_of;
use crate::agent_stats::tally;
use crate::multiplan::now_ms;
use crate::operational_settings::app_settings;
use crate::space_programmes::{linked_roots, provider_kind, repository_root, state};
use crate::space_replica::{OpenSpace, document_identity};

const STATED_WEEKS: i64 = 4;
const UNREAD_TOTALS: &str = "the weekly totals of a repository could not be read for its space";

type TotalsByRoot = BTreeMap<String, Vec<WeeklyTotal>>;
type RowsOfWeek = BTreeMap<(i64, Option<WeeklyRepository>), Vec<AgentToolRunStats>>;

pub(crate) async fn local_totals(store: &SqlStore, space: SpaceId) -> Result<Option<TotalsByRoot>> {
    if !app_settings(store)?.presence.share_weekly_totals {
        return Ok(None);
    }
    let this_week = week_start_ms(now_ms()?);
    let weeks = this_week - STATED_WEEKS * WEEK_MS..this_week;
    let roots = linked_roots(store::list_space_links(store)?, space);
    if roots.is_empty() {
        return Ok(Some(TotalsByRoot::new()));
    }
    let checkouts = shared_checkouts(store, &roots).await?;
    let mut rows: BTreeMap<String, RowsOfWeek> =
        checkouts.values().map(|checkout| (checkout.root.clone(), RowsOfWeek::new())).collect();
    for record in store.agent_run_records(checkouts.keys().cloned().collect()).await? {
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                tracing::debug!(%error, "{UNREAD_TOTALS}");
                continue;
            }
        };
        let week = week_start_ms(record.run.created_at_ms);
        let Some(checkout) =
            checkouts.get(&record.run.repository_id).filter(|_| weeks.contains(&week))
        else {
            continue;
        };
        let cli = record.input.as_ref().and_then(|input| input.selected_cli());
        let tool = AgentRunTool { cli, ..AgentRunTool::default() };
        let delivery = checkout.deliveries.get(&record.run.run_id.to_hex());
        let rows = rows.entry(checkout.root.clone()).or_default();
        let rows = rows.entry((week, checkout.remote.clone())).or_default();
        if let Err(error) = tally(rows, tool, &record.run, delivery) {
            tracing::debug!(%error, "{UNREAD_TOTALS}");
        }
    }
    Ok(Some(rows.into_iter().map(|(root, rows)| (root, stated_totals(rows))).collect()))
}

struct Checkout {
    root: String,
    remote: Option<WeeklyRepository>,
    deliveries: HashMap<String, StoredAgentRunDelivery>,
}

async fn shared_checkouts(
    store: &SqlStore,
    roots: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Checkout>> {
    let mut shared = Vec::new();
    let mut remotes = Vec::new();
    for repository in store.list_repositories().await? {
        match repository_root(store, &repository, roots).await {
            Ok(Some(root)) => {
                remotes.extend(linked_remote(store, &repository).await?);
                shared.push((repository, root));
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "{UNREAD_TOTALS}"),
        }
    }
    let mut checkouts = BTreeMap::new();
    for (repository, root) in shared {
        let remote = match remote_of(store, &repository, &remotes).await {
            Ok(remote) => remote,
            Err(error) => {
                tracing::debug!(%error, "{UNREAD_TOTALS}");
                continue;
            }
        };
        let path = repository.canonical_git_dir.as_str().to_owned();
        let deliveries = store.list_agent_run_deliveries(path.clone()).await?;
        let deliveries =
            deliveries.into_iter().map(|delivery| (delivery.run_id.clone(), delivery)).collect();
        checkouts.insert(path, Checkout { root, remote, deliveries });
    }
    Ok(checkouts)
}

pub(crate) async fn totals_digest(store: &SqlStore, space: SpaceId) -> Result<SpaceHash> {
    let text = serde_json::to_vec(&local_totals(store, space).await?)
        .map_err(|_| team_docs::rejected(TeamDocumentRejection::Encode))?;
    Ok(Sha256::digest(text).into())
}

async fn remote_of(
    store: &SqlStore,
    repository: &RepositoryRecord,
    remotes: &[(ProviderRepositoryRecord, WeeklyRepository)],
) -> Result<Option<WeeklyRepository>> {
    for (remote, named) in remotes {
        if is_checkout_of(store, repository, remote).await? {
            return Ok(Some(named.clone()));
        }
    }
    Ok(None)
}

fn stated_totals(rows: RowsOfWeek) -> Vec<WeeklyTotal> {
    let totals = rows.into_iter().flat_map(|((week, repository), rows)| {
        rows.into_iter().map(move |row| WeeklyTotal {
            week_start_ms: week,
            repository: repository.clone(),
            agent: row.agent,
            runs: row.run_count,
            finished: row.finished_count,
            completed: row.completed_count,
            duration_ms: row.total_duration_ms,
            delivered: row.delivered_count,
            merged: row.merged_count,
            edited: row.edited_count,
            edit_known: row.edit_known_count,
        })
    });
    totals.collect()
}

async fn linked_remote(
    store: &SqlStore,
    repository: &RepositoryRecord,
) -> Result<Option<(ProviderRepositoryRecord, WeeklyRepository)>> {
    let link =
        store.find_repository_provider_link_by_local_repository(repository.id.clone()).await?;
    let Some(link) = link else {
        return Ok(None);
    };
    let Some(remote) = store.find_provider_repository(link.provider_repository_id).await? else {
        return Ok(None);
    };
    let account = store.find_provider_account(remote.provider_account_id.clone()).await?;
    Ok(account.map(|account| {
        let id = remote.remote_repository_id.clone();
        (remote, WeeklyRepository { provider: provider_kind(&account), id })
    }))
}

pub(crate) fn state_weekly_totals(
    open: &OpenSpace,
    local: Option<TotalsByRoot>,
) -> Result<Vec<String>> {
    let linked: BTreeSet<String> = match local {
        Some(_) => {
            linked_roots(store::list_space_links(&open.store)?, open.space).into_values().collect()
        }
        None => BTreeSet::new(),
    };
    let mut held = Vec::new();
    for document in store::list_space_documents(&open.store, open.space.as_bytes())? {
        let Some(identity) = document_identity(&document)? else { continue };
        if identity.kind() == TeamDocumentKind::WeeklyTotals && !linked.contains(identity.root()) {
            held.extend(restate(open, &identity, None)?);
        }
    }
    for (root, totals) in local.into_iter().flatten().filter(|(_, totals)| !totals.is_empty()) {
        let identity = DocumentIdentity::weekly_totals(open.space, &root)?;
        held.extend(restate(open, &identity, Some(&totals))?);
    }
    Ok(held)
}

fn restate(
    open: &OpenSpace,
    identity: &DocumentIdentity,
    totals: Option<&[WeeklyTotal]>,
) -> Result<Option<String>> {
    let stated: Result<StateOutcome> =
        state(open, identity, |document: &WeeklyTotalsDocument, key| {
            document.state(key, totals).map(Some)
        });
    match stated {
        Err(Error::TeamDocument { .. }) => Ok(Some(identity.name())),
        stated => stated.map(|_| None),
    }
}
