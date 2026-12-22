use super::*;
use crate::views::{render_table, sanitize};
use gitvane_core::cli_provider::HeadlessConnection;
use gitvane_core::stack_import_binding::{
    ImportProviderFuture, StackImportProviderAccount, StackImportProviderRepository,
    StackImportProviderSource, import_provider_observations,
};
use gitvane_core::stack_submission::SubmissionConnection;
use providers::contract::dto::ChangeRequest;
use providers::contract::identity::{RepositoryIdentity, RepositoryLocator};
use providers::transport::SpendCaller;
use providers::transport::origin::InstanceOrigin;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_types::{
    DroppedEntityChange, ForeignStackTool, StackBackupRestore, StackBranchSummary,
    StackCheckoutRefresh, StackEdge, StackImportOutcome, StackImportPreview, StackMembershipChoice,
    StackMergeDetection, StackMergeProviderHint, StackNavigationView, StackProvenance,
    StackProviderProjection, WorktreeOverlapReport,
};

const OVERLAPS_COMMAND: &str = "stack.overlaps";
const REVISION_COMMAND: &str = "stack.revision";
const DROPPED_LIST_COMMAND: &str = "stack.dropped.list";
const DROPPED_REVIEWED_COMMAND: &str = "stack.dropped.reviewed";
const BRANCHES_COMMAND: &str = "stack.branches";
const OPERATION_COMMAND: &str = "stack.operation";
const INCOMPLETE_COMMAND: &str = "stack.incomplete";
const RECOVERABLE_COMMAND: &str = "stack.recoverable";
const IMPORT_PREVIEW_COMMAND: &str = "stack.import-preview";
const IMPORT_COMMAND: &str = "stack.import";
const PROJECTION_COMMAND: &str = "stack.projection";
const NAVIGATION_COMMAND: &str = "stack.navigation";
const DETECT_MERGE_COMMAND: &str = "stack.detect-merge";
const REPARENT_COMMAND: &str = "stack.reparent";
const REFRESH_RESTORE_COMMAND: &str = "stack.refresh-restore";
const RESTORE_BACKUP_COMMAND: &str = "stack.restore-backup";
const TOKEN_VERSION: u32 = 1;
const IMPORT_TOKEN_VERSION: u32 = 3;
const PREVIEW_DIGEST_TIMESTAMP: i64 = 0;
const INVALID_CONFIRMATION: &str = "invalid stack recovery confirmation token";
const STALE_CONFIRMATION: &str = "stack recovery confirmation no longer matches the repository";
const INVALID_EDGE: &str = "invalid stack edge JSON";
const INVALID_CHOICES: &str = "invalid stack membership choices JSON";
const RESTORE_POINT_MISSING: &str = "stack restore point is unavailable";
const RESTORE_POINT_REFUSED: &str = "stack restore point is not restorable";
const CONFIRMATION_LABEL: &str = "Confirmation token: ";
const IMPORT_SESSION_UNAVAILABLE: &str = "provider session is unavailable for import";
const GH_STACK_TOOL_LABEL: &str = "gh-stack";
const GRAPHITE_TOOL_LABEL: &str = "graphite";
const GIT_BUTLER_TOOL_LABEL: &str = "git-butler";

struct CliImportSource {
    accounts: Vec<CliImportAccount>,
}

struct CliImportAccount {
    account: StackImportProviderAccount,
    session: ImportSession,
}

enum ImportSession {
    Available(Arc<HeadlessConnection>),
    Unavailable,
}

