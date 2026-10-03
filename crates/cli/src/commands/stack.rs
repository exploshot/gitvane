use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Local;
use crate::views;
use clap::Subcommand;
use gitvane_core::stack_commands::{self, STACK_SERVICES, StackExecutionScope};
use shared_errors::Error;
use shared_types::{
    JobId, Stack, StackBackupRestore, StackOperation, StackOperationState, StackPauseReason,
    StackPreview, StackRestorePoint,
};
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::jobs::MutationInterruption;

const LIST_ABOUT: &str = "List stacks in the repository";
const DISCOVER_LOCAL_ABOUT: &str = "Discover stacks from local branches";
const DISCOVER_PROVIDER_ABOUT: &str = "Discover stacks from provider branch links";
const SHOW_ABOUT: &str = "Show a stack and its branches";
const CREATE_ABOUT: &str = "Create a stack from a JSON payload";
const UPDATE_ABOUT: &str = "Update a stack from a JSON payload";
const DELETE_ABOUT: &str = "Delete a stack";
const RECONCILE_ABOUT: &str = "Reconcile a stack against its current branch tips";
const SYNC_ABOUT: &str = "Adopt fast-forwarded tips of a stack's branches";
const PREVIEW_ABOUT: &str = "Preview restacking a stack onto its current bases";
const SHOW_BEFORE_HELP: &str = "Show the current topology before the proposed topology";
const SHOW_VERDICTS_HELP: &str = "Show the restack verdict for each node";
const RESTACK_ABOUT: &str = "Restack a stack onto its current bases";
const CONTINUE_ABOUT: &str = "Continue a paused restack past a resolved branch";
const SKIP_ABOUT: &str = "Skip a paused restack node";
const ABORT_ABOUT: &str = "Abort an in-progress restack";
const RESTORE_POINTS_ABOUT: &str = "List restore points recorded for a stack";
const RESTORE_ABOUT: &str = "Restore branches from a restack's backup refs";

const CREATE_JSON_HELP: &str = "The stack as a JSON-encoded shared_types::Stack payload";
const UPDATE_JSON_HELP: &str = "Updated stack as a JSON-encoded shared_types::Stack payload";
const TRUNK_BRANCH_HELP: &str = "Trunk branch the discovered stacks are based on";
const PROVIDER_LINKS_HELP: &str = "Provider branch base links as a JSON-encoded array";

const LIST_COMMAND: &str = "stack.list";
const DISCOVER_LOCAL_COMMAND: &str = "stack.discover-local";
const DISCOVER_PROVIDER_COMMAND: &str = "stack.discover-provider";
const SHOW_COMMAND: &str = "stack.show";
const CREATE_COMMAND: &str = "stack.create";
const UPDATE_COMMAND: &str = "stack.update";
const DELETE_COMMAND: &str = "stack.delete";
const RECONCILE_COMMAND: &str = "stack.reconcile";
const SYNC_COMMAND: &str = "stack.sync";
const PREVIEW_COMMAND: &str = "stack.preview";
const RESTACK_COMMAND: &str = "stack.restack";
const CONTINUE_COMMAND: &str = "stack.continue";
const SKIP_COMMAND: &str = "stack.skip";
const ABORT_COMMAND: &str = "stack.abort";
const RESTORE_POINTS_COMMAND: &str = "stack.restore-points";
const RESTORE_COMMAND: &str = "stack.restore";

