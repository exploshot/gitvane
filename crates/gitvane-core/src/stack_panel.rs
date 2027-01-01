use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::{ConflictAgentRefusal, Error, Result, StackRejection};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{
    ForeignStackTool, JobId, Stack, StackBackupRestore, StackBranchSummary, StackCheckoutRefresh,
    StackDiscoveryState, StackImportOutcome, StackImportPreview, StackListing, StackMergeDetection,
    StackMergeProviderHint, StackOperation, StackPreview, StackReconciliation, StackRestorePoint,
    StackSubmissionPreview, StackSubmissionPreviewRequest, StackSubmissionReceipt,
};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::conflict_agent::ConflictAgentAdmission;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;

use crate::cli_provider::LinkedAccountLookup;
use crate::conflict_agent;
use crate::remote_stacks::{
    ProviderTokenResolver, RemoteStackReadout, bind_cached_pull_requests, linked_provider,
    read_cached_open_pull_requests, read_remote_stacks,
};
use crate::stack_commands::{
    self, AdoptedRewrite, ReparentStackPlan, STACK_SERVICES, StackExecutionScope,
};
use crate::stack_land::{
    self, RememberedLanding, StackLandApproval, StackLandOffer, StackLandPreview, StackLandRun,
    StackLandStop,
};
use crate::stack_plan;
use crate::stack_provider_binding;
use crate::stack_submission::ConfirmedSubmission;
use crate::stack_submission::{self, SubmissionProvider};
use crate::stack_submission_session::{
    self, CredentialWarningSink, LinkedSubmissionProvider, find_uncertain_submission,
    provider_first_credentials, recovery_credentials,
};
use providers::contract::dto::ChangeRequest;

const STACK_PANEL_READ: &str = "stack_panel_read";
const STACK_IMPORT_READ: &str = "stack_import_read";
const STACK_PLAN_DRAFT: &str = "stack_plan_draft";
const IMPORT_TOOLS: [ForeignStackTool; 3] =
    [ForeignStackTool::GhStack, ForeignStackTool::Graphite, ForeignStackTool::GitButler];