impl CliImportSource {
    async fn open(store: &Arc<store::SqlStore>) -> Result<Self, Failure> {
        let profiles = store::list_provider_profiles(store)?;
        let mut accounts = Vec::new();
        for profile in profiles.profiles {
            let scope = gitvane_core::provider_commands::profile_scope(&profile)?;
            let identity = gitvane_core::provider_adapter::scope_identity(&scope)?;
            let record = store
                .find_provider_account_by_natural_key(
                    identity.provider_kind,
                    identity.host,
                    identity.origin.canonical(),
                    identity.remote_account_id,
                )
                .await?;
            let origin = InstanceOrigin::parse(&profile.account.web_origin)?;
            let session = match &record {
                Some(_) => {
                    match HeadlessConnection::connect(store, &profile, None, SpendCaller::Cli) {
                        Ok(connection) => ImportSession::Available(Arc::new(connection)),
                        Err(_) => ImportSession::Unavailable,
                    }
                }
                None => ImportSession::Unavailable,
            };
            accounts.push(CliImportAccount {
                account: StackImportProviderAccount {
                    connection_id: profile.account.connection_id,
                    provider: profile.account.kind,
                    account_id: record
                        .map_or_else(String::new, |record| record.id.as_str().to_owned()),
                    host: origin.host().to_owned(),
                    origin_port: origin.port(),
                },
                session,
            });
        }
        Ok(Self { accounts })
    }

    fn connection(&self, connection_id: &str) -> shared_errors::Result<&HeadlessConnection> {
        match self.accounts.iter().find(|entry| entry.account.connection_id == connection_id) {
            Some(CliImportAccount { session: ImportSession::Available(connection), .. }) => {
                Ok(connection.as_ref())
            }
            Some(entry) => {
                Err(Error::MissingCredential { host: entry.account.host.clone(), username: None })
            }
            None => Err(Error::RecordNotFound {
                table: store::PROVIDER_ACCOUNT_TABLE,
                detail: IMPORT_SESSION_UNAVAILABLE.to_owned(),
            }),
        }
    }
}

impl StackImportProviderSource for CliImportSource {
    fn accounts(&self) -> ImportProviderFuture<'_, Vec<StackImportProviderAccount>> {
        Box::pin(
            async move { Ok(self.accounts.iter().map(|entry| entry.account.clone()).collect()) },
        )
    }

    fn repository<'a>(
        &'a self,
        connection_id: &'a str,
        locator: &'a RepositoryLocator,
    ) -> ImportProviderFuture<'a, StackImportProviderRepository> {
        Box::pin(async move {
            let adapter = self.connection(connection_id)?.adapter();
            let summary = adapter.repository(locator).await?;
            let identity = RepositoryIdentity::new(
                adapter.scope().clone(),
                summary.remote_id.clone(),
                locator.clone(),
            );
            Ok(StackImportProviderRepository { identity, summary })
        })
    }

    fn request<'a>(
        &'a self,
        connection_id: &'a str,
        identity: &'a RepositoryIdentity,
        number: u64,
    ) -> ImportProviderFuture<'a, ChangeRequest> {
        Box::pin(async move {
            self.connection(connection_id)?.adapter().request(identity, number).await
        })
    }
}

#[derive(Serialize)]
#[serde(
    tag = "operation",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum RecoveryResult {
    Overlaps(WorktreeOverlapReport),
    Revision(i64),
    DroppedList(Vec<DroppedEntityChange>),
    DroppedReviewed(bool),
    Branches(Vec<StackBranchSummary>),
    Operation(StackOperation),
    Incomplete(Vec<StackOperation>),
    Recoverable(Vec<StackOperation>),
    ImportPreview { preview: Option<StackImportPreview>, confirmation_token: Option<String> },
    Import(StackImportOutcome),
    Projection(StackProviderProjection),
    Navigation(StackNavigationView),
    DetectMerge(StackMergeDetection),
    ReparentPreview { detection: StackMergeDetection, confirmation_token: String },
    Reparent(Stack),
    RefreshRestore(StackCheckoutRefresh),
    RestoreBackupPreview { point: StackRestorePoint, confirmation_token: String },
    RestoreBackup(StackBackupRestore),
}

