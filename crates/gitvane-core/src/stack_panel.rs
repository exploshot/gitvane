use std::path::PathBuf;

use shared_errors::Result;
use shared_types::{
    ForeignStackTool, JobId, Stack, StackBackupRestore, StackBranchSummary, StackImportOutcome,
    StackImportPreview, StackListing, StackOperation, StackPreview, StackReconciliation,
    StackRestorePoint,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;

use crate::stack_commands::{self, STACK_SERVICES, StackExecutionScope};
use crate::stack_import_binding::ImportProviderObservations;

const STACK_PANEL_READ: &str = "stack_panel_read";
const STACK_IMPORT_READ: &str = "stack_import_read";
const IMPORT_TOOLS: [ForeignStackTool; 3] =
    [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler];
const STACK_PANEL_JOB_KEY: &str = "gitvane-stack-panel";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackPanelData {
    pub listing: StackListing,
    pub operations: Vec<StackOperation>,
    pub selected: Option<Stack>,
    pub summaries: Vec<StackBranchSummary>,
    pub reconciliations: Vec<StackReconciliation>,
    pub restore_points: Vec<StackRestorePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackImportOffer {
    pub tool: ForeignStackTool,
    pub preview: StackImportPreview,
}

pub fn selected_stack<'a>(listing: &'a StackListing, wanted: Option<&str>) -> Option<&'a Stack> {
    match wanted {
        Some(id) => listing.stacks.iter().find(|stack| stack.id.as_str() == id),
        None => listing.stacks.first(),
    }
}

fn job() -> JobId {
    JobId { query_key: STACK_PANEL_JOB_KEY.to_owned(), sequence: 0 }
}

pub async fn read_stack_panel(
    session: &DashboardSession,
    path: PathBuf,
    wanted: Option<String>,
) -> Result<StackPanelData> {
    let store = session.store();
    let identity = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    let listing = stack_commands::list_stacks_for_repository_impl(
        &STACK_SERVICES,
        &store,
        identity.clone(),
        repo_path.clone(),
    )
    .await?;
    let operations = stack_commands::list_incomplete_stack_operations_impl(
        &STACK_SERVICES,
        &store,
        identity.clone(),
    )
    .await?;
    let Some(selected) = selected_stack(&listing, wanted.as_deref()).cloned() else {
        let listing_store = std::sync::Arc::clone(&store);
        let restore_points = run_blocking(STACK_PANEL_READ, move || {
            stack_commands::list_stack_restore_points_impl(
                &STACK_SERVICES,
                listing_store.as_ref(),
                &repo_path,
            )
        })
        .await?;
        return Ok(StackPanelData {
            listing,
            operations,
            selected: None,
            summaries: Vec::new(),
            reconciliations: Vec::new(),
            restore_points,
        });
    };
    let reading = selected.clone();
    let reading_store = std::sync::Arc::clone(&store);
    let (mut summaries, reconciliations, restore_points) =
        run_blocking(STACK_PANEL_READ, move || {
            let summaries = stack_commands::read_stack_branch_summaries_impl(&repo_path, &reading)?;
            let reconciliations = stack_commands::reconcile_stack_impl(
                &STACK_SERVICES,
                repo_path.clone(),
                reading.clone(),
                identity,
            )?;
            let restore_points = stack_commands::list_stack_restore_points_for_stack_impl(
                &STACK_SERVICES,
                reading_store.as_ref(),
                &repo_path,
                reading.id.as_str(),
            )?;
            Ok((summaries, reconciliations, restore_points))
        })
        .await?;
    stack_commands::read_stack_pull_request_facts(&store, &selected, &mut summaries).await?;
    Ok(StackPanelData {
        listing,
        operations,
        selected: Some(selected),
        summaries,
        reconciliations,
        restore_points,
    })
}

pub async fn preview_restack(
    session: &DashboardSession,
    path: PathBuf,
    stack: Stack,
    root_branch: Option<String>,
) -> Result<StackPreview> {
    let identity = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        stack_commands::preview_stack_subtree_restack_impl(
            &STACK_SERVICES,
            repo_path,
            stack,
            identity,
            root_branch,
        )
    })
    .await
}