const STACK_PANEL_JOB_KEY: &str = "gitvane-stack-panel";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackPanelData {
    pub listing: StackListing,
    pub operations: Vec<StackOperation>,
    pub recoverable_operations: Vec<StackOperation>,
    pub latest_operation: Option<StackOperation>,
    pub selected: Option<Stack>,
    pub summaries: Vec<StackBranchSummary>,
    pub reconciliations: Vec<StackReconciliation>,
    pub restore_points: Vec<StackRestorePoint>,
    pub remote: RemoteStackReadout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackImportOffer {
    pub tool: ForeignStackTool,
    pub preview: StackImportPreview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackImportUnsupported {
    pub tool: ForeignStackTool,
    pub found: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackImportReadout {
    pub offers: Vec<StackImportOffer>,
    pub unsupported: Vec<StackImportUnsupported>,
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

async fn read_recoverable_operations(
    store: &store::SqlStore,
    identity: PathBuf,
    path: PathBuf,
    incomplete: &[StackOperation],
) -> Result<Vec<StackOperation>> {
    let candidates = stack_commands::list_recoverable_stack_operation_candidates_impl(
        &STACK_SERVICES,
        store,
        identity,
    )
    .await?;
    let recoverable = run_blocking(STACK_PANEL_READ, move || {
        stack_commands::filter_recoverable_stack_operations_impl(&path, candidates)
    })
    .await?;
    Ok(recoverable
        .into_iter()
        .filter(|operation| !incomplete.iter().any(|open| open.id == operation.id))
        .collect())
}

async fn read_latest_operation(
    store: &store::SqlStore,
    identity: PathBuf,
    stack_id: &str,
) -> Result<Option<StackOperation>> {
    let repository_identity = stack_commands::path_to_utf8_owned(&identity)?;
    let ids =
        store.list_stack_operation_ids_for_stack(stack_id.to_owned(), repository_identity).await?;
    match ids.first() {
        Some(id) => stack_commands::get_stack_operation_impl(
            &STACK_SERVICES,
            store,
            identity,
            id.as_str().to_owned(),
        )
        .await
        .map(Some)
        .or_else(pruned_operation_absent),
        None => Ok(None),
    }
}

pub fn pruned_operation_absent<T>(error: Error) -> Result<Option<T>> {
    match error {
        Error::RecordNotFound { table: store::STACK_OPERATION_TABLE, .. } => Ok(None),
        other => Err(other),
    }
}

pub async fn read_stack_listing(session: &DashboardSession, path: PathBuf) -> Result<StackListing> {
    let identity = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    stack_commands::list_stacks_for_repository_impl(
        &STACK_SERVICES,
        &session.store(),
        identity,
        repo_path,
    )
    .await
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
    let recoverable_operations = match listing.discovery_state {
        StackDiscoveryState::Available => {
            read_recoverable_operations(&store, identity.clone(), path.clone(), &operations).await?
        }
        StackDiscoveryState::RepositoryUnavailable => Vec::new(),
    };
    let cached = match listing.discovery_state {
        StackDiscoveryState::Available => {
            Some(read_cached_open_pull_requests(&store, path.clone()).await)
        }
        StackDiscoveryState::RepositoryUnavailable => None,
    };
    let remote = match &cached {
        Some(cached) => read_remote_stacks(cached, &listing),
        None => RemoteStackReadout::default(),
    };
    let Some(mut selected) = selected_stack(&listing, wanted.as_deref()).cloned() else {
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
            recoverable_operations,
            latest_operation: None,
            selected: None,
            summaries: Vec::new(),
            reconciliations: Vec::new(),
            restore_points,
            remote,
        });
    };
    if let Some(Ok(cached)) = &cached {
        bind_cached_pull_requests(&mut selected, cached);
    }
    let latest_operation =
        read_latest_operation(&store, identity.clone(), selected.id.as_str()).await?;
    let reading = selected.clone();
    let reading_store = std::sync::Arc::clone(&store);
    let (mut summaries, reconciliations, restore_points) =
        run_blocking(STACK_PANEL_READ, move || {
            let summaries = workspace_runtime::jujutsu::with_own_head(
                std::path::Path::new(&repo_path),
                || engine_git::read_stack_branch_summaries(&repo_path, &reading),
            )?;
            let reconciliations =
                stack_commands::reconcile_stack_impl(repo_path.clone(), reading.clone(), identity)?;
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
        recoverable_operations,
        latest_operation,
        selected: Some(selected),
        summaries,
        reconciliations,
        restore_points,
        remote,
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
    let data_dir = workspace_runtime::app_data::app_data_dir()?;
    run_blocking(STACK_PANEL_READ, move || {
        stack_commands::preview_stack_subtree_restack_impl(
            repo_path,
            stack,
            identity,
            &data_dir,
            root_branch,
        )
    })
    .await
}

macro_rules! stack_scope_mutation_commands {
    ($(pub async fn $name:ident($($arg:ident: $arg_ty:ty),* $(,)?)
        -> $ret:ty, $interruption:expr => $impl_fn:ident($($extra:expr),* $(,)?);)+) => {
        $(pub async fn $name(
            session: &DashboardSession,
            path: PathBuf,
            $($arg: $arg_ty),*
        ) -> $ret {
            let store = session.store();
            session
                .stack_mutation(path, $interruption, move |canonical, context| {
                    let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
                    stack_commands::$impl_fn(scope, $($extra),*, &context)
                })
                .await
        })+
    };
}

stack_scope_mutation_commands! {
    pub async fn apply_restack(
        stack: Stack,
        preview: StackPreview,
    ) -> Result<StackOperation>, MutationInterruption::ResumableAtSafePoint =>
        apply_stack_restack_impl(stack, preview, job(), stack_commands::NODE_BOUNDARY_CANCELLATION);
}

stack_scope_mutation_commands! {
    pub async fn continue_restack(
        operation_id: String,
        branch_name: String,
    ) -> Result<StackOperation>, MutationInterruption::Unsupported =>
        continue_stack_restack_impl(operation_id, branch_name, job());
}

pub async fn accept_conflict_agent(
    session: &DashboardSession,
    path: PathBuf,
    operation_id: String,
    branch_name: String,
    run_id: AgentRunId,
) -> Result<()> {
    let scope = session.repository_scope();
    let repository = ConflictAgentAdmission::new(Arc::clone(&scope), scope.admit(&path)?)?;
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            if canonical.to_str() != Some(repository.canonical()?) {
                return Err(Error::ConflictAgentRefused {
                    reason: ConflictAgentRefusal::Unavailable,
                });
            }
            crate::stack_journal::block_on(conflict_agent::accept_stored(
                store.as_ref(),
                &repository,
                operation_id,
                branch_name,
                run_id,
                true,
            ))
        })
        .await
}

stack_scope_mutation_commands! {
    pub async fn skip_restack_node(
        operation_id: String,
        branch_name: String,
    ) -> Result<StackOperation>, MutationInterruption::Unsupported =>
        skip_stack_restack_node_impl(operation_id, branch_name, job());
}

macro_rules! stack_repo_mutation_commands {
    ($(pub async fn $name:ident($($arg:ident: $arg_ty:ty),* $(,)?)
        -> $ret:ty => $impl_fn:ident($($extra:expr),* $(,)?);)+) => {
        $(pub async fn $name(
            session: &DashboardSession,
            path: PathBuf,
            $($arg: $arg_ty),*
        ) -> $ret {
            let store = session.store();
            let repo_path = stack_commands::path_to_utf8_owned(&path)?;
            session
                .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
                    stack_commands::$impl_fn(
                        &STACK_SERVICES,
                        store,
                        repo_path,
                        $($extra),*,
                        canonical,
                        &context,
                    )
                })
                .await
        })+
    };
}