#[derive(Serialize, Deserialize)]
struct ImportConfirmation {
    version: u32,
    tool: ForeignStackTool,
    store_revision: i64,
    preview_digest: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct ReparentConfirmation {
    version: u32,
    repository_identity: String,
    store_revision: i64,
    stack_id: String,
    edge: StackEdge,
    upstream_branch: String,
    recorded_parent_tip_oid: String,
    fork_oid: String,
    upstream_tip_oid: String,
    provider_hint: StackMergeProviderHint,
    detection: StackMergeDetection,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct RestoreConfirmation {
    version: u32,
    repository_identity: String,
    store_revision: i64,
    point: StackRestorePoint,
}

pub struct ReparentArgs {
    pub stack_id: String,
    pub edge: String,
    pub upstream_branch: String,
    pub recorded_parent_tip_oid: String,
    pub fork_oid: String,
    pub upstream_tip_oid: String,
    pub provider_hint: MergeHintArg,
    pub confirm: Option<String>,
}

fn encode<T: Serialize>(value: &T) -> Result<String, Failure> {
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).map_err(|error| Error::Validation {
        reason: format!("{INVALID_CONFIRMATION}: {error}"),
    })?))
}

fn preview_digest(
    repository_identity: &str,
    preview: &StackImportPreview,
) -> Result<String, Failure> {
    let mut stable = preview.clone();
    for stack in &mut stable.stacks {
        if let StackProvenance::Imported { record } = &mut stack.provenance {
            record.imported_at_unix_ms = PREVIEW_DIGEST_TIMESTAMP;
        }
    }
    let bytes = serde_json::to_vec(&stable).map_err(|error| Error::Validation {
        reason: format!("{INVALID_CONFIRMATION}: {error}"),
    })?;
    let mut digest = Sha256::new();
    digest.update(repository_identity.len().to_le_bytes());
    digest.update(repository_identity.as_bytes());
    digest.update(bytes);
    Ok(format!("{:x}", digest.finalize()))
}

fn decode<T: serde::de::DeserializeOwned>(token: &str) -> Result<T, Failure> {
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Validation { reason: INVALID_CONFIRMATION.to_owned() })?;
    if bytes.len() > SUBMIT_TOKEN_MAX_BYTES {
        return Err(Error::Validation { reason: INVALID_CONFIRMATION.to_owned() }.into());
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: INVALID_CONFIRMATION.to_owned() }.into())
}

fn stale() -> Failure {
    stale_error().into()
}

fn stale_error() -> Error {
    Error::Validation { reason: STALE_CONFIRMATION.to_owned() }
}

fn stale_import(tool: ForeignStackTool) -> Failure {
    let label = match tool {
        ForeignStackTool::GhStack => GH_STACK_TOOL_LABEL,
        ForeignStackTool::Graphite => GRAPHITE_TOOL_LABEL,
        ForeignStackTool::GitButler => GIT_BUTLER_TOOL_LABEL,
    };
    Error::Stack { reason: StackRejection::ForeignStateChanged { tool: label.to_owned() } }.into()
}

fn identity(local: &Local) -> Result<String, Failure> {
    Ok(stack_commands::path_to_utf8_owned(&identity_path(local)?)?)
}

fn table<const N: usize>(title: &str, headers: [&str; N], rows: Vec<[String; N]>) -> String {
    render_table(title, headers, rows)
}

fn operations_text(title: &str, operations: &[StackOperation]) -> String {
    table(
        title,
        ["OPERATION", "STACK", "STATE"],
        operations
            .iter()
            .map(|operation| {
                [
                    sanitize(operation.id.as_str()),
                    sanitize(operation.stack_id.as_str()),
                    sanitize(&format!("{:?}", operation.state)),
                ]
            })
            .collect(),
    )
}

pub async fn overlaps(local: &Local) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let identity_path = identity_path(local)?;
    let store = open_store().await?;
    let listing = stack_commands::list_stacks_for_repository_impl(
        &STACK_SERVICES,
        &store,
        identity_path,
        path.clone(),
    )
    .await?;
    let report = blocking(move || {
        let worktrees = git_engine::list_worktrees(&path)?;
        workspace_runtime::overlap::OverlapIndex::default().assess_overlaps(
            &path,
            &worktrees,
            &listing.stacks,
        )
    })
    .await?;
    let text = views::stack::overlaps(&report);
    Output::new(OVERLAPS_COMMAND, &RecoveryResult::Overlaps(report), text)
}