const STACK_JOB_QUERY_KEY: &str = "gv-stack";
const INVALID_STACK_JSON: &str = "invalid stack JSON payload";
const STACK_ID_MISMATCH: &str = "stack payload id does not match requested id";
const INVALID_PROVIDER_LINKS_JSON: &str = "invalid provider links JSON payload";
const BLOCKING_TASK_FAILED: &str = "background stack task did not complete";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StackCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = DISCOVER_LOCAL_ABOUT)]
    DiscoverLocal {
        #[arg(long, help = TRUNK_BRANCH_HELP, value_parser = crate::parse_text)]
        trunk_branch: String,
    },
    #[command(about = DISCOVER_PROVIDER_ABOUT)]
    DiscoverProvider {
        #[arg(long, help = TRUNK_BRANCH_HELP, value_parser = crate::parse_text)]
        trunk_branch: String,
        #[arg(long, value_name = "JSON", help = PROVIDER_LINKS_HELP, value_parser = crate::parse_text)]
        links: String,
    },
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = "Stack to show", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(long, value_name = "JSON", help = CREATE_JSON_HELP, value_parser = crate::parse_text)]
        payload: String,
    },
    #[command(about = UPDATE_ABOUT)]
    Update {
        #[arg(help = "Stack to update", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, value_name = "JSON", help = UPDATE_JSON_HELP, value_parser = crate::parse_text)]
        payload: String,
    },
    #[command(about = DELETE_ABOUT)]
    Delete {
        #[arg(help = "Stack to delete", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = RECONCILE_ABOUT)]
    Reconcile {
        #[arg(help = "Stack to reconcile", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = SYNC_ABOUT)]
    Sync {
        #[arg(help = "Stack whose fast-forwarded tips to adopt", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = PREVIEW_ABOUT)]
    Preview {
        #[arg(help = "Stack to preview", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = SHOW_BEFORE_HELP)]
        show_before: bool,
        #[arg(long, help = SHOW_VERDICTS_HELP)]
        show_verdicts: bool,
    },
    #[command(about = RESTACK_ABOUT)]
    Restack {
        #[arg(help = "Stack to restack", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = CONTINUE_ABOUT)]
    Continue {
        #[arg(help = "Paused restack operation to continue", value_parser = crate::parse_text)]
        operation_id: String,
        #[arg(help = "Resolved branch to continue past", value_parser = crate::parse_text)]
        branch_name: String,
    },
    #[command(about = SKIP_ABOUT)]
    Skip {
        #[arg(help = "Paused restack operation to skip", value_parser = crate::parse_text)]
        operation_id: String,
        #[arg(help = "Branch to skip", value_parser = crate::parse_text)]
        branch_name: String,
    },
    #[command(about = ABORT_ABOUT)]
    Abort {
        #[arg(help = "Restack operation to abort", value_parser = crate::parse_text)]
        operation_id: String,
    },
    #[command(about = RESTORE_POINTS_ABOUT)]
    RestorePoints {
        #[arg(help = "Stack whose restore points to list", value_parser = crate::parse_text)]
        stack_id: String,
    },
    #[command(about = RESTORE_ABOUT)]
    Restore {
        #[arg(help = "Restack operation to restore", value_parser = crate::parse_text)]
        operation_id: String,
    },
}

#[derive(serde::Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum StackResult {
    List(Vec<Stack>),
    Discover { stacks: Vec<Stack>, rejected: Vec<DiscoveryRejection> },
    Show(Stack),
    Create(Stack),
    Update(Stack),
    Delete(()),
    Reconcile(Vec<shared_types::StackReconciliation>),
    Sync(Stack),
    Preview(StackPreview),
    Restack(StackOperation),
    Continue(StackOperation),
    Skip(StackOperation),
    Abort(StackOperation),
    RestorePoints(Vec<StackRestorePoint>),
    Restore(StackBackupRestore),
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DiscoveryRejection {
    branch_names: Vec<String>,
    reason: String,
}

pub async fn run(command: StackCommand, target: &crate::target::Target) -> Result<Output, Failure> {
    let local = target.local()?;
    match command {
        StackCommand::List => list(local).await,
        StackCommand::DiscoverLocal { trunk_branch } => {
            discover(local, trunk_branch, None, DISCOVER_LOCAL_COMMAND).await
        }
        StackCommand::DiscoverProvider { trunk_branch, links } => {
            let links = serde_json::from_str(&links).map_err(|error| Error::Validation {
                reason: format!("{INVALID_PROVIDER_LINKS_JSON}: {error}"),
            })?;
            discover(local, trunk_branch, Some(links), DISCOVER_PROVIDER_COMMAND).await
        }
        StackCommand::Show { stack_id } => show(local, stack_id).await,
        StackCommand::Create { payload } => create(local, payload).await,
        StackCommand::Update { stack_id, payload } => update(local, stack_id, payload).await,
        StackCommand::Delete { stack_id } => delete(local, stack_id).await,
        StackCommand::Reconcile { stack_id } => reconcile(local, stack_id).await,
        StackCommand::Sync { stack_id } => sync(local, stack_id).await,
        StackCommand::Preview { stack_id, show_before, show_verdicts } => {
            preview(local, stack_id, show_before, show_verdicts).await
        }
        StackCommand::Restack { stack_id } => restack(local, stack_id).await,
        StackCommand::Continue { operation_id, branch_name } => {
            continue_restack(local, operation_id, branch_name).await
        }
        StackCommand::Skip { operation_id, branch_name } => {
            skip(local, operation_id, branch_name).await
        }
        StackCommand::Abort { operation_id } => abort(local, operation_id).await,
        StackCommand::RestorePoints { stack_id } => restore_points(local, stack_id).await,
        StackCommand::Restore { operation_id } => restore(local, operation_id).await,
    }
}

async fn discover(
    local: &Local,
    trunk_branch: String,
    links: Option<Vec<git_engine::ProviderBaseLink>>,
    command: &'static str,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path.clone()).await?;
    let repository_identity = stack_commands::path_to_utf8_owned(&identity)?;
    let discovery = blocking(move || {
        let repository =
            git_engine::StackRepository::open(&repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?;
        match links {
            Some(links) => {
                repository.discover_provider_stacks(&repository_identity, &trunk_branch, &links)
            }
            None => repository.discover_local_stacks(&repository_identity, &trunk_branch),
        }
    })
    .await?;
    let stacks: Vec<Stack> = discovery.stacks.iter().map(|stack| stack.stack().clone()).collect();
    let rejected = discovery
        .rejected
        .into_iter()
        .map(|candidate| DiscoveryRejection {
            branch_names: candidate.branch_names,
            reason: format!("{:?}", candidate.reason),
        })
        .collect();
    let text = views::stack::list(&stacks);
    Output::new(command, &StackResult::Discover { stacks, rejected }, text)
}

fn stack_job_id() -> JobId {
    JobId { query_key: STACK_JOB_QUERY_KEY.to_owned(), sequence: 0 }
}

fn repo_path_string(local: &Local) -> Result<String, Failure> {
    Ok(stack_commands::path_to_utf8_owned(local.path())?)
}

async fn blocking<T, F>(operation: F) -> Result<T, Failure>
where
    T: Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    match tokio::task::spawn_blocking(operation).await {
        Ok(result) => Ok(result?),
        Err(error) => Err(Error::Ipc { detail: format!("{BLOCKING_TASK_FAILED}: {error}") }.into()),
    }
}

async fn identity_path(repo_path: String) -> Result<PathBuf, Failure> {
    blocking(move || git_engine::repository_identity(&repo_path)).await
}

async fn open_store() -> Result<Arc<store::SqlStore>, Failure> {
    let directory = data_dir::app_data_dir()?;
    let opened = blocking(move || store::open_peer_sql_store(&directory)).await?;
    Ok(Arc::new(opened))
}

async fn list(local: &Local) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path).await?;
    let store = open_store().await?;
    let stacks =
        stack_commands::list_stacks_for_repository_impl(&STACK_SERVICES, &store, identity).await?;
    let text = views::stack::list(&stacks);
    let result = StackResult::List(stacks);
    Output::new(LIST_COMMAND, &result, text)
}

async fn show(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path).await?;
    let store = open_store().await?;
    let stack = stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity, stack_id).await?;
    let text = views::stack::show(&stack);
    let result = StackResult::Show(stack);
    Output::new(SHOW_COMMAND, &result, text)
}