stack_repo_mutation_commands! {
    pub async fn abort_restack(operation_id: String) -> Result<StackOperation> =>
        abort_stack_restack_impl(operation_id, job());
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

stack_repo_mutation_commands! {
    pub async fn refresh_checkouts(operation_id: String) -> Result<StackCheckoutRefresh> =>
        refresh_stack_restore_checkouts_impl(operation_id, job());

    pub async fn adopt_candidate(
        candidate_id: String,
        into_stack_id: Option<String>,
    ) -> Result<Stack> => adopt_stack_candidate_impl(stack_commands::StackAdoptionRequest {
        candidate_id,
        into_stack_id,
        trunk_branch: None,
    });

    pub async fn update_stack(stack: Stack) -> Result<Stack> => update_stack_impl(stack);
}

pub async fn adopt_rewritten(
    session: &DashboardSession,
    path: PathBuf,
    stack: Stack,
    rewrites: Vec<AdoptedRewrite>,
) -> Result<Stack> {
    let store = session.store();
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            stack_commands::sync_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack,
                &rewrites,
                canonical,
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

pub async fn load_stack_plan(
    session: &DashboardSession,
    path: PathBuf,
) -> Result<Option<store::StackPlanDraft>> {
    let store = session.store();
    let identity = plan_repository_identity(session, &path)?;
    run_blocking(STACK_PLAN_DRAFT, move || store::load_stack_plan_draft(&store, &identity)).await
}

pub async fn save_stack_plan(
    session: &DashboardSession,
    path: PathBuf,
    draft: store::StackPlanDraft,
) -> Result<()> {
    let store = session.store();
    let identity = plan_repository_identity(session, &path)?;
    run_blocking(STACK_PLAN_DRAFT, move || store::save_stack_plan_draft(&store, &identity, &draft))
        .await
}

pub async fn discard_stack_plan(session: &DashboardSession, path: PathBuf) -> Result<bool> {
    let store = session.store();
    let identity = plan_repository_identity(session, &path)?;
    run_blocking(STACK_PLAN_DRAFT, move || store::discard_stack_plan_draft(&store, &identity)).await
}

pub async fn create_stack_from_plan(session: &DashboardSession, path: PathBuf) -> Result<Stack> {
    let store = session.store();
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            stack_plan::create_stack_from_plan_impl(&STACK_SERVICES, store, canonical)
        })
        .await
}

fn plan_repository_identity(session: &DashboardSession, path: &std::path::Path) -> Result<String> {
    stack_commands::path_to_utf8_owned(&session.stack_identity(path)?)
}