pub async fn revision(local: &Local) -> Result<Output, Failure> {
    let store = open_store().await?;
    let revision = store.stack_revision(identity(local)?).await?;
    Output::new(
        REVISION_COMMAND,
        &RecoveryResult::Revision(revision),
        format!("stack revision {revision}\n"),
    )
}

pub async fn dropped(local: &Local, command: DroppedCommand) -> Result<Output, Failure> {
    match command {
        DroppedCommand::List { stack_id } => {
            let store = open_store().await?;
            let changes = store.list_dropped_entity_changes(identity(local)?, stack_id).await?;
            let rows = changes
                .iter()
                .map(|change| {
                    [
                        change.id.to_string(),
                        sanitize(&change.branch_name),
                        sanitize(&change.qualified_name),
                    ]
                })
                .collect();
            let text = table("Dropped entity changes", ["ID", "BRANCH", "ENTITY"], rows);
            Output::new(DROPPED_LIST_COMMAND, &RecoveryResult::DroppedList(changes), text)
        }
        DroppedCommand::Reviewed { stack_id, id } => {
            let store = open_store().await?;
            let repository_identity = identity(local)?;
            let reviewed = local
                .stack_mutation(MutationInterruption::Unsupported, move |_, _| {
                    gitvane_core::stack_journal::block_on(
                        stack_commands::mark_dropped_entity_change_reviewed_impl(
                            &store,
                            repository_identity,
                            stack_id,
                            id,
                        ),
                    )
                })
                .await?;
            Output::new(
                DROPPED_REVIEWED_COMMAND,
                &RecoveryResult::DroppedReviewed(reviewed),
                format!("dropped change {id} reviewed: {reviewed}\n"),
            )
        }
    }
}

pub async fn branches(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity_path(local)?, stack_id)
            .await?;
    let read_stack = stack.clone();
    let mut rows =
        blocking(move || stack_commands::read_stack_branch_summaries_impl(&path, &read_stack))
            .await?;
    stack_commands::read_stack_pull_request_facts(&store, &stack, &mut rows).await?;
    let text = table(
        "Stack branches",
        ["BRANCH", "AHEAD", "BEHIND"],
        rows.iter()
            .map(|row| match row.unavailable {
                Some(reason) => {
                    let unavailable = format!("{reason:?}");
                    [sanitize(&row.branch_name), unavailable.clone(), unavailable]
                }
                None => [sanitize(&row.branch_name), row.ahead.to_string(), row.behind.to_string()],
            })
            .collect(),
    );
    Output::new(BRANCHES_COMMAND, &RecoveryResult::Branches(rows), text)
}

pub async fn operation(local: &Local, operation_id: String) -> Result<Output, Failure> {
    let store = open_store().await?;
    let operation = stack_commands::get_stack_operation_impl(
        &STACK_SERVICES,
        &store,
        identity_path(local)?,
        operation_id,
    )
    .await?;
    let text = views::stack::operation(&operation);
    Output::new(OPERATION_COMMAND, &RecoveryResult::Operation(operation), text)
}

pub async fn incomplete(local: &Local) -> Result<Output, Failure> {
    let store = open_store().await?;
    let operations = stack_commands::list_incomplete_stack_operations_impl(
        &STACK_SERVICES,
        &store,
        identity_path(local)?,
    )
    .await?;
    let text = operations_text("Incomplete stack operations", &operations);
    Output::new(INCOMPLETE_COMMAND, &RecoveryResult::Incomplete(operations), text)
}

pub async fn recoverable(local: &Local) -> Result<Output, Failure> {
    let store = open_store().await?;
    let candidates = stack_commands::list_recoverable_stack_operation_candidates_impl(
        &STACK_SERVICES,
        &store,
        identity_path(local)?,
    )
    .await?;
    let path = local.path().to_path_buf();
    let operations = blocking(move || {
        stack_commands::filter_recoverable_stack_operations_impl(&path, candidates)
    })
    .await?;
    let text = operations_text("Recoverable stack operations", &operations);
    Output::new(RECOVERABLE_COMMAND, &RecoveryResult::Recoverable(operations), text)
}

