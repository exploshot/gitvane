use std::collections::BTreeSet;
use std::path::PathBuf;

use shared_errors::{Error, Result};
use shared_types::StackListing;
use shared_types::pull_request_ipc::NormalizedPullRequest;

use crate::provider_environment::ProviderEnvironment;
use crate::repository_pull_requests::{NotLinkedReason, OpenPullRequests, load_open_pull_requests};

const REMOTE_STACK_BRANCH_MISSING: &str = "a stacked pull request has no head or base branch";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStackBranch {
    pub branch_name: String,
    pub number: i32,
    pub title: String,
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStack {
    pub trunk_branch: String,
    pub branches: Vec<RemoteStackBranch>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteStackReadout {
    pub stacks: Vec<RemoteStack>,
    pub unavailable: Option<NotLinkedReason>,
}

pub fn pull_request_parents<'a>(
    pull_request: &'a NormalizedPullRequest,
    open_pull_requests: &'a [NormalizedPullRequest],
) -> impl Iterator<Item = &'a NormalizedPullRequest> + 'a {
    pull_request.display.base_branch.as_deref().into_iter().flat_map(move |base| {
        open_pull_requests.iter().filter(move |parent| {
            parent.id != pull_request.id && parent.display.head_branch.as_deref() == Some(base)
        })
    })
}

fn chain_ending_at<'a>(
    leaf: &'a NormalizedPullRequest,
    open_pull_requests: &'a [NormalizedPullRequest],
) -> Vec<&'a NormalizedPullRequest> {
    let mut chain = vec![leaf];
    let mut tip = leaf;
    while let Some(parent) = pull_request_parents(tip, open_pull_requests)
        .find(|parent| chain.iter().all(|seen| seen.id != parent.id))
    {
        chain.push(parent);
        tip = parent;
    }
    chain.reverse();
    chain
}

fn remote_stack(chain: &[&NormalizedPullRequest]) -> Result<RemoteStack> {
    let missing = || Error::Validation { reason: REMOTE_STACK_BRANCH_MISSING.to_owned() };
    let root = chain.first().ok_or_else(missing)?;
    let trunk_branch = root.display.base_branch.clone().ok_or_else(missing)?;
    let branches = chain
        .iter()
        .map(|pull_request| {
            Ok(RemoteStackBranch {
                branch_name: pull_request.display.head_branch.clone().ok_or_else(missing)?,
                number: pull_request.number,
                title: pull_request.title.clone(),
                author: pull_request.author.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RemoteStack { trunk_branch, branches })
}

pub fn chain_remote_stacks(
    open_pull_requests: &[NormalizedPullRequest],
) -> Result<Vec<RemoteStack>> {
    let parents: BTreeSet<&str> = open_pull_requests
        .iter()
        .flat_map(|pull_request| pull_request_parents(pull_request, open_pull_requests))
        .map(|parent| parent.id.as_str())
        .collect();
    open_pull_requests
        .iter()
        .filter(|pull_request| !parents.contains(pull_request.id.as_str()))
        .map(|leaf| chain_ending_at(leaf, open_pull_requests))
        .filter(|chain| chain.len() > 1)
        .map(|chain| remote_stack(&chain))
        .collect()
}

pub fn remote_only_stacks(
    open_pull_requests: &[NormalizedPullRequest],
    listing: &StackListing,
) -> Result<Vec<RemoteStack>> {
    let local: Vec<BTreeSet<&str>> = listing
        .stacks
        .iter()
        .chain(listing.candidates.iter().map(|candidate| &candidate.stack))
        .map(|stack| stack.nodes.iter().map(|node| node.branch_name.as_str()).collect())
        .collect();
    Ok(chain_remote_stacks(open_pull_requests)?
        .into_iter()
        .filter(|remote| {
            !local.iter().any(|names| {
                remote.branches.iter().all(|branch| names.contains(branch.branch_name.as_str()))
            })
        })
        .collect())
}

pub async fn read_remote_stacks(
    environment: &ProviderEnvironment,
    path: PathBuf,
    listing: &StackListing,
) -> Result<RemoteStackReadout> {
    match load_open_pull_requests(environment, path).await? {
        OpenPullRequests::Listed(open) => Ok(RemoteStackReadout {
            stacks: remote_only_stacks(&open, listing)?,
            unavailable: None,
        }),
        OpenPullRequests::NotLinked(reason) => {
            Ok(RemoteStackReadout { stacks: Vec::new(), unavailable: Some(reason) })
        }
    }
}