async fn create(local: &Local, payload: String) -> Result<Output, Failure> {
    let stack: Stack = serde_json::from_str(&payload)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_STACK_JSON}: {error}") })?;
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let created = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::create_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::create(&created);
    let result = StackResult::Create(created);
    Output::new(CREATE_COMMAND, &result, text)
}

async fn update(local: &Local, stack_id: String, payload: String) -> Result<Output, Failure> {
    let stack: Stack = serde_json::from_str(&payload)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_STACK_JSON}: {error}") })?;
    if stack.id.as_str() != stack_id {
        return Err(Error::Validation { reason: STACK_ID_MISMATCH.to_string() }.into());
    }
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let updated = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::update_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::show(&updated);
    let result = StackResult::Update(updated);
    Output::new(UPDATE_COMMAND, &result, text)
}

async fn delete(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let deleted_id = stack_id.clone();
    local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::delete_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack_id,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::delete(&deleted_id);
    let result = StackResult::Delete(());
    Output::new(DELETE_COMMAND, &result, text)
}

async fn preview(
    local: &Local,
    stack_id: String,
    show_before: bool,
    show_verdicts: bool,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path.clone()).await?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity.clone(), stack_id).await?;
    let preview = blocking(move || {
        stack_commands::preview_stack_restack_impl(&STACK_SERVICES, repo_path, stack, identity)
    })
    .await?;
    let text = views::stack::preview(&preview, show_before, show_verdicts);
    let result = StackResult::Preview(preview);
    Output::new(PREVIEW_COMMAND, &result, text)
}