pub async fn import_preview(local: &Local, tool: ForeignToolArg) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let repository_identity = identity(local)?;
    let identity_path = identity_path(local)?;
    let store = open_store().await?;
    let store_revision = store.stack_revision(repository_identity.clone()).await?;
    let tool = ForeignStackTool::from(tool);
    let preview = blocking(move || {
        stack_commands::preview_stack_import_impl(&STACK_SERVICES, store, path, tool, identity_path)
    })
    .await?;
    let confirmation_token = preview
        .as_ref()
        .map(|preview| {
            encode(&ImportConfirmation {
                version: IMPORT_TOKEN_VERSION,
                tool,
                store_revision,
                preview_digest: preview_digest(&repository_identity, preview)?,
            })
        })
        .transpose()?;
    let text = match (&preview, &confirmation_token) {
        (Some(preview), Some(token)) => format!(
            "{} imported stack(s), {} unimportable item(s)\n{CONFIRMATION_LABEL}{token}\n",
            preview.stacks.len(),
            preview.unimportable.len(),
        ),
        _ => "no foreign stack found\n".to_owned(),
    };
    Output::new(
        IMPORT_PREVIEW_COMMAND,
        &RecoveryResult::ImportPreview { preview, confirmation_token },
        text,
    )
}

pub async fn import(
    local: &Local,
    confirm: String,
    choices: Option<String>,
) -> Result<Output, Failure> {
    let confirmation: ImportConfirmation = decode(&confirm)?;
    if confirmation.version != IMPORT_TOKEN_VERSION {
        return Err(stale());
    }
    let store = open_store().await?;
    let path = repo_path_string(local)?;
    let tool = confirmation.tool;
    let preview_store = Arc::clone(&store);
    let identity_path = identity_path(local)?;
    let preview = blocking(move || {
        stack_commands::preview_stack_import_impl(
            &STACK_SERVICES,
            preview_store,
            path,
            tool,
            identity_path,
        )
    })
    .await?
    .ok_or_else(|| stale_import(tool))?;
    if preview_digest(&identity(local)?, &preview)? != confirmation.preview_digest {
        return Err(stale_import(tool));
    }
    if store.stack_revision(identity(local)?).await? != confirmation.store_revision {
        return Err(stale_import(tool));
    }
    let choices: Vec<StackMembershipChoice> = match choices {
        Some(choices) => serde_json::from_str(&choices)
            .map_err(|error| Error::Validation { reason: format!("{INVALID_CHOICES}: {error}") })?,
        None => preview.membership_choices.clone(),
    };
    let path = repo_path_string(local)?;
    let remotes = blocking(move || git_engine::list_remotes(&path)).await?;
    let source = if preview.binding_hints.is_empty() || remotes.is_empty() {
        CliImportSource { accounts: Vec::new() }
    } else {
        CliImportSource::open(&store).await?
    };
    let observations =
        import_provider_observations(&source, &remotes, confirmation.tool, &preview).await?;
    let outcome = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
            stack_commands::confirm_stack_import_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                confirmation.tool,
                preview,
                choices,
                observations,
                Some(confirmation.store_revision),
            )
        })
        .await?;
    let text = format!(
        "imported {} stack(s), rewrote {} stack(s)\n",
        outcome.imported_stacks.len(),
        outcome.rewritten_stacks.len()
    );
    Output::new(IMPORT_COMMAND, &RecoveryResult::Import(outcome), text)
}

pub async fn projection(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let identity_path = identity_path(local)?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity_path.clone(), stack_id)
            .await?;
    let projection = blocking(move || {
        stack_commands::get_stack_provider_projection_impl(
            &STACK_SERVICES,
            path,
            stack,
            identity_path,
        )
    })
    .await?;
    let text = format!(
        "stack {}: {} provider chain(s)\n",
        sanitize(projection.stack_id.as_str()),
        projection.native_chains.len()
    );
    Output::new(PROJECTION_COMMAND, &RecoveryResult::Projection(projection), text)
}

