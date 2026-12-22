use std::collections::{BTreeMap, HashMap};

use sha2::{Digest, Sha256};
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::repository_insights::AgentToolRunStats;
use store::{AgentRunTool, RecordId, RepositoryRecord, SpaceHash, SqlStore};
use team_docs::{
    DocumentIdentity, SpaceId, StateOutcome, TeamDocumentKind, WEEK_MS, WeeklyRepository,
    WeeklyTotal, WeeklyTotalsDocument, week_start_ms,
};

use crate::agent_stats::tally;
use crate::multiplan::now_ms;
use crate::operational_settings::app_settings;
use crate::space_programmes::{linked_roots, provider_kind, repository_root, state};
use crate::space_replica::{OpenSpace, document_identity};

const STATED_WEEKS: i64 = 4;
const UNREAD_TOTALS: &str = "the weekly totals of a repository could not be read for its space";

type TotalsByRoot = BTreeMap<String, Vec<WeeklyTotal>>;
type Weeks = std::ops::Range<i64>;

pub(crate) async fn local_totals(store: &SqlStore, space: SpaceId) -> Result<Option<TotalsByRoot>> {
    if !app_settings(store)?.presence.share_weekly_totals {
        return Ok(None);
    }
    let this_week = week_start_ms(now_ms()?);
    let weeks = this_week - STATED_WEEKS * WEEK_MS..this_week;
    let mut totals = TotalsByRoot::new();
    let roots = linked_roots(store::list_space_links(store)?, space);
    if roots.is_empty() {
        return Ok(Some(totals));
    }
    let mut clones: BTreeMap<String, Vec<RepositoryRecord>> = BTreeMap::new();
    for repository in store.list_repositories().await? {
        match repository_root(&repository, &roots).await {
            Ok(Some(root)) => clones.entry(root).or_default().push(repository),
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "{UNREAD_TOTALS}"),
        }
    }
    for (root, repositories) in clones {
        match weekly_totals(store, repositories, &weeks).await {
            Ok(stated) => {
                totals.insert(root, stated);
            }
            Err(error) => tracing::warn!(%error, "{UNREAD_TOTALS}"),
        }
    }
    Ok(Some(totals))
}

pub(crate) async fn totals_digest(store: &SqlStore, space: SpaceId) -> Result<SpaceHash> {
    let text = serde_json::to_vec(&local_totals(store, space).await?)
        .map_err(|_| team_docs::rejected(TeamDocumentRejection::Encode))?;
    Ok(Sha256::digest(text).into())
}

async fn weekly_totals(
    store: &SqlStore,
    repositories: Vec<RepositoryRecord>,
    weeks: &Weeks,
) -> Result<Vec<WeeklyTotal>> {
    let mut rows: BTreeMap<(i64, Option<WeeklyRepository>), Vec<AgentToolRunStats>> =
        BTreeMap::new();
    for repository in repositories {
        let remote = remote_repository(store, repository.id).await?;
        let repository = repository.canonical_git_dir.as_str().to_owned();
        let deliveries: HashMap<_, _> = store
            .list_agent_run_deliveries(repository.clone())
            .await?
            .into_iter()
            .map(|delivery| (delivery.run_id.clone(), delivery))
            .collect();
        for record in store.agent_run_records(repository).await? {
            let record = record?;
            let week = week_start_ms(record.run.created_at_ms);
            if weeks.contains(&week) {
                let cli = record.input.as_ref().and_then(|input| input.selected_cli());
                let tool = AgentRunTool { cli, provider: None };
                let delivery = deliveries.get(&record.run.run_id.to_hex());
                let rows = rows.entry((week, remote.clone())).or_default();
                tally(rows, tool, &record.run, delivery)?;
            }
        }
    }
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
    Ok(totals.collect())
}

async fn remote_repository(
    store: &SqlStore,
    repository: RecordId,
) -> Result<Option<WeeklyRepository>> {
    let link = store.find_repository_provider_link_by_local_repository(repository).await?;
    let Some(link) = link else {
        return Ok(None);
    };
    let Some(remote) = store.find_provider_repository(link.provider_repository_id).await? else {
        return Ok(None);
    };
    let account = store.find_provider_account(remote.provider_account_id).await?;
    Ok(account.map(|account| WeeklyRepository {
        provider: provider_kind(&account),
        id: remote.remote_repository_id,
    }))
}

pub(crate) fn state_weekly_totals(
    open: &OpenSpace,
    local: Option<TotalsByRoot>,
) -> Result<Vec<String>> {
    let mut held = Vec::new();
    match local {
        Some(totals) => {
            for (root, totals) in totals.into_iter().filter(|(_, totals)| !totals.is_empty()) {
                let identity = DocumentIdentity::weekly_totals(open.space, &root)?;
                held.extend(restate(open, &identity, Some(&totals))?);
            }
        }
        None => {
            for document in store::list_space_documents(&open.store, open.space.as_bytes())? {
                let identity = document_identity(&document)?;
                if identity.kind() == TeamDocumentKind::WeeklyTotals {
                    held.extend(restate(open, &identity, None)?);
                }
            }
        }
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
