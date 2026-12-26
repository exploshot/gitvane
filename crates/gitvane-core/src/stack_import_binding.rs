use std::future::Future;
use std::pin::Pin;

use providers::contract::dto::{ChangeRequest, ChangeRequestState, RepositorySummary};
use providers::contract::identity::{RepositoryIdentity, RepositoryLocator};
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    ForeignStackTool, RemoteEntry, StackImportBindingHint, StackImportPreview,
    StackImportVerificationIssue, StackImportVerificationReason, StackProviderBinding,
};

use crate::stack_commands::{STACK_IMPORT_MAX_PULL_REQUESTS, StackImportPlan};

#[derive(Clone)]
pub struct StackImportProviderObservation {
    pub provider: ProviderKind,
    pub account_id: String,
    pub remote_repository_id: String,
    pub repository_writable: bool,
    pub request: ChangeRequest,
}

const INVALID_IMPORT_HINTS: &str = "foreign import binding hints do not match the preview";
const IMPORT_REMOTE_NAME: &str = "origin";
const IMPORT_MISSING_REQUEST_STATUS: u16 = 404;
const IMPORT_UNAUTHORIZED_STATUS: u16 = 401;
const IMPORT_FORBIDDEN_STATUS: u16 = 403;
const IMPORT_SERVER_ERROR_STATUS: u16 = 500;

pub type ImportProviderFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

#[derive(Clone)]
pub struct StackImportProviderAccount {
    pub connection_id: String,
    pub provider: ProviderKind,
    pub account_id: String,
    pub host: String,
    pub origin_port: u16,
}

pub struct StackImportProviderRepository {
    pub identity: RepositoryIdentity,
    pub summary: RepositorySummary,
}

pub struct ImportProviderObservations {
    pub observations: Vec<StackImportProviderObservation>,
    pub issues: Vec<StackImportVerificationIssue>,
}

fn issues_for_hints(
    hints: &[StackImportBindingHint],
    reason: StackImportVerificationReason,
) -> Vec<StackImportVerificationIssue> {
    hints.iter().cloned().map(|hint| StackImportVerificationIssue { hint, reason }).collect()
}

fn provider_failure(error: &Error) -> StackImportVerificationReason {
    match error {
        Error::RateLimited { .. } => StackImportVerificationReason::RateLimited,
        Error::ProviderResponse { status_code: IMPORT_UNAUTHORIZED_STATUS, .. } => {
            StackImportVerificationReason::Unauthorized
        }
        Error::ProviderResponse { status_code: IMPORT_FORBIDDEN_STATUS, .. } => {
            StackImportVerificationReason::Forbidden
        }
        Error::ProviderResponse { status_code: IMPORT_MISSING_REQUEST_STATUS, .. } => {
            StackImportVerificationReason::NotFound
        }
        Error::ProviderResponse { status_code, .. }
            if *status_code >= IMPORT_SERVER_ERROR_STATUS =>
        {
            StackImportVerificationReason::ServerError
        }
        Error::ProviderSignOnRequired { .. } => StackImportVerificationReason::Forbidden,
        _ => StackImportVerificationReason::ProviderUnavailable,
    }
}