pub async fn navigation(
    local: &Local,
    stack_id: String,
    branch_name: String,
) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let identity_path = identity_path(local)?;
    let store = open_store().await?;
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity_path.clone(), stack_id)
            .await?;
    let view = blocking(move || {
        stack_commands::get_stack_navigation_view_impl(
            &STACK_SERVICES,
            path,
            stack,
            branch_name,
            identity_path,
        )
    })
    .await?;
    let text = format!(
        "stack {} branch {}: {} of {}\n",
        sanitize(view.stack_id.as_str()),
        sanitize(&view.branch_name),
        view.position.index,
        view.position.count
    );
    Output::new(NAVIGATION_COMMAND, &RecoveryResult::Navigation(view), text)
}

pub async fn detect_merge(
    local: &Local,
    parent_tip_oid: String,
    fork_oid: String,
    upstream_tip_oid: String,
    provider_hint: MergeHintArg,
) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let identity_path = identity_path(local)?;
    let detection = blocking(move || {
        stack_commands::detect_stack_merge_impl(
            &STACK_SERVICES,
            path,
            parent_tip_oid,
            fork_oid,
            upstream_tip_oid,
            provider_hint.into(),
            identity_path,
        )
    })
    .await?;
    let text = format!("merge detection: {detection:?}\n");
    Output::new(DETECT_MERGE_COMMAND, &RecoveryResult::DetectMerge(detection), text)
}

pub async fn reparent(local: &Local, args: ReparentArgs) -> Result<Output, Failure> {
    let edge: StackEdge = serde_json::from_str(&args.edge)
        .map_err(|error| Error::Validation { reason: format!("{INVALID_EDGE}: {error}") })?;
    let path = repo_path_string(local)?;
    let identity_path = identity_path(local)?;
    let parent_tip_oid = args.recorded_parent_tip_oid.clone();
    let fork_oid = args.fork_oid.clone();
    let upstream_tip_oid = args.upstream_tip_oid.clone();
    let provider_hint = StackMergeProviderHint::from(args.provider_hint);
    let detection = blocking(move || {
        stack_commands::detect_stack_merge_impl(
            &STACK_SERVICES,
            path,
            parent_tip_oid,
            fork_oid,
            upstream_tip_oid,
            provider_hint,
            identity_path,
        )
    })
    .await?;
    let store = open_store().await?;
    let current = ReparentConfirmation {
        version: TOKEN_VERSION,
        repository_identity: identity(local)?,
        store_revision: store.stack_revision(identity(local)?).await?,
        stack_id: args.stack_id.clone(),
        edge: edge.clone(),
        upstream_branch: args.upstream_branch.clone(),
        recorded_parent_tip_oid: args.recorded_parent_tip_oid.clone(),
        fork_oid: args.fork_oid,
        upstream_tip_oid: args.upstream_tip_oid,
        provider_hint,
        detection: detection.clone(),
    };
    let Some(confirm) = args.confirm else {
        let preview_store = Arc::clone(&store);
        let preview_path = repo_path_string(local)?;
        let preview_canonical = local.path().to_path_buf();
        let preview_stack_id = current.stack_id.clone();
        let preview_edge = edge.clone();
        let preview_upstream = current.upstream_branch.clone();
        let preview_parent_tip = current.recorded_parent_tip_oid.clone();
        let preview_detection = detection.clone();
        blocking(move || {
            stack_commands::preview_reparent_stack_onto_merged_upstream_impl(
                StackExecutionScope {
                    services: &STACK_SERVICES,
                    store: preview_store,
                    canonical: preview_canonical,
                },
                preview_path,
                stack_commands::ReparentStackPlan {
                    stack_id: preview_stack_id,
                    edge: preview_edge,
                    upstream_branch: preview_upstream,
                    recorded_parent_tip_oid: preview_parent_tip,
                    detection: preview_detection,
                },
            )
        })
        .await?;
        let token = encode(&current)?;
        let text = format!(
            "reparent {} -> {}: {detection:?}\n{CONFIRMATION_LABEL}{token}\n",
            sanitize(&edge.child_branch),
            sanitize(&args.upstream_branch)
        );
        return Output::new(
            REPARENT_COMMAND,
            &RecoveryResult::ReparentPreview { detection, confirmation_token: token },
            text,
        );
    };
    let supplied: ReparentConfirmation = decode(&confirm)?;
    if supplied != current {
        return Err(stale());
    }
    let repo_path = repo_path_string(local)?;
    let expected_revision = current.store_revision;
    let stack = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, _| {
            stack_commands::reparent_stack_onto_merged_upstream_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                repo_path,
                stack_commands::ReparentStackPlan {
                    stack_id: current.stack_id,
                    edge,
                    upstream_branch: current.upstream_branch,
                    recorded_parent_tip_oid: current.recorded_parent_tip_oid,
                    detection,
                },
                Some(expected_revision),
            )
        })
        .await?;
    let text = views::stack::show(&stack);
    Output::new(REPARENT_COMMAND, &RecoveryResult::Reparent(stack), text)
}