async fn reconcile(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path.clone()).await?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity.clone(), stack_id).await?;
    let reconciliations = blocking(move || {
        stack_commands::reconcile_stack_impl(&STACK_SERVICES, repo_path, stack, identity)
    })
    .await?;
    let text = format!("{reconciliations:#?}");
    let result = StackResult::Reconcile(reconciliations);
    Output::new(RECONCILE_COMMAND, &result, text)
}

async fn sync(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path.clone()).await?;
    let store = open_store().await?;
    let stack = stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity, stack_id).await?;
    let updated = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::sync_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::show(&updated);
    let result = StackResult::Sync(updated);
    Output::new(SYNC_COMMAND, &result, text)
}

async fn restack(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(repo_path.clone()).await?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity.clone(), stack_id).await?;
    let stack_for_preview = stack.clone();
    let preview = blocking(move || {
        stack_commands::preview_stack_restack_impl(
            &STACK_SERVICES,
            repo_path,
            stack_for_preview,
            identity,
        )
    })
    .await?;
    let job = stack_job_id();
    let operation = local
        .stack_mutation(
            MutationInterruption::ResumableAtSafePoint,
            move |canonical, job_context| {
                let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
                stack_commands::apply_stack_restack_impl(
                    scope,
                    stack,
                    preview,
                    job,
                    stack_commands::NODE_BOUNDARY_CANCELLATION,
                    &job_context,
                )
            },
        )
        .await?;
    if let StackOperationState::Paused { pauses } = &operation.state {
        let branches: Vec<String> = pauses
            .iter()
            .filter(|pause| pause.reason == StackPauseReason::Conflict)
            .map(|pause| pause.branch_name.clone())
            .collect();
        if !branches.is_empty() {
            return Err(Error::StackRestackConflict {
                operation_id: operation.id.as_str().to_owned(),
                branches,
            }
            .into());
        }
    }
    let text = views::stack::operation(&operation);
    let result = StackResult::Restack(operation);
    Output::new(RESTACK_COMMAND, &result, text)
}

async fn continue_restack(
    local: &Local,
    operation_id: String,
    branch_name: String,
) -> Result<Output, Failure> {
    let store = open_store().await?;
    let job = stack_job_id();
    let operation = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_commands::continue_stack_restack_impl(
                scope,
                operation_id,
                branch_name,
                job,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::operation(&operation);
    let result = StackResult::Continue(operation);
    Output::new(CONTINUE_COMMAND, &result, text)
}

async fn skip(local: &Local, operation_id: String, branch_name: String) -> Result<Output, Failure> {
    let store = open_store().await?;
    let job = stack_job_id();
    let operation = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_commands::skip_stack_restack_node_impl(
                scope,
                operation_id,
                branch_name,
                job,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::operation(&operation);
    let result = StackResult::Skip(operation);
    Output::new(SKIP_COMMAND, &result, text)
}

async fn abort(local: &Local, operation_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let job = stack_job_id();
    let operation = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::abort_stack_restack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                operation_id,
                job,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::operation(&operation);
    let result = StackResult::Abort(operation);
    Output::new(ABORT_COMMAND, &result, text)
}

async fn restore_points(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let all_points = blocking(move || {
        stack_commands::list_stack_restore_points_for_stack_impl(
            &STACK_SERVICES,
            store.as_ref(),
            &repo_path,
            &stack_id,
        )
    })
    .await?;
    let points: Vec<StackRestorePoint> = all_points;
    let text = views::stack::restore_points(&points);
    let result = StackResult::RestorePoints(points);
    Output::new(RESTORE_POINTS_COMMAND, &result, text)
}

async fn restore(local: &Local, operation_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let job = stack_job_id();
    let restored = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::restore_stack_backup_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                operation_id,
                job,
                canonical,
                &job_context,
            )
        })
        .await?;
    let text = views::stack::restore(&restored);
    let result = StackResult::Restore(restored);
    Output::new(RESTORE_COMMAND, &result, text)
}