pub async fn read_import_offers(
    session: &DashboardSession,
    path: PathBuf,
) -> Result<StackImportReadout> {
    let store = session.store();
    let identity = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    run_blocking(STACK_IMPORT_READ, move || {
        let mut offers = Vec::new();
        let mut unsupported = Vec::new();
        for tool in IMPORT_TOOLS {
            let preview = stack_commands::preview_stack_import_impl(
                &STACK_SERVICES,
                std::sync::Arc::clone(&store),
                repo_path.clone(),
                tool,
                identity.clone(),
            );
            match preview {
                Ok(preview) => {
                    offers.extend(preview.map(|preview| StackImportOffer { tool, preview }))
                }
                Err(Error::Stack {
                    reason: StackRejection::ForeignSchemaUnsupported { found, .. },
                }) => unsupported.push(StackImportUnsupported { tool, found }),
                Err(error) => return Err(error),
            }
        }
        Ok(StackImportReadout { offers, unsupported })
    })
    .await
}

pub async fn confirm_import(
    session: &DashboardSession,
    path: PathBuf,
    tool: ForeignStackTool,
    preview: StackImportPreview,
    warnings: CredentialWarningSink,
) -> Result<StackImportOutcome> {
    let store = session.store();
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    let provider = linked_provider(session, path.clone(), Arc::clone(&warnings)).await;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
            stack_provider_binding::confirm_import_and_bind_impl(
                scope,
                tool,
                preview,
                provider.as_deref(),
                &repo_path,
                &warnings,
            )
        })
        .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackUpstreamMergeBanner {
    pub plan: ReparentStackPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackUpstreamMergeCheck {
    pub banner: Option<StackUpstreamMergeBanner>,
    pub incomplete: bool,
}

fn branch_tip_map(summaries: &[StackBranchSummary]) -> BTreeMap<String, String> {
    let mut tips = BTreeMap::new();
    for summary in summaries {
        if let Some(tip) = &summary.tip_oid {
            tips.insert(summary.branch_name.clone(), tip.clone());
        }
        if let Some(tip) = &summary.parent_tip_oid {
            tips.entry(summary.parent_branch.clone()).or_insert_with(|| tip.clone());
        }
    }
    tips
}

pub async fn check_upstream_merges(
    session: &DashboardSession,
    path: PathBuf,
    stacks: Vec<Stack>,
    summaries: Vec<StackBranchSummary>,
    scan: std::ops::Range<usize>,
) -> Result<StackUpstreamMergeCheck> {
    session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        let branch_tips = branch_tip_map(&summaries);
        let mut unresolved_edges = 0;
        let mut probes = Vec::new();
        for stack in &stacks {
            let scan = stack_commands::scan_stack_upstream_merges(stack, &branch_tips);
            unresolved_edges += scan.unresolved_edges;
            probes.extend(scan.probes.into_iter().map(|probe| (stack.id.as_str(), probe)));
        }
        let mut incomplete = unresolved_edges > 0 || probes.len() > scan.end;
        for (stack_id, probe) in probes.into_iter().skip(scan.start).take(scan.len()) {
            let detection = stack_commands::detect_stack_merge_impl(
                repo_path.clone(),
                probe.parent_tip_oid.clone(),
                probe.fork_oid.clone(),
                probe.upstream_tip_oid.clone(),
                StackMergeProviderHint::Unknown,
            )?;
            if detection == StackMergeDetection::NotMerged {
                continue;
            }
            incomplete =
                incomplete || matches!(detection, StackMergeDetection::PartiallyMerged { .. });
            return Ok(StackUpstreamMergeCheck {
                banner: Some(StackUpstreamMergeBanner {
                    plan: ReparentStackPlan {
                        stack_id: stack_id.to_owned(),
                        edge: probe.edge,
                        upstream_branch: probe.upstream_branch,
                        recorded_parent_tip_oid: probe.parent_tip_oid,
                        detection,
                    },
                }),
                incomplete,
            });
        }
        Ok(StackUpstreamMergeCheck { banner: None, incomplete })
    })
    .await
}

pub async fn reparent_onto_upstream(
    session: &DashboardSession,
    path: PathBuf,
    plan: ReparentStackPlan,
) -> Result<Stack> {
    let store = session.store();
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, _| {
            stack_commands::reparent_stack_onto_merged_upstream_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                repo_path,
                plan,
                None,
            )
        })
        .await
}

