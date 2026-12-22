use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanPr, MultiplanPrSource, MultiplanSelector, MultiplanSelectorMatch,
    MultiplanSnapshot, ProviderPrIdentity,
};
use store::{ProviderRepositoryRecord, PullRequestRecord, SqlStore};

use crate::multiplan::{analyse_multiplan, rejected};
use crate::multiplan_actions::commit_observing_heads;
use crate::multiplan_imports::{
    OpenPullRequestScan, included, open_provider_pull_requests, provider_identity,
    refresh_provider_facts,
};
use crate::multiplan_questions::{
    MAX_OPTION_BYTES, MAX_PROPOSAL_CANDIDATES, add_selector_proposal, answered_selector_choice,
    text_valid, withdraw_selector_proposals,
};

const PATTERN_WILDCARD: char = '*';

struct Candidate {
    key: String,
    label: String,
    identity: ProviderPrIdentity,
}

fn pattern_matches(pattern: &str, head_ref: &str) -> bool {
    match pattern.strip_suffix(PATTERN_WILDCARD) {
        Some(prefix) => head_ref.starts_with(prefix),
        None => head_ref == pattern,
    }
}

fn selector_matches(
    selector: &MultiplanSelector,
    repository: &ProviderRepositoryRecord,
    record: &PullRequestRecord,
) -> bool {
    if selector.repository != repository.full_path {
        return false;
    }
    match &selector.matcher {
        MultiplanSelectorMatch::HeadRef { pattern } => {
            record.facts.head_ref_name.as_deref().is_some_and(|head_ref| {
                text_valid(head_ref, MAX_OPTION_BYTES) && pattern_matches(pattern, head_ref)
            })
        }
        MultiplanSelectorMatch::TitleToken { token } => {
            text_valid(&record.title, MAX_OPTION_BYTES)
                && record.title.to_lowercase().contains(&token.to_lowercase())
        }
    }
}

fn candidate(repository: &ProviderRepositoryRecord, record: &PullRequestRecord) -> Candidate {
    Candidate {
        key: format!(
            "{}/{}#{}",
            repository.provider_account_id.as_str(),
            repository.full_path,
            record.number
        ),
        label: format!("{}#{}", repository.full_path, record.number),
        identity: provider_identity(repository, record),
    }
}

fn has_selectors(pr: &MultiplanPr) -> bool {
    matches!(pr.source, MultiplanPrSource::Local { .. }) && !selectors(pr).is_empty()
}

fn selectors(pr: &MultiplanPr) -> Vec<&MultiplanSelector> {
    pr.steps.iter().filter_map(|step| step.selector.as_ref()).collect()
}

fn matching_candidates(
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
    open: &[(ProviderRepositoryRecord, PullRequestRecord)],
) -> Vec<Candidate> {
    let selectors = selectors(pr);
    let mut found: BTreeMap<(String, String, String), Candidate> = BTreeMap::new();
    let mut attached = BTreeSet::new();
    for (repository, record) in open {
        let matched =
            selectors.iter().any(|selector| selector_matches(selector, repository, record));
        let entry = candidate(repository, record);
        if !matched || !text_valid(&entry.key, MAX_OPTION_BYTES) {
            continue;
        }
        let pull_request = (
            entry.label.clone(),
            entry.identity.repository_remote_id.clone(),
            entry.identity.remote_pull_request_id.clone(),
        );
        if included(snapshot, &entry.identity) {
            attached.insert(pull_request);
        } else if found.get(&pull_request).is_none_or(|kept| entry.key < kept.key) {
            found.insert(pull_request, entry);
        }
    }
    found.retain(|pull_request, _| !attached.contains(pull_request));
    let mut candidates: Vec<Candidate> = found.into_values().collect();
    let labels: Vec<String> = candidates.iter().map(|entry| entry.label.clone()).collect();
    for entry in &mut candidates {
        if labels.iter().filter(|label| **label == entry.label).count() > 1 {
            entry.label = format!("{} ({})", entry.label, entry.identity.provider_account_id);
        }
    }
    candidates
}

pub(crate) fn attach(
    snapshot: &mut MultiplanSnapshot,
    pr_index: usize,
    identity: ProviderPrIdentity,
) {
    let pr_id = snapshot.prs[pr_index].id.clone();
    snapshot.prs[pr_index].source = MultiplanPrSource::Provider { identity };
    withdraw_selector_proposals(snapshot, &pr_id);
}

async fn apply_selectors(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    scan: &OpenPullRequestScan,
) -> Result<()> {
    for index in 0..snapshot.prs.len() {
        let pr = &snapshot.prs[index];
        if !has_selectors(pr)
            || selectors(pr).iter().any(|selector| scan.unusable.contains(&selector.repository))
        {
            continue;
        }
        let pr_id = pr.id.clone();
        if store.is_multiplan_pr_building(snapshot.multiplan.id.clone(), pr_id.clone()).await? {
            continue;
        }
        let candidates = matching_candidates(snapshot, pr, &scan.open);
        if candidates.len() > MAX_PROPOSAL_CANDIDATES {
            return Err(rejected(MultiplanRejection::SelectorTooBroad));
        }
        let keys: Vec<String> = candidates.iter().map(|entry| entry.key.clone()).collect();
        let labels: Vec<String> = candidates.iter().map(|entry| entry.label.clone()).collect();
        match candidates.len() {
            0 => withdraw_selector_proposals(snapshot, &pr_id),
            1 => {
                let [only] = <[Candidate; 1]>::try_from(candidates)
                    .map_err(|_| rejected(MultiplanRejection::InvalidState))?;
                attach(snapshot, index, only.identity);
            }
            _ => {
                let chosen = answered_selector_choice(snapshot, &pr_id, &keys)?;
                match chosen.and_then(|position| candidates.into_iter().nth(position)) {
                    Some(entry) => attach(snapshot, index, entry.identity),
                    None => add_selector_proposal(snapshot, &pr_id, &keys, &labels)?,
                }
            }
        }
    }
    Ok(())
}

pub async fn refresh(
    store: &SqlStore,
    multiplan_id: &str,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let stored = store::load_multiplan(store, multiplan_id)?
        .ok_or_else(|| rejected(MultiplanRejection::NotFound))?;
    let mut snapshot = stored.clone();
    if snapshot.prs.iter().any(has_selectors) {
        let scan = open_provider_pull_requests(store, &snapshot).await?;
        apply_selectors(store, &mut snapshot, &scan).await?;
    }
    let recorded_heads = store::load_multiplan_pr_heads(store, multiplan_id)?;
    let observed = refresh_provider_facts(store, &mut snapshot, &recorded_heads).await?;
    store::refresh_multiplan_content_hashes(&mut snapshot)?;
    if observed.changed || snapshot.multiplan.content_hash != stored.multiplan.content_hash {
        return commit_observing_heads(
            store,
            snapshot,
            stored.multiplan.revision,
            now_ms,
            observed.heads,
            None,
        );
    }
    if observed.differ_from(&recorded_heads) {
        store::record_multiplan_pr_heads(
            store,
            multiplan_id,
            stored.multiplan.revision,
            observed.heads,
        )?;
    }
    analyse_multiplan(&snapshot, None)
}