pub trait StackImportProviderSource: Send + Sync {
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
) -> Result<ImportProviderObservations> {
    validate_import_preview_hints(tool, preview)?;
    let mut result = ImportProviderObservations { observations: Vec::new(), issues: Vec::new() };
    if preview.binding_hints.is_empty() {
        return Ok(result);
    }
    let selected = remotes
        .iter()
        .find(|remote| remote.name == IMPORT_REMOTE_NAME)
        .or_else(|| if remotes.len() == 1 { remotes.first() } else { None });
    let Some(remote) = selected else {
        result.issues =
            issues_for_hints(&preview.binding_hints, StackImportVerificationReason::NoRemote);
        return Ok(result);
    };
    let remote_identity = match providers::parse_remote_repository_identity(&remote.sanitized_url) {
        Ok(identity) => identity,
        Err(_) => {
            result.issues = issues_for_hints(
                &preview.binding_hints,
                StackImportVerificationReason::UnsupportedRemote,
            );
            return Ok(result);
        }
    };
    let locator = match RepositoryLocator::parse(&remote_identity.full_path()) {
        Ok(locator) => locator,
        Err(_) => {
            result.issues = issues_for_hints(
                &preview.binding_hints,
                StackImportVerificationReason::UnsupportedRemote,
            );
            return Ok(result);
        }
    };
    let accounts = match source.accounts().await {
        Ok(accounts) => accounts,
        Err(error) => {
            result.issues = issues_for_hints(&preview.binding_hints, provider_failure(&error));
            return Ok(result);
        }
    };
    let mut matching_accounts = 0;
    for account in &accounts {
        if account.host != remote_identity.host()
            || !crate::repository_provider_links::ports_match(
                remote_identity.port(),
                account.origin_port,
                remote_identity.is_ssh(),
            )
        {
            continue;
        }
        matching_accounts += 1;
        let repository = match source.repository(&account.connection_id, &locator).await {
            Ok(repository) => repository,
            Err(error) => {
                result
                    .issues
                    .extend(issues_for_hints(&preview.binding_hints, provider_failure(&error)));
                continue;
            }
        };
        if !repository.summary.full_path.eq_ignore_ascii_case(&remote_identity.full_path()) {
            result.issues.extend(issues_for_hints(
                &preview.binding_hints,
                StackImportVerificationReason::NoMatchingRepository,
            ));
            continue;
        }
        let remote_repository_id = repository.summary.remote_id.as_str().to_string();
        let repository_writable = repository.summary.permissions.write;
        for hint in &preview.binding_hints {
            let request = match source
                .request(&account.connection_id, &repository.identity, hint.change_request_number)
                .await
            {
                Ok(request) => request,
                Err(error) => {
                    result.issues.push(StackImportVerificationIssue {
                        hint: hint.clone(),
                        reason: provider_failure(&error),
                    });
                    continue;
                }
            };
            result.observations.push(StackImportProviderObservation {
                provider: account.provider,
                account_id: account.account_id.clone(),
                remote_repository_id: remote_repository_id.clone(),
                repository_writable,
                request,
            });
        }
    }
    if matching_accounts == 0 {
        result.issues = issues_for_hints(
            &preview.binding_hints,
            StackImportVerificationReason::NoMatchingAccount,
        );
    }
    Ok(result)
}

pub fn validate_import_preview_hints(
    tool: ForeignStackTool,
    preview: &StackImportPreview,
) -> Result<()> {
    let valid = preview.snapshot.tool == tool
        && preview.binding_hints.len() <= STACK_IMPORT_MAX_PULL_REQUESTS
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
) -> Vec<StackImportVerificationIssue> {
    bind_import_hints_to_stacks(&mut plan.imported_stacks, hints, observations)
}

