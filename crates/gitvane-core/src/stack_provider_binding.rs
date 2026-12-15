use std::path::Path;
use std::sync::Arc;

use providers::contract::dto::ChangeRequestState;
use providers::transport::pagination::PageCursor;
use shared_errors::{Error, Result, StackRejection};
use shared_types::provider::ProviderKind;
use shared_types::{
    ForeignStackTool, Stack, StackId, StackImportBindingHint, StackImportOutcome,
    StackImportPreview, StackImportVerificationReason,
};

use crate::stack_commands::{StackExecutionScope, confirm_stack_import_impl};
use crate::stack_convert::{stack_to_stored, stack_with_import_to_dto};
use crate::stack_import_binding::{
    ImportProviderObservations, StackImportProviderObservation, bind_import_hints_to_stacks,
};
use crate::stack_journal::block_on;
use crate::stack_submission::{SubmissionProvider, bound_repositories, load_stack, now_unix_ms};
use crate::stack_submission_session::CredentialWarningSink;

const MAX_BIND_PROVIDER_PAGES: usize = 100;
const PAGE_LIMIT_EXCEEDED: &str = "provider pull request list exceeded the binding page limit";
const NON_UTF8_REPOSITORY_PATH: &str = "stack binding repository path is not UTF-8";
const BIND_PREVIEW_COMMAND: &str = "preview_stack_provider_binding";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StackProviderBindPreview {
    pub original: Stack,
    pub bound: Stack,
    pub store_revision: i64,
}

fn stale(stack_id: &StackId) -> Error {
    Error::Stack {
        reason: StackRejection::StackProviderBindingPreviewStale {
            stack_id: stack_id.as_str().to_owned(),
        },
    }
}

pub fn preview_stack_provider_binding_impl(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    canonical: &Path,
    stack_id: &str,
) -> Result<StackProviderBindPreview> {
    let identity = canonical
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_owned() })?;
    let original = block_on(load_stack(store, identity, stack_id))?;
    if original.nodes.is_empty() {
        return Err(Error::Stack {
            reason: StackRejection::LandEmpty { stack_id: stack_id.to_owned() },
        });
    }
    if original.repository_identity != identity {
        return Err(Error::Stack {
            reason: StackRejection::RepositoryIdentityMismatch {
                command: BIND_PREVIEW_COMMAND.to_owned(),
                expected: identity.to_owned(),
                actual: original.repository_identity,
            },
        });
    }
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    git_engine::validate_stack(&original, &repository)?;
    let repositories = block_on(bound_repositories(store, provider, &original))?;
    if let Some(((_, key), _)) =
        repositories.iter().find(|((_, key), _)| key.provider != ProviderKind::GitHub)
    {
        return Err(Error::Stack {
            reason: StackRejection::LandProviderUnsupported { provider: key.provider.to_string() },
        });
    }
    let mut observations = Vec::new();
    for ((account_id, key), bound) in &repositories {
        let mut cursor = PageCursor::First;
        let mut complete = false;
        for _ in 0..MAX_BIND_PROVIDER_PAGES {
            let page = block_on(bound.connection.adapter().requests_all(&bound.identity, cursor))?;
            let next = page.cursor();
            observations.extend(page.items.into_iter().filter_map(|request| {
                let relevant =
                    matches!(request.state, ChangeRequestState::Open | ChangeRequestState::Merged)
                        && original
                            .nodes
                            .iter()
                            .any(|node| node.branch_name == request.source.ref_name);
                relevant.then(|| StackImportProviderObservation {
                    provider: key.provider,
                    account_id: account_id.clone(),
                    remote_repository_id: key.remote_repository_id.clone(),
                    repository_writable: true,
                    request,
                })
            }));
            match next {
                Some(next) => cursor = next,
                None => {
                    complete = true;
                    break;
                }
            }
        }
        if !complete {
            return Err(Error::Validation { reason: PAGE_LIMIT_EXCEEDED.to_owned() });
        }
    }
    let hints: Vec<_> = observations
        .iter()
        .map(|observation| StackImportBindingHint {
            branch_name: observation.request.source.ref_name.clone(),
            change_request_number: observation.request.number,
        })
        .collect();
    let mut candidate = original.clone();
    for node in &mut candidate.nodes {
        node.provider_binding = None;
    }
    let mut stacks = vec![candidate];
    let issues = bind_import_hints_to_stacks(&mut stacks, &hints, &observations);
    for node in &original.nodes {
        if issues.iter().any(|issue| {
            issue.hint.branch_name == node.branch_name
                && issue.reason == StackImportVerificationReason::BaseMismatch
        }) {
            let expected_base = original
                .edges
                .iter()
                .find(|edge| edge.child_branch == node.branch_name && edge.primary)
                .map(|edge| edge.parent_branch.as_str())
                .ok_or_else(|| Error::Stack {
                    reason: StackRejection::ParentlessNode {
                        branch_name: node.branch_name.clone(),
                    },
                })?;
            let observed_base = observations
                .iter()
                .find(|observation| {
                    observation.request.source.ref_name == node.branch_name
                        && observation.request.head_oid == node.tip_oid
                        && observation.request.target.ref_name != expected_base
                        && issues.iter().any(|issue| {
                            issue.reason == StackImportVerificationReason::BaseMismatch
                                && issue.hint.branch_name == node.branch_name
                                && issue.hint.change_request_number == observation.request.number
                        })
                })
                .map(|observation| observation.request.target.ref_name.clone())
                .ok_or_else(|| Error::Stack {
                    reason: StackRejection::LandBindingMissing {
                        branch_name: node.branch_name.clone(),
                    },
                })?;
            return Err(Error::Stack {
                reason: StackRejection::ProviderBindingBaseMismatch {
                    branch_name: node.branch_name.clone(),
                    expected_base: expected_base.to_owned(),
                    observed_base,
                },
            });
        }
        if issues.iter().any(|issue| {
            issue.hint.branch_name == node.branch_name
                && issue.reason == StackImportVerificationReason::Ambiguous
        }) {
            return Err(Error::Stack {
                reason: StackRejection::ProviderBindingAmbiguous {
                    branch_name: node.branch_name.clone(),
                },
            });
        }
        if !stacks[0]
            .nodes
            .iter()
            .any(|bound| bound.branch_name == node.branch_name && bound.provider_binding.is_some())
        {
            return Err(Error::Stack {
                reason: StackRejection::LandBindingMissing {
                    branch_name: node.branch_name.clone(),
                },
            });
        }
    }
    let bound = stacks.remove(0);
    for node in &bound.nodes {
        if let Some(binding) = &node.provider_binding
            && binding
                .source_repository_id
                .as_ref()
                .is_some_and(|source| source != &binding.remote_repository_id)
        {
            return Err(Error::Stack {
                reason: StackRejection::LandSourceRepositoryMismatch {
                    branch_name: node.branch_name.clone(),
                    number: binding.change_request_number,
                },
            });
        }
    }
    git_engine::validate_stack(&bound, &repository)?;
    let store_revision = block_on(store.stack_revision(identity.to_owned()))?;
    Ok(StackProviderBindPreview { original, bound, store_revision })
}