pub async fn refresh_restore(local: &Local, operation_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let job = stack_job_id();
    let refresh = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::refresh_stack_restore_checkouts_impl(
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
    let text = format!(
        "refreshed {} checkout(s) for operation {}\n",
        refresh.refreshed_checkouts.len(),
        sanitize(refresh.operation_id.as_str())
    );
    Output::new(REFRESH_RESTORE_COMMAND, &RecoveryResult::RefreshRestore(refresh), text)
}

pub async fn restore_backup(
    local: &Local,
    operation_id: String,
    confirm: Option<String>,
) -> Result<Output, Failure> {
    let path = repo_path_string(local)?;
    let store = open_store().await?;
    let reader = Arc::clone(&store);
    let point = blocking(move || {
        let points =
            stack_commands::list_stack_restore_points_impl(&STACK_SERVICES, &reader, &path)?;
        points.into_iter().find(|point| point.operation_id.as_str() == operation_id).ok_or_else(
            || Error::RecordNotFound {
                table: store::STACK_OPERATION_TABLE,
                detail: RESTORE_POINT_MISSING.to_owned(),
            },
        )
    })
    .await?;
    let repository_identity = identity(local)?;
    let current = RestoreConfirmation {
        version: TOKEN_VERSION,
        store_revision: store.stack_revision(repository_identity.clone()).await?,
        repository_identity,
        point,
    };
    let Some(confirm) = confirm else {
        if !matches!(&current.point.status, shared_types::StackRestorePointStatus::Restorable) {
            return Err(Error::Validation { reason: RESTORE_POINT_REFUSED.to_owned() }.into());
        }
        let token = encode(&current)?;
        let text = format!(
            "restore operation {}: {} branch(es)\n{CONFIRMATION_LABEL}{token}\n",
            sanitize(current.point.operation_id.as_str()),
            current.point.branches.len()
        );
        return Output::new(
            RESTORE_BACKUP_COMMAND,
            &RecoveryResult::RestoreBackupPreview {
                point: current.point,
                confirmation_token: token,
            },
            text,
        );
    };
    let supplied: RestoreConfirmation = decode(&confirm)?;
    if supplied != current {
        return Err(stale());
    }
    if !matches!(&current.point.status, shared_types::StackRestorePointStatus::Restorable) {
        return Err(stale());
    }
    repo_path_string(local)?;
    let operation_id = current.point.operation_id.as_str().to_owned();
    let expected_revision = current.store_revision;
    let job = stack_job_id();
    let restored = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::restore_stack_backup_impl(
                StackExecutionScope { services: &STACK_SERVICES, store, canonical },
                operation_id,
                job,
                &job_context,
                Some(expected_revision),
            )
        })
        .await?;
    let text = views::stack::restore(&restored);
    Output::new(RESTORE_BACKUP_COMMAND, &RecoveryResult::RestoreBackup(restored), text)
}