pub async fn apply_restack(
    session: &DashboardSession,
    path: PathBuf,
    stack: Stack,
    preview: StackPreview,
) -> Result<StackOperation> {
    let store = session.store();
    session
        .stack_mutation(
            path,
            MutationInterruption::ResumableAtSafePoint,
            move |canonical, context| {
                let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
                stack_commands::apply_stack_restack_impl(
                    scope,
                    stack,
                    preview,
                    job(),
                    stack_commands::NODE_BOUNDARY_CANCELLATION,
                    &context,
                )
            },
        )
        .await
}

pub async fn continue_restack(
    session: &DashboardSession,
    path: PathBuf,
    operation_id: String,
    branch_name: String,
) -> Result<StackOperation> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_commands::continue_stack_restack_impl(
                scope,
                operation_id,
                branch_name,
                job(),
                &context,
            )
        })
        .await
}

pub async fn skip_restack_node(
    session: &DashboardSession,
    path: PathBuf,
    operation_id: String,
    branch_name: String,
) -> Result<StackOperation> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_commands::skip_stack_restack_node_impl(
                scope,
                operation_id,
                branch_name,
                job(),
                &context,
            )
        })
        .await
}

pub async fn abort_restack(
    session: &DashboardSession,
    path: PathBuf,
    operation_id: String,
) -> Result<StackOperation> {
    let store = session.store();
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            stack_commands::abort_stack_restack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                operation_id,
                job(),
                canonical,
                &context,
            )
        })
        .await
}

pub async fn restore_backup(
    session: &DashboardSession,
    path: PathBuf,
    operation_id: String,
) -> Result<StackBackupRestore> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_commands::restore_stack_backup_impl(scope, operation_id, job(), &context, None)
        })
        .await
}

pub async fn adopt_candidate(
    session: &DashboardSession,
    path: PathBuf,
    candidate_id: String,
) -> Result<Stack> {
    let store = session.store();
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            stack_commands::adopt_stack_candidate_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                candidate_id,
                None,
                canonical,
                &context,
            )
        })
        .await
}

pub async fn rename_stack(
    session: &DashboardSession,
    path: PathBuf,
    stack: Stack,
    name: String,
) -> Result<Stack> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            stack_commands::rename_stack_impl(&STACK_SERVICES, store, stack, name, canonical)
        })
        .await
}

pub async fn create_named_stack(
    session: &DashboardSession,
    path: PathBuf,
    name: String,
    trunk_branch: String,
    initial_branch: String,
) -> Result<Stack> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            stack_commands::create_named_stack_impl(
                &STACK_SERVICES,
                store,
                canonical,
                name,
                trunk_branch,
                initial_branch,
                &context,
            )
        })
        .await
}

pub async fn read_import_offers(
    session: &DashboardSession,
    path: PathBuf,
) -> Result<Vec<StackImportOffer>> {
    let store = session.store();
    let identity = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    run_blocking(STACK_IMPORT_READ, move || {
        let mut offers = Vec::new();
        for tool in IMPORT_TOOLS {
            let preview = stack_commands::preview_stack_import_impl(
                &STACK_SERVICES,
                std::sync::Arc::clone(&store),
                repo_path.clone(),
                tool,
                identity.clone(),
            )?;
            offers.extend(preview.map(|preview| StackImportOffer { tool, preview }));
        }
        Ok(offers)
    })
    .await
}

pub async fn confirm_import(
    session: &DashboardSession,
    path: PathBuf,
    tool: ForeignStackTool,
    preview: StackImportPreview,
) -> Result<StackImportOutcome> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            let choices = preview.membership_choices.clone();
            stack_commands::confirm_stack_import_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                tool,
                preview,
                choices,
                ImportProviderObservations { observations: Vec::new(), issues: Vec::new() },
                None,
            )
        })
        .await
}