pub fn bind_stack_provider_impl(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    canonical: &Path,
    stack_id: &str,
) -> Result<Stack> {
    let preview =
        preview_stack_provider_binding_impl(store, provider, repo_path, canonical, stack_id)?;
    confirm_stack_provider_binding_impl(store, provider, repo_path, canonical, preview)
}

pub fn bind_best_effort(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    canonical: &Path,
    stack: Stack,
    warnings: &CredentialWarningSink,
) -> Stack {
    let identity = match git_engine::repository_identity(repo_path) {
        Ok(identity) => identity,
        Err(error) => {
            warnings(error.to_string());
            return stack;
        }
    };
    match bind_stack_provider_impl(store, provider, repo_path, &identity, stack.id.as_str()) {
        Ok(bound) => bound,
        Err(Error::Stack { reason: StackRejection::LandProviderUnsupported { .. } }) => stack,
        Err(error) => {
            warnings(error.to_string());
            stack
        }
    }
}

pub fn confirm_import_and_bind_impl(
    scope: StackExecutionScope<'_>,
    tool: ForeignStackTool,
    preview: StackImportPreview,
    provider: Option<&dyn SubmissionProvider>,
    repo_path: &str,
    warnings: &CredentialWarningSink,
) -> Result<StackImportOutcome> {
    let store = Arc::clone(&scope.store);
    let canonical = scope.canonical.clone();
    let choices = preview.membership_choices.clone();
    let mut outcome = confirm_stack_import_impl(
        scope,
        tool,
        preview,
        choices,
        ImportProviderObservations { observations: Vec::new(), issues: Vec::new() },
        None,
    )?;
    let Some(provider) = provider else {
        return Ok(outcome);
    };
    outcome.imported_stacks = outcome
        .imported_stacks
        .into_iter()
        .map(|stack| bind_best_effort(&store, provider, repo_path, &canonical, stack, warnings))
        .collect();
    Ok(outcome)
}

pub fn confirm_stack_provider_binding_impl(
    store: &Arc<store::SqlStore>,
    provider: &dyn SubmissionProvider,
    repo_path: &str,
    canonical: &Path,
    preview: StackProviderBindPreview,
) -> Result<Stack> {
    let live = preview_stack_provider_binding_impl(
        store,
        provider,
        repo_path,
        canonical,
        preview.original.id.as_str(),
    )?;
    if live != preview {
        return Err(stale(&preview.original.id));
    }
    let identity = canonical
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_owned() })?;
    let stack_id = &preview.original.id;
    if block_on(store.stack_revision(identity.to_owned()))? != preview.store_revision {
        return Err(stale(stack_id));
    }
    let expected =
        block_on(store.load_stack_with_import(stack_id.as_str().to_owned(), identity.to_owned()))?
            .ok_or_else(|| stale(stack_id))?;
    if stack_with_import_to_dto(expected.clone())? != preview.original {
        return Err(stale(stack_id));
    }
    let repository =
        git_engine::StackRepository::open(repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
    git_engine::validate_stack(&preview.bound, &repository)?;
    let record =
        stack_to_stored(&preview.bound, expected.stack.created_at_unix_ms, now_unix_ms()?)?;
    block_on(store.replace_stack_if_unchanged(expected, record))?;
    Ok(preview.bound)
}
