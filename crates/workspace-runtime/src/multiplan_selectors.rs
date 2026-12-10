use std::collections::BTreeMap;

use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanPr, MultiplanPrSource, MultiplanSelector, MultiplanSelectorMatch,
    MultiplanSnapshot, ProviderPrIdentity,
};
use store::{ProviderRepositoryRecord, PullRequestRecord, SqlStore};

use crate::multiplan::analyse_multiplan;
use crate::multiplan_actions::commit;
use crate::multiplan_imports::{included, open_provider_pull_requests, refresh_provider_facts};
use crate::multiplan_questions::{
    add_selector_proposal, answered_selector_choice, withdraw_selector_proposals,
};

const MAX_UNTRUSTED_TEXT_BYTES: usize = 1_024;
const PATTERN_WILDCARD: char = '*';

struct Candidate {
    key: String,
    identity: ProviderPrIdentity,
}

fn refused(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

fn untrusted_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_UNTRUSTED_TEXT_BYTES
        && !value.chars().any(char::is_control)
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
                untrusted_text(head_ref) && pattern_matches(pattern, head_ref)
            })
        }
        MultiplanSelectorMatch::TitleToken { token } => {
            untrusted_text(&record.title)
                && record.title.to_lowercase().contains(&token.to_lowercase())
        }
    }
}

fn candidate(repository: &ProviderRepositoryRecord, record: &PullRequestRecord) -> Candidate {
    Candidate {
        key: format!("{}#{}", repository.full_path, record.number),
        identity: ProviderPrIdentity {
            provider_account_id: repository.provider_account_id.as_str().to_owned(),
            repository_remote_id: repository.remote_repository_id.clone(),
            remote_pull_request_id: record.remote_pull_request_id.clone(),
        },
    }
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
    let mut found = BTreeMap::new();
    for (repository, record) in open {
        let matched =
            selectors.iter().any(|selector| selector_matches(selector, repository, record));
        let entry = candidate(repository, record);
        if matched && !included(snapshot, &entry.identity) {
            found.insert(entry.key.clone(), entry);
        }
    }
    found.into_values().collect()
}

fn attach(snapshot: &mut MultiplanSnapshot, pr_index: usize, identity: ProviderPrIdentity) {
    let pr_id = snapshot.prs[pr_index].id.clone();
    snapshot.prs[pr_index].source = MultiplanPrSource::Provider { identity };
    withdraw_selector_proposals(snapshot, &pr_id);
}

fn apply_selectors(
    snapshot: &mut MultiplanSnapshot,
    open: &[(ProviderRepositoryRecord, PullRequestRecord)],
) -> Result<()> {
    for index in 0..snapshot.prs.len() {
        let pr = &snapshot.prs[index];
        if !matches!(pr.source, MultiplanPrSource::Local { .. }) || selectors(pr).is_empty() {
            continue;
        }
        let pr_id = pr.id.clone();
        let candidates = matching_candidates(snapshot, pr, open);
        let keys: Vec<String> = candidates.iter().map(|entry| entry.key.clone()).collect();
        match candidates.len() {
            0 => {}
            1 => {
                let [only] = <[Candidate; 1]>::try_from(candidates)
                    .map_err(|_| refused(MultiplanRejection::InvalidState))?;
                attach(snapshot, index, only.identity);
            }
            _ => {
                let chosen = answered_selector_choice(snapshot, &pr_id, &keys)?.map(str::to_owned);
                match chosen
                    .and_then(|label| candidates.into_iter().find(|entry| entry.key == label))
                {
                    Some(entry) => attach(snapshot, index, entry.identity),
                    None => add_selector_proposal(snapshot, &pr_id, &keys)?,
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
        .ok_or_else(|| refused(MultiplanRejection::NotFound))?;
    let mut snapshot = stored.clone();
    let has_selector = snapshot.prs.iter().any(|pr| {
        matches!(pr.source, MultiplanPrSource::Local { .. }) && !selectors(pr).is_empty()
    });
    if has_selector {
        let open = open_provider_pull_requests(store).await?;
        apply_selectors(&mut snapshot, &open)?;
    }
    refresh_provider_facts(store, &mut snapshot).await?;
    store::refresh_multiplan_content_hashes(&mut snapshot)?;
    if snapshot.multiplan.content_hash == stored.multiplan.content_hash {
        return analyse_multiplan(&snapshot, None);
    }
    commit(store, snapshot, stored.multiplan.revision, now_ms)
}
