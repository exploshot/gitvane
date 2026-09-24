use std::future::Future;
use std::pin::Pin;

use providers::contract::dto::{ChangeRequest, ChangeRequestState, RepositorySummary};
use providers::contract::identity::{RepositoryIdentity, RepositoryLocator};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ForeignStackTool, RemoteEntry, StackImportBindingHint, StackImportPreview, StackProviderBinding,
};

use git_engine::StackImportPlan;

pub struct StackImportProviderObservation {
    pub provider: ProviderKind,
    pub account_id: String,
    pub remote_repository_id: String,
    pub request: ChangeRequest,
}

const INVALID_IMPORT_HINTS: &str = "foreign import binding hints do not match the preview";
const IMPORT_REMOTE_NAME: &str = "origin";
const IMPORT_MISSING_REQUEST_STATUS: u16 = 404;

pub type ImportProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct StackImportProviderAccount {
    pub connection_id: String,
    pub provider: ProviderKind,
    pub account_id: String,
    pub host: String,
}

pub struct StackImportProviderRepository {
    pub identity: RepositoryIdentity,
    pub summary: RepositorySummary,
}

pub trait StackImportProviderSource {
    fn accounts(&self) -> ImportProviderFuture<'_, Vec<StackImportProviderAccount>>;
    fn repository<'a>(
        &'a self,
        connection_id: &'a str,
        locator: &'a RepositoryLocator,
    ) -> ImportProviderFuture<'a, StackImportProviderRepository>;
    fn request<'a>(
        &'a self,
        connection_id: &'a str,
        identity: &'a RepositoryIdentity,
        number: u64,
    ) -> ImportProviderFuture<'a, ChangeRequest>;
}

pub async fn import_provider_observations(
    source: &dyn StackImportProviderSource,
    remotes: &[RemoteEntry],
    tool: ForeignStackTool,
    preview: &StackImportPreview,
) -> Result<Vec<StackImportProviderObservation>> {
    validate_import_preview_hints(tool, preview)?;
    if preview.binding_hints.is_empty() {
        return Ok(Vec::new());
    }
    let selected = remotes.iter().find(|remote| remote.name == IMPORT_REMOTE_NAME).or_else(|| {
        if remotes.len() == 1 {
            remotes.first()
        } else {
            None
        }
    });
    let Some(remote) = selected else {
        return Ok(Vec::new());
    };
    let remote_identity = match providers::parse_remote_repository_identity(&remote.sanitized_url) {
        Ok(identity) => identity,
        Err(Error::Validation { .. }) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let locator = RepositoryLocator::parse(&remote_identity.full_path())?;
    let accounts = source.accounts().await?;
    let mut observations = Vec::new();
    for account in &accounts {
        if account.host != remote_identity.host() {
            continue;
        }
        let repository = match source.repository(&account.connection_id, &locator).await {
            Ok(repository) => repository,
            Err(Error::ProviderResponse { status_code: IMPORT_MISSING_REQUEST_STATUS, .. }) => {
                continue;
            }
            Err(error) => return Err(error),
        };
        if !repository.summary.full_path.eq_ignore_ascii_case(&remote_identity.full_path()) {
            continue;
        }
        let remote_repository_id = repository.summary.remote_id.as_str().to_string();
        for hint in &preview.binding_hints {
            let request = match source
                .request(&account.connection_id, &repository.identity, hint.change_request_number)
                .await
            {
                Ok(request) => request,
                Err(Error::ProviderResponse {
                    status_code: IMPORT_MISSING_REQUEST_STATUS, ..
                }) => {
                    continue;
                }
                Err(error) => return Err(error),
            };
            observations.push(StackImportProviderObservation {
                provider: account.provider,
                account_id: account.account_id.clone(),
                remote_repository_id: remote_repository_id.clone(),
                request,
            });
        }
    }
    Ok(observations)
}

pub fn validate_import_preview_hints(
    tool: ForeignStackTool,
    preview: &StackImportPreview,
) -> Result<()> {
    let valid = preview.snapshot.tool == tool
        && preview.binding_hints.len() <= git_engine::FOREIGN_STACK_MAX_PULL_REQUESTS
        && preview.binding_hints.iter().all(|hint| {
            hint.change_request_number > 0
                && preview
                    .stacks
                    .iter()
                    .flat_map(|stack| &stack.nodes)
                    .filter(|node| node.branch_name == hint.branch_name)
                    .count()
                    == 1
        });
    if !valid {
        return Err(Error::Validation { reason: INVALID_IMPORT_HINTS.to_string() });
    }
    Ok(())
}

pub fn bind_import_hints(
    plan: &mut StackImportPlan,
    hints: &[StackImportBindingHint],
    observations: &[StackImportProviderObservation],
) -> Vec<StackImportBindingHint> {
    let mut unverified = Vec::new();
    for hint in hints {
        let nodes = plan.imported_stacks.iter_mut().filter_map(|stack| {
            let node = stack.nodes.iter_mut().find(|node| node.branch_name == hint.branch_name)?;
            let parent = stack
                .edges
                .iter()
                .find(|edge| edge.child_branch == hint.branch_name && edge.primary)?
                .parent_branch
                .clone();
            Some((node, parent))
        });
        let mut found = false;
        for (node, parent) in nodes {
            found = true;
            if node.provider_binding.is_some() {
                unverified.push(hint.clone());
                continue;
            }
            let matches: Vec<&StackImportProviderObservation> = observations
                .iter()
                .filter(|observation| {
                    let request = &observation.request;
                    request.number == hint.change_request_number
                        && request.source.ref_name == node.branch_name
                        && request.source.repository_id.as_ref().is_some_and(|id| {
                            id.as_str() == observation.remote_repository_id.as_str()
                        })
                        && request.target.repository_id.as_ref().is_some_and(|id| {
                            id.as_str() == observation.remote_repository_id.as_str()
                        })
                        && request.target.ref_name == parent
                        && request.head_oid == node.tip_oid
                        && request
                            .source
                            .commit_oid
                            .as_ref()
                            .is_some_and(|oid| oid == &node.tip_oid)
                })
                .collect();
            if matches.len() != 1 {
                unverified.push(hint.clone());
                continue;
            }
            let observation = matches[0];
            node.provider_binding = Some(StackProviderBinding {
                provider: observation.provider,
                account_id: observation.account_id.clone(),
                remote_repository_id: observation.remote_repository_id.clone(),
                change_request_number: hint.change_request_number,
                last_seen_head_oid: node.tip_oid.clone(),
                target_branch: parent,
                state: match observation.request.state {
                    ChangeRequestState::Open => ProviderRequestState::Open,
                    ChangeRequestState::Merged => ProviderRequestState::Merged,
                    ChangeRequestState::Closed => ProviderRequestState::Closed,
                    ChangeRequestState::Locked => ProviderRequestState::Locked,
                },
            });
        }
        if !found {
            unverified.push(hint.clone());
        }
    }
    unverified
}