async fn linked_account_lookup(
    session: &DashboardSession,
    path: PathBuf,
) -> Result<LinkedAccountLookup> {
    let sql = session.store();
    let common = session.stack_identity(&path)?;
    let found = session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            stack_submission_session::find_linked_account_blocking(&sql, &canonical, &common)
        })
        .await?;
    Ok(found.lookup)
}

async fn submission_route(
    session: &DashboardSession,
    path: PathBuf,
    warnings: CredentialWarningSink,
) -> Result<(Arc<dyn SubmissionProvider>, Arc<dyn engine_git::RepositoryCredentials>)> {
    let store = session.store();
    let linked = linked_account_lookup(session, path.clone()).await?.into_linked()?;
    let credentials = provider_first_credentials(&store, &path, &linked.profile)?;
    let provider = LinkedSubmissionProvider::open(linked, &store, None, warnings).await?;
    Ok((provider, credentials))
}

pub(crate) async fn find_submission_provider(
    session: &DashboardSession,
    path: PathBuf,
    provider_token: ProviderTokenResolver,
    warnings: CredentialWarningSink,
) -> Result<Option<Arc<dyn SubmissionProvider>>> {
    match linked_account_lookup(session, path).await? {
        LinkedAccountLookup::Linked(linked) => {
            let token = provider_token(&linked.profile)?;
            Ok(Some(
                LinkedSubmissionProvider::open(*linked, &session.store(), token, warnings).await?,
            ))
        }
        LinkedAccountLookup::NoProviderAccount | LinkedAccountLookup::NoRepositoryBinding => {
            Ok(None)
        }
    }
}

pub async fn preview_submission(
    session: &DashboardSession,
    path: PathBuf,
    stack_id: String,
    root_branch: Option<String>,
    warnings: CredentialWarningSink,
) -> Result<StackSubmissionPreview> {
    let store = session.store();
    let (provider, credentials) = submission_route(session, path.clone(), warnings).await?;
    let canonical = session.stack_identity(&path)?;
    let repo_path = stack_commands::path_to_utf8_owned(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        stack_submission::preview_stack_submission_impl(
            &store,
            provider.as_ref(),
            credentials.as_ref(),
            &canonical,
            StackSubmissionPreviewRequest {
                root_branch,
                repo_path,
                stack_id: shared_types::StackId::new(stack_id),
            },
        )
    })
    .await
}

pub async fn confirm_submission(
    session: &DashboardSession,
    path: PathBuf,
    submission: ConfirmedSubmission,
    warnings: CredentialWarningSink,
) -> Result<StackSubmissionReceipt> {
    let store = session.store();
    let (provider, credentials) = submission_route(session, path.clone(), warnings).await?;
    session
        .stack_mutation(
            path,
            MutationInterruption::ResumableAtSafePoint,
            move |canonical, context| {
                stack_submission::confirm_stack_submission_impl(
                    &canonical,
                    store,
                    provider,
                    credentials,
                    submission,
                    job(),
                    &context,
                )
            },
        )
        .await
}

pub async fn preview_land(
    session: &DashboardSession,
    path: PathBuf,
    stack_id: String,
    warnings: CredentialWarningSink,
) -> Result<StackLandOffer> {
    let store = session.store();
    let (provider, _) = submission_route(session, path.clone(), warnings).await?;
    let identity = session.stack_identity(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        let preview = stack_land::preview_stack_land_impl(
            &store,
            provider.as_ref(),
            &identity,
            &path,
            &stack_id,
        )?;
        let rehearsal = stack_land::rehearse_stack_land_impl(
            &store,
            provider.as_ref(),
            &identity,
            &path,
            &preview,
        )?;
        Ok(StackLandOffer { preview, rehearsal })
    })
    .await
}

pub async fn read_land_layer(
    session: &DashboardSession,
    path: PathBuf,
    preview: StackLandPreview,
    number: u64,
    warnings: CredentialWarningSink,
) -> Result<ChangeRequest> {
    let store = session.store();
    let (provider, _) = submission_route(session, path.clone(), warnings).await?;
    let identity = session.stack_identity(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        stack_land::read_land_layer_impl(
            &store,
            provider.as_ref(),
            &identity,
            &path,
            &preview,
            number,
        )
    })
    .await
}