pub fn bind_import_hints_to_stacks(
    stacks: &mut [shared_types::Stack],
    hints: &[StackImportBindingHint],
    observations: &[StackImportProviderObservation],
) -> Vec<StackImportVerificationIssue> {
    let mut issues = Vec::new();
    let mut found_branches = Vec::new();
    for stack in stacks {
        for node in &mut stack.nodes {
            let node_hints: Vec<&StackImportBindingHint> =
                hints.iter().filter(|hint| hint.branch_name == node.branch_name).collect();
            if node_hints.is_empty() {
                continue;
            }
            found_branches.push(node.branch_name.clone());
            let Some(parent) = stack
                .edges
                .iter()
                .find(|edge| edge.child_branch == node.branch_name && edge.primary)
                .map(|edge| edge.parent_branch.as_str())
            else {
                issues.extend(issues_for_hints(
                    &node_hints.into_iter().cloned().collect::<Vec<_>>(),
                    StackImportVerificationReason::NoMatchingRequest,
                ));
                continue;
            };
            let branch_name = node.branch_name.as_str();
            let tip_oid = node.tip_oid.as_str();
            let mut matches: Vec<(&StackImportBindingHint, &StackImportProviderObservation)> =
                node_hints
                    .iter()
                    .copied()
                    .flat_map(|hint| {
                        observations.iter().filter_map(move |observation| {
                            let request = &observation.request;
                            (request.number == hint.change_request_number
                                && request.source.ref_name.as_str() == branch_name
                                && request.source.repository_id.as_ref().is_some_and(|source| {
                                    request.target.repository_id.as_ref().is_some_and(|target| {
                                        request.from_fork == (source != target)
                                            && (request.from_fork
                                                || source.as_str()
                                                    == observation.remote_repository_id.as_str())
                                    })
                                })
                                && request.target.repository_id.as_ref().is_some_and(|id| {
                                    id.as_str() == observation.remote_repository_id.as_str()
                                })
                                && request.head_oid.as_str() == tip_oid
                                && request
                                    .source
                                    .commit_oid
                                    .as_ref()
                                    .is_some_and(|oid| oid.as_str() == tip_oid))
                            .then_some((hint, observation))
                        })
                    })
                    .collect();
            let base_mismatch = matches
                .iter()
                .any(|(_, observation)| observation.request.target.ref_name != parent);
            matches.retain(|(_, observation)| observation.request.target.ref_name == parent);
            matches.sort_by(|(_, left), (_, right)| {
                (
                    left.request.number,
                    left.request.state != ChangeRequestState::Open,
                    left.provider,
                    left.account_id.as_str(),
                    left.remote_repository_id.as_str(),
                )
                    .cmp(&(
                        right.request.number,
                        right.request.state != ChangeRequestState::Open,
                        right.provider,
                        right.account_id.as_str(),
                        right.remote_repository_id.as_str(),
                    ))
            });
            matches.dedup_by(|(_, left), (_, right)| {
                left.request.number == right.request.number
                    && left.provider == right.provider
                    && left.account_id == right.account_id
                    && left.remote_repository_id == right.remote_repository_id
            });
            let open: Vec<_> = matches
                .iter()
                .filter(|(_, observation)| observation.request.state == ChangeRequestState::Open)
                .collect();
            let candidates: Vec<_> = if open.is_empty() { matches.iter().collect() } else { open };
            let request_numbers: Vec<u64> = candidates
                .iter()
                .map(|(_, observation)| observation.request.number)
                .fold(Vec::new(), |mut numbers, number| {
                    if !numbers.contains(&number) {
                        numbers.push(number);
                    }
                    numbers
                });
            let selected = if request_numbers.len() == 1 {
                let writable: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|(_, observation)| observation.repository_writable)
                    .collect();
                let preferred = if writable.is_empty() { &candidates } else { &writable };
                (preferred.len() == 1).then(|| *preferred[0])
            } else {
                None
            };
            if let Some((hint, observation)) = selected {
                node.provider_binding = Some(StackProviderBinding {
                    provider: observation.provider,
                    account_id: observation.account_id.clone(),
                    remote_repository_id: observation.remote_repository_id.clone(),
                    source_repository_id: observation
                        .request
                        .source
                        .repository_id
                        .as_ref()
                        .filter(|_| observation.request.from_fork)
                        .map(|source| source.as_str().to_string()),
                    change_request_number: hint.change_request_number,
                    last_seen_head_oid: node.tip_oid.clone(),
                    target_branch: observation.request.target.ref_name.clone(),
                    state: match observation.request.state {
                        ChangeRequestState::Open => ProviderRequestState::Open,
                        ChangeRequestState::Merged => ProviderRequestState::Merged,
                        ChangeRequestState::Closed => ProviderRequestState::Closed,
                        ChangeRequestState::Locked => ProviderRequestState::Locked,
                    },
                });
            } else {
                let reason = if matches.len() > 1 {
                    StackImportVerificationReason::Ambiguous
                } else if matches.is_empty() && base_mismatch {
                    StackImportVerificationReason::BaseMismatch
                } else {
                    StackImportVerificationReason::NoMatchingRequest
                };
                issues.extend(
                    node_hints
                        .into_iter()
                        .cloned()
                        .map(|hint| StackImportVerificationIssue { hint, reason }),
                );
            }
        }
    }
    issues.extend(
        hints.iter().filter(|hint| !found_branches.contains(&hint.branch_name)).cloned().map(
            |hint| StackImportVerificationIssue {
                hint,
                reason: StackImportVerificationReason::NoMatchingRequest,
            },
        ),
    );
    issues
}