pub async fn recall_landings(
    session: &DashboardSession,
    path: PathBuf,
    warnings: CredentialWarningSink,
) -> Result<Vec<RememberedLanding>> {
    let store = session.store();
    let identity = session.stack_identity(&path)?;
    let reading = Arc::clone(&store);
    let stored = run_blocking(STACK_PANEL_READ, move || {
        stack_land::remembered_stack_landings(&reading, &identity)
    })
    .await?;
    if stored.is_empty() {
        return Ok(Vec::new());
    }
    let route = submission_route(session, path, warnings).await;
    run_blocking(STACK_PANEL_READ, move || {
        let ask = |approval: &StackLandApproval| match &route {
            Ok((provider, _)) => {
                stack_land::recall_stack_landing_impl(&store, provider.as_ref(), approval)
                    .map_err(|error| error.to_string())
            }
            Err(error) => Err(error.to_string()),
        };
        Ok(stored
            .into_iter()
            .map(|(stack_id, approval)| RememberedLanding {
                stack_id,
                state: approval.and_then(|approval| ask(&approval)),
            })
            .collect())
    })
    .await
}

pub async fn forget_landing(
    session: &DashboardSession,
    path: PathBuf,
    stack_id: String,
) -> Result<()> {
    let store = session.store();
    let identity = session.stack_identity(&path)?;
    run_blocking(STACK_PANEL_READ, move || {
        stack_land::forget_stack_landing_impl(&store, &identity, &stack_id)
    })
    .await
}

pub async fn land_stack(
    session: &DashboardSession,
    path: PathBuf,
    offer: StackLandOffer,
    stop: StackLandStop,
    warnings: CredentialWarningSink,
) -> Result<StackLandRun> {
    let store = session.store();
    let (provider, _) = submission_route(session, path.clone(), warnings).await?;
    let identity = session.stack_identity(&path)?;
    session
        .stack_mutation(
            path,
            MutationInterruption::ResumableAtSafePoint,
            move |canonical, context| {
                context.checkpoint()?;
                stack_land::confirm_rehearsed_stack_land_impl(
                    store,
                    provider.as_ref(),
                    &identity,
                    &canonical,
                    offer,
                    &stop,
                )
            },
        )
        .await
}

pub async fn continue_land(
    session: &DashboardSession,
    path: PathBuf,
    approval: StackLandApproval,
    stop: StackLandStop,
    warnings: CredentialWarningSink,
) -> Result<StackLandRun> {
    let store = session.store();
    let (provider, _) = submission_route(session, path.clone(), warnings).await?;
    let identity = session.stack_identity(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            stack_land::recover_stack_land_impl(
                store,
                provider.as_ref(),
                &identity,
                &canonical,
                approval,
                &stop,
            )
        })
        .await
}

pub async fn mark_layer_merged(
    session: &DashboardSession,
    path: PathBuf,
    stack_id: String,
    branch_name: String,
    warnings: CredentialWarningSink,
) -> Result<Stack> {
    let store = session.store();
    let (provider, _) = submission_route(session, path.clone(), warnings).await?;
    let identity = session.stack_identity(&path)?;
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            let repo_path = stack_commands::path_to_utf8_owned(&canonical)?;
            stack_commands::mark_stack_layer_merged_impl(
                &STACK_SERVICES,
                store,
                provider.as_ref(),
                (repo_path, identity),
                (stack_id, branch_name),
                canonical,
                &context,
            )
        })
        .await
}

pub async fn recover_submission(
    session: &DashboardSession,
    path: PathBuf,
    stack_id: String,
    warnings: CredentialWarningSink,
) -> Result<()> {
    let store = session.store();
    let canonical = session.stack_identity(&path)?;
    let uncertain = find_uncertain_submission(&store, canonical, &stack_id).await?;
    let (credentials, provider) = if uncertain.needs_provider()? {
        let (provider, credentials) = submission_route(session, path.clone(), warnings).await?;
        (credentials, Some(provider))
    } else {
        let lookup = linked_account_lookup(session, path.clone()).await?;
        (recovery_credentials(lookup, &store, &path)?, None)
    };
    let source = credentials.for_repository(&path, Arc::default());
    session
        .stack_mutation(path, MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            stack_submission_session::recover_submission_step(
                &store,
                &canonical,
                &uncertain.operation_id,
                source.as_ref(),
                provider.as_deref(),
            )
        })
        .await?;
    Ok(())
}
