use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Local;
use crate::views;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::{Subcommand, ValueEnum};
use gitvane_core::remote_stacks::{self, RemoteStack, RemoteStackReadout};
use gitvane_core::stack_commands::{self, STACK_SERVICES, StackExecutionScope};
use gitvane_core::stack_land::{StackLandPreview, StackLandReceipt};
use gitvane_core::stack_provider_binding::StackProviderBindPreview;
use gitvane_core::stack_submission::SubmissionProvider;
use gitvane_core::stack_submission_session::{
    CredentialWarningSink, LinkedSubmissionProvider, SingleSourceCredentials,
    find_linked_account_blocking, find_uncertain_submission, provider_first_credentials,
    recover_submission_step, recovery_credentials,
};
use shared_errors::{Error, StackRejection};
use shared_types::{
    JobId, Stack, StackDiscoveryState, StackId, StackOperation, StackOperationState,
    StackPauseReason, StackPreview, StackRestorePoint, StackStepAction, StackStepState,
    StackSubmissionOutcome, StackSubmissionPreview, StackSubmissionPreviewRequest,
    StackSubmissionReceipt,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::transport::TransportOperation;

const LIST_ABOUT: &str = "List stacks in the repository";
const ADOPT_SOURCE_GROUP: &str = "adopt_source";
const ADOPT_ABOUT: &str = "Adopt a discovered stack candidate, local or remote-only";
const CANDIDATES_ABOUT: &str =
    "List remote-only stack candidates discovered from open pull requests";
const ADOPT_REMOTE_BRANCH_HELP: &str = "Branch in the remote-only candidate, trunk to tip";
const DISCOVER_LOCAL_ABOUT: &str = "Discover stacks from local branches";
const DISCOVER_PROVIDER_ABOUT: &str = "Discover stacks from provider branch links";
const SHOW_ABOUT: &str = "Show a stack and its branches";
const CREATE_ABOUT: &str = "Create a stack from a JSON payload";
const PLAN_ABOUT: &str = "Plan, store and create a stack from layers";
const UPDATE_ABOUT: &str = "Update a stack from a JSON payload";
const RENAME_ABOUT: &str = "Rename a stack without replacing its branches or bindings";
const DELETE_ABOUT: &str = "Delete a stack";
const RECONCILE_ABOUT: &str = "Reconcile a stack against its current branch tips";
const ADOPT_REWRITTEN_HELP: &str =
    "Adopt the current, reviewed tip of this stack branch even though history was rewritten";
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
const SUBMIT_PREVIEW_ABOUT: &str = "Preview provider pull requests for a stack";
const SUBMIT_ABOUT: &str = "Submit a stack using a preview confirmation token";
const SUBMIT_RECOVER_ABOUT: &str = "Recover an uncertain stack submission";
const LAND_PREVIEW_ABOUT: &str = "Preview pull requests to land on the remote-tracking trunk";
const LAND_ABOUT: &str = "Land a stack using a preview confirmation token";
const LAND_RECOVER_ABOUT: &str = "Read back an uncertain stack land";
const BIND_PROVIDER_PREVIEW_ABOUT: &str = "Preview provider pull request bindings for a stack";
const BIND_PROVIDER_ABOUT: &str = "Bind provider pull requests using a preview confirmation token";
const CONFIRM_HELP: &str = "Confirmation token from stack submit-preview";
const LAND_CONFIRM_HELP: &str = "Confirmation token from stack land-preview";
const BIND_PROVIDER_CONFIRM_HELP: &str = "Confirmation token from stack bind-provider-preview";
const IMPORT_CONFIRM_HELP: &str = "Confirmation token from stack import-preview";
const RECOVERY_CONFIRM_HELP: &str = "Confirmation token from the matching preview";
const PARENT_FORK_OID_HELP: &str =
    "Commit where the merged parent branch forked from its own parent";
const EDGE_JSON_HELP: &str = "Stack edge as a JSON-encoded shared_types::StackEdge";
const CHOICES_JSON_HELP: &str = "Membership choices as a JSON-encoded array";

const CREATE_JSON_HELP: &str = "The stack as a JSON-encoded shared_types::Stack payload";
const PLAN_JSON_HELP: &str = "The plan draft as a JSON-encoded store::StackPlanDraft payload";
const PLAN_SUBMIT_HELP: &str = "Print the submit preview and confirmation token for the new stack";
const UPDATE_JSON_HELP: &str = "Updated stack as a JSON-encoded shared_types::Stack payload";
const RENAME_NAME_HELP: &str = "New stack name";
const TRUNK_BRANCH_HELP: &str = "Trunk branch the discovered stacks are based on";
const PROVIDER_LINKS_HELP: &str = "Provider branch base links as a JSON-encoded array";

const LIST_COMMAND: &str = "stack.list";
const ADOPT_COMMAND: &str = "stack.adopt";
const CANDIDATES_COMMAND: &str = "stack.candidates";
const DISCOVER_LOCAL_COMMAND: &str = "stack.discover-local";
const DISCOVER_PROVIDER_COMMAND: &str = "stack.discover-provider";
const SHOW_COMMAND: &str = "stack.show";
const CREATE_COMMAND: &str = "stack.create";
const UPDATE_COMMAND: &str = "stack.update";
const RENAME_COMMAND: &str = "stack.rename";
const DELETE_COMMAND: &str = "stack.delete";
const RECONCILE_COMMAND: &str = "stack.reconcile";
const SYNC_COMMAND: &str = "stack.sync";
const PREVIEW_COMMAND: &str = "stack.preview";
const RESTACK_COMMAND: &str = "stack.restack";
const CONTINUE_COMMAND: &str = "stack.continue";
const SKIP_COMMAND: &str = "stack.skip";
const ABORT_COMMAND: &str = "stack.abort";
const RESTORE_POINTS_COMMAND: &str = "stack.restore-points";
const SUBMIT_PREVIEW_COMMAND: &str = "stack.submit-preview";
const SUBMIT_COMMAND: &str = "stack.submit";
const SUBMIT_RECOVER_COMMAND: &str = "stack.submit-recover";
const LAND_PREVIEW_COMMAND: &str = "stack.land-preview";
const LAND_COMMAND: &str = "stack.land";
const LAND_RECOVER_COMMAND: &str = "stack.land-recover";
const BIND_PROVIDER_PREVIEW_COMMAND: &str = "stack.bind-provider-preview";
const BIND_PROVIDER_COMMAND: &str = "stack.bind-provider";

mod plan;
mod recovery;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ForeignToolArg {
    GhStack,
    Graphite,
    GitButler,
}

impl From<ForeignToolArg> for shared_types::ForeignStackTool {
    fn from(value: ForeignToolArg) -> Self {
        match value {
            ForeignToolArg::GhStack => Self::GhStack,
            ForeignToolArg::Graphite => Self::Graphite,
            ForeignToolArg::GitButler => Self::GitButler,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum MergeHintArg {
    Unknown,
    MergeCommit,
    Rebase,
    Squash,
}

impl From<MergeHintArg> for shared_types::StackMergeProviderHint {
    fn from(value: MergeHintArg) -> Self {
        match value {
            MergeHintArg::Unknown => Self::Unknown,
            MergeHintArg::MergeCommit => Self::MergeCommit,
            MergeHintArg::Rebase => Self::Rebase,
            MergeHintArg::Squash => Self::Squash,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum DroppedCommand {
    #[command(about = "List dropped changes for a stack")]
    List {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
    },
    #[command(about = "Mark a dropped change as reviewed")]
    Reviewed {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
        #[arg(help = "Dropped change ID to mark reviewed")]
        id: i64,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PlanCommand {
    #[command(about = "Show the stored plan draft")]
    Show,
    #[command(about = "Replace the stored plan draft from a JSON payload")]
    Set {
        #[arg(long, value_name = "JSON", help = PLAN_JSON_HELP, value_parser = crate::parse_text)]
        payload: String,
    },
    #[command(about = "Discard the stored plan draft")]
    Discard,
    #[command(about = "Create the planned stack and discard the draft")]
    Create {
        #[arg(long, help = PLAN_SUBMIT_HELP)]
        submit: bool,
        #[command(flatten)]
        token: TokenArgs,
    },
}

const CREDENTIAL_WARNING_PREFIX: &str = "warning: ";
const STACK_JOB_QUERY_KEY: &str = "gv-stack";
const INVALID_STACK_JSON: &str = "invalid stack JSON payload";
const STACK_ID_MISMATCH: &str = "stack payload id does not match requested id";
const INVALID_PROVIDER_LINKS_JSON: &str = "invalid provider links JSON payload";
const AMBIGUOUS_STACK_PARENT: &str = "the branch has more than one stack parent; pass --base";
const NO_REMOTE_STACK_CANDIDATES: &str =
    "no remote-only stack candidates are linked to this repository";
const BLOCKING_TASK_FAILED: &str = "background task did not complete";
const SUBMIT_TOKEN_INVALID: &str = "stack submission confirmation token is invalid";
const SUBMIT_TOKEN_MISMATCH: &str = "stack submission confirmation token names another stack";
const SUBMIT_REJECTED: &str = "stack submission stopped on a rejected write";
const SUBMIT_UNCERTAIN: &str = "stack submission stopped on an uncertain write";
const SUBMIT_OPERATION_MISSING: &str = "no uncertain submission exists for this stack";
const SUBMIT_TOKEN_MAX_BYTES: usize = 262_144;
const LAND_TOKEN_INVALID: &str = "stack land confirmation token is invalid";
const LAND_TOKEN_MISMATCH: &str = "stack land confirmation token names another stack";
const BIND_PROVIDER_TOKEN_INVALID: &str = "stack provider binding confirmation token is invalid";
const BIND_PROVIDER_TOKEN_MISMATCH: &str =
    "stack provider binding confirmation token names another stack";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum StackCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = ADOPT_ABOUT, group(clap::ArgGroup::new(ADOPT_SOURCE_GROUP).required(true).args(["candidate_id", "branches"])))]
    Adopt {
        #[arg(help = "Discovered candidate to adopt", value_parser = crate::parse_text, conflicts_with_all = ["branches", "token_env", "token_file"])]
        candidate_id: Option<String>,
        #[arg(long, help = "Saved stack to extend", value_parser = crate::parse_text, conflicts_with = "branches")]
        into_stack: Option<String>,
        #[arg(long, help = TRUNK_BRANCH_HELP, value_parser = crate::parse_text, conflicts_with = "branches")]
        trunk_branch: Option<String>,
        #[arg(long = "branch", value_name = "BRANCH", help = ADOPT_REMOTE_BRANCH_HELP, value_parser = crate::parse_text)]
        branches: Vec<String>,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = CANDIDATES_ABOUT)]
    Candidates,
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
    #[command(about = PLAN_ABOUT)]
    Plan {
        #[command(subcommand)]
        command: PlanCommand,
    },
    #[command(about = UPDATE_ABOUT)]
    Update {
        #[arg(help = "Stack to update", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, value_name = "JSON", help = UPDATE_JSON_HELP, value_parser = crate::parse_text)]
        payload: String,
    },
    #[command(about = RENAME_ABOUT)]
    Rename {
        #[arg(help = "Stack to rename", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = RENAME_NAME_HELP, value_parser = crate::parse_text)]
        name: String,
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
        #[arg(long = "adopt-rewritten", value_name = "BRANCH", help = ADOPT_REWRITTEN_HELP, value_parser = crate::parse_text)]
        adopt_rewritten: Vec<String>,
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
    #[command(about = "Assess worktree overlaps")]
    Overlaps,
    #[command(about = "Read the stack store revision")]
    Revision,
    #[command(about = "Inspect dropped changes from restacks")]
    Dropped {
        #[command(subcommand)]
        command: DroppedCommand,
    },
    #[command(about = "Read branch summaries for a stack")]
    Branches {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
    },
    #[command(about = "Read a stack operation")]
    Operation {
        #[arg(value_parser = crate::parse_text, help = "Stack operation to inspect or control")]
        operation_id: String,
    },
    #[command(about = "List incomplete stack operations")]
    Incomplete,
    #[command(about = "List recoverable stack operations")]
    Recoverable,
    #[command(about = "Preview import from another stack tool")]
    ImportPreview {
        #[arg(value_enum, help = "Foreign stack tool to import from")]
        tool: ForeignToolArg,
    },
    #[command(about = "Confirm a previewed stack import")]
    Import {
        #[arg(long, help = IMPORT_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: String,
        #[arg(long, help = CHOICES_JSON_HELP, value_parser = crate::parse_text)]
        choices: Option<String>,
    },
    #[command(about = "Read a stack provider projection")]
    Projection {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
    },
    #[command(about = "Read a stack navigation view")]
    Navigation {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
        #[arg(value_parser = crate::parse_text, help = "Branch to inspect or change")]
        branch_name: String,
    },
    #[command(about = "Detect how a parent branch merged upstream")]
    DetectMerge {
        #[arg(value_parser = crate::parse_text, help = "Current parent branch tip commit")]
        parent_tip_oid: String,
        #[arg(value_parser = crate::parse_text, help = PARENT_FORK_OID_HELP)]
        fork_oid: String,
        #[arg(value_parser = crate::parse_text, help = "Current upstream tip commit")]
        upstream_tip_oid: String,
        #[arg(
            long,
            value_enum,
            default_value = "unknown",
            help = "Provider merge hint for detection"
        )]
        provider_hint: MergeHintArg,
    },
    #[command(about = "Preview or confirm reparenting onto a merged upstream")]
    Reparent {
        #[arg(value_parser = crate::parse_text, help = "Stack to inspect or change")]
        stack_id: String,
        #[arg(long, help = EDGE_JSON_HELP, value_parser = crate::parse_text)]
        edge: String,
        #[arg(long, value_parser = crate::parse_text, help = "Branch that received the merged parent")]
        upstream_branch: String,
        #[arg(long, value_parser = crate::parse_text, help = "Parent tip recorded by the stack")]
        recorded_parent_tip_oid: String,
        #[arg(long, value_parser = crate::parse_text, help = PARENT_FORK_OID_HELP)]
        fork_oid: String,
        #[arg(long, value_parser = crate::parse_text, help = "Current upstream tip commit")]
        upstream_tip_oid: String,
        #[arg(
            long,
            value_enum,
            default_value = "unknown",
            help = "Provider merge hint for detection"
        )]
        provider_hint: MergeHintArg,
        #[arg(long, help = RECOVERY_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: Option<String>,
    },
    #[command(about = "Refresh stale checkouts after a backup restore")]
    RefreshRestore {
        #[arg(value_parser = crate::parse_text, help = "Stack operation to inspect or control")]
        operation_id: String,
    },
    #[command(about = RESTORE_ABOUT)]
    RestoreBackup {
        #[arg(value_parser = crate::parse_text, help = "Stack operation to inspect or control")]
        operation_id: String,
        #[arg(long, help = RECOVERY_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: Option<String>,
    },
    #[command(about = SUBMIT_PREVIEW_ABOUT)]
    SubmitPreview {
        #[arg(help = "Stack to submit", value_parser = crate::parse_text)]
        stack_id: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = SUBMIT_ABOUT)]
    Submit {
        #[arg(help = "Stack to submit", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = SUBMIT_RECOVER_ABOUT)]
    SubmitRecover {
        #[arg(help = "Stack with an uncertain submission", value_parser = crate::parse_text)]
        stack_id: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = BIND_PROVIDER_PREVIEW_ABOUT)]
    BindProviderPreview {
        #[arg(help = "Stack whose provider pull requests to bind", value_parser = crate::parse_text)]
        stack_id: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = BIND_PROVIDER_ABOUT)]
    BindProvider {
        #[arg(help = "Stack whose provider pull requests to bind", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = BIND_PROVIDER_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = LAND_PREVIEW_ABOUT)]
    LandPreview {
        #[arg(help = "Stack to land", value_parser = crate::parse_text)]
        stack_id: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = LAND_ABOUT)]
    Land {
        #[arg(help = "Stack to land", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = LAND_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = LAND_RECOVER_ABOUT)]
    LandRecover {
        #[arg(help = "Stack with an uncertain land", value_parser = crate::parse_text)]
        stack_id: String,
        #[arg(long, help = LAND_CONFIRM_HELP, value_parser = crate::parse_text)]
        confirm: String,
        #[command(flatten)]
        token: TokenArgs,
    },
}

#[derive(serde::Serialize)]
#[serde(tag = "operation", content = "data", rename_all = "camelCase")]
enum StackResult {
    List {
        stacks: Vec<Stack>,
        candidates: Vec<shared_types::StackDiscoveryCandidate>,
        rejected: Vec<shared_types::StackDiscoveryRejection>,
        #[serde(rename = "discoveryState")]
        discovery_state: StackDiscoveryState,
    },
    Adopt(Stack),
    Candidates {
        #[serde(rename = "remoteName")]
        remote_name: Option<String>,
        stacks: Vec<RemoteStackRow>,
        gap: Option<String>,
    },
    Discover {
        stacks: Vec<Stack>,
        rejected: Vec<DiscoveryRejection>,
    },
    Show(Box<Stack>),
    Create(Box<Stack>),
    Update(Box<Stack>),
    Rename(Box<Stack>),
    Delete(()),
    Reconcile(Vec<shared_types::StackReconciliation>),
    Sync(Box<Stack>),
    Preview(StackPreview),
    Restack(StackOperation),
    Continue(StackOperation),
    Skip(StackOperation),
    Abort(StackOperation),
    RestorePoints(Vec<StackRestorePoint>),
    SubmitPreview {
        preview: Box<StackSubmissionPreview>,
        confirmation_token: String,
    },
    Submit(Box<StackSubmissionReceipt>),
    SubmitRecover {
        operation: StackOperation,
        outcome: StackStepState,
    },
    BindProviderPreview {
        preview: Box<StackProviderBindPreview>,
        confirmation_token: String,
    },
    BindProvider(Box<Stack>),
    PlanShow(Option<store::StackPlanDraft>),
    PlanSet(store::StackPlanDraft),
    PlanDiscard(bool),
    PlanCreate(Box<Stack>),
    PlanCreateAndSubmit {
        stack: Box<Stack>,
        preview: Box<StackSubmissionPreview>,
        confirmation_token: String,
    },
    LandPreview {
        preview: StackLandPreview,
        confirmation_token: String,
    },
    Land {
        receipt: StackLandReceipt,
        recovery_token: Option<String>,
    },
    LandRecover {
        receipt: StackLandReceipt,
        recovery_token: Option<String>,
    },
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SubmissionConfirmation {
    version: u32,
    preview: StackSubmissionPreview,
}

const SUBMISSION_CONFIRMATION_VERSION: u32 = 1;

#[derive(serde::Serialize, serde::Deserialize)]
struct LandConfirmation {
    version: u32,
    preview: StackLandPreview,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct BindProviderConfirmation {
    version: u32,
    preview: StackProviderBindPreview,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DiscoveryRejection {
    branch_names: Vec<String>,
    reason: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteStackBranchRow {
    branch_name: String,
    number: i32,
    title: String,
    author: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteStackRow {
    trunk_branch: String,
    branches: Vec<RemoteStackBranchRow>,
}

fn remote_stack_row(stack: &RemoteStack) -> RemoteStackRow {
    RemoteStackRow {
        trunk_branch: stack.trunk_branch.clone(),
        branches: stack
            .branches
            .iter()
            .map(|branch| RemoteStackBranchRow {
                branch_name: branch.branch_name.clone(),
                number: branch.number,
                title: branch.title.clone(),
                author: branch.author.clone(),
            })
            .collect(),
    }
}

pub async fn run(command: StackCommand, target: &crate::target::Target) -> Result<Output, Failure> {
    let local = target.local()?;
    match command {
        StackCommand::List => list(local).await,
        StackCommand::Adopt {
            candidate_id: Some(candidate_id), into_stack, trunk_branch, ..
        } => adopt(local, candidate_id, into_stack, trunk_branch).await,
        StackCommand::Adopt { candidate_id: None, branches, token, .. } => {
            adopt_remote(local, branches, token).await
        }
        StackCommand::Candidates => candidates(local).await,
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
        StackCommand::Plan { command } => plan::run(local, command).await,
        StackCommand::Update { stack_id, payload } => update(local, stack_id, payload).await,
        StackCommand::Rename { stack_id, name } => rename(local, stack_id, name).await,
        StackCommand::Delete { stack_id } => delete(local, stack_id).await,
        StackCommand::Reconcile { stack_id } => reconcile(local, stack_id).await,
        StackCommand::Sync { stack_id, adopt_rewritten } => {
            sync(local, stack_id, adopt_rewritten).await
        }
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
        StackCommand::Overlaps => recovery::overlaps(local).await,
        StackCommand::Revision => recovery::revision(local).await,
        StackCommand::Dropped { command } => recovery::dropped(local, command).await,
        StackCommand::Branches { stack_id } => recovery::branches(local, stack_id).await,
        StackCommand::Operation { operation_id } => recovery::operation(local, operation_id).await,
        StackCommand::Incomplete => recovery::incomplete(local).await,
        StackCommand::Recoverable => recovery::recoverable(local).await,
        StackCommand::ImportPreview { tool } => recovery::import_preview(local, tool).await,
        StackCommand::Import { confirm, choices } => {
            recovery::import(local, confirm, choices).await
        }
        StackCommand::Projection { stack_id } => recovery::projection(local, stack_id).await,
        StackCommand::Navigation { stack_id, branch_name } => {
            recovery::navigation(local, stack_id, branch_name).await
        }
        StackCommand::DetectMerge { parent_tip_oid, fork_oid, upstream_tip_oid, provider_hint } => {
            recovery::detect_merge(local, parent_tip_oid, fork_oid, upstream_tip_oid, provider_hint)
                .await
        }
        StackCommand::Reparent {
            stack_id,
            edge,
            upstream_branch,
            recorded_parent_tip_oid,
            fork_oid,
            upstream_tip_oid,
            provider_hint,
            confirm,
        } => {
            recovery::reparent(
                local,
                recovery::ReparentArgs {
                    stack_id,
                    edge,
                    upstream_branch,
                    recorded_parent_tip_oid,
                    fork_oid,
                    upstream_tip_oid,
                    provider_hint,
                    confirm,
                },
            )
            .await
        }
        StackCommand::RefreshRestore { operation_id } => {
            recovery::refresh_restore(local, operation_id).await
        }
        StackCommand::RestoreBackup { operation_id, confirm } => {
            recovery::restore_backup(local, operation_id, confirm).await
        }
        StackCommand::SubmitPreview { stack_id, token } => {
            submit_preview(local, stack_id, token).await
        }
        StackCommand::Submit { stack_id, confirm, token } => {
            submit(local, stack_id, confirm, token).await
        }
        StackCommand::SubmitRecover { stack_id, token } => {
            submit_recover(local, stack_id, token).await
        }
        StackCommand::BindProviderPreview { stack_id, token } => {
            bind_provider_preview(local, stack_id, token).await
        }
        StackCommand::BindProvider { stack_id, confirm, token } => {
            bind_provider(local, stack_id, confirm, token).await
        }
        StackCommand::LandPreview { stack_id, token } => land_preview(local, stack_id, token).await,
        StackCommand::Land { stack_id, confirm, token } => {
            land(local, stack_id, confirm, token).await
        }
        StackCommand::LandRecover { stack_id, confirm, token } => {
            land_recover(local, stack_id, confirm, token).await
        }
    }
}

async fn discover(
    local: &Local,
    trunk_branch: String,
    links: Option<Vec<git_engine::ProviderBaseLink>>,
    command: &'static str,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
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

pub(crate) async fn blocking<T, F>(operation: F) -> Result<T, Failure>
where
    T: Send + 'static,
    F: FnOnce() -> shared_errors::Result<T> + Send + 'static,
{
    match tokio::task::spawn_blocking(operation).await {
        Ok(result) => Ok(result?),
        Err(error) => Err(Error::Ipc { detail: format!("{BLOCKING_TASK_FAILED}: {error}") }.into()),
    }
}

fn identity_path(local: &Local) -> Result<PathBuf, Failure> {
    Ok(local.admission()?.common().to_path_buf())
}

async fn open_store() -> Result<Arc<store::SqlStore>, Failure> {
    let directory = data_dir::app_data_dir()?;
    let opened = blocking(move || store::open_peer_sql_store(&directory)).await?;
    Ok(Arc::new(opened))
}

pub(crate) async fn stack_parent_branch(
    local: &Local,
    store: &store::SqlStore,
    branch: &str,
) -> Result<Option<String>, Failure> {
    let listing = stack_commands::list_stacks_for_repository_impl(
        &STACK_SERVICES,
        store,
        identity_path(local)?,
        repo_path_string(local)?,
    )
    .await?;
    let mut parents = listing
        .stacks
        .iter()
        .flat_map(|stack| &stack.edges)
        .filter(|edge| edge.primary && edge.child_branch == branch)
        .map(|edge| edge.parent_branch.clone());
    let parent = parents.next();
    if parents.next().is_some() {
        return Err(Error::Validation { reason: AMBIGUOUS_STACK_PARENT.to_owned() }.into());
    }
    Ok(parent)
}

async fn list(local: &Local) -> Result<Output, Failure> {
    let store = open_store().await?;
    list_with_store(local, &store).await
}

pub async fn list_with_store(local: &Local, store: &store::SqlStore) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let listing = match identity_path(local) {
        Ok(identity) => {
            stack_commands::list_stacks_for_repository_impl(
                &STACK_SERVICES,
                store,
                identity,
                repo_path,
            )
            .await?
        }
        Err(error) if matches!(&error, Failure::Local(local) if local.is_repository_unavailable()) =>
        {
            let identity = local.scope().granted_common_for_path(local.path())?.ok_or(error)?;
            stack_commands::list_stacks_from_discovery_impl(
                &STACK_SERVICES,
                store,
                identity,
                stack_commands::unavailable_stack_discovery(),
            )
            .await?
        }
        Err(error) => return Err(error),
    };
    let mut text = views::stack::list(&listing.stacks);
    if listing.discovery_state == StackDiscoveryState::RepositoryUnavailable {
        text.push_str(views::stack::list_unavailable());
    }
    if !listing.candidates.is_empty() {
        text.push_str(&views::stack::list_candidates(&listing.candidates));
    }
    if !listing.rejected.is_empty() {
        text.push_str(&views::stack::list_rejections(&listing.rejected));
    }
    let result = StackResult::List {
        stacks: listing.stacks,
        candidates: listing.candidates,
        rejected: listing.rejected,
        discovery_state: listing.discovery_state,
    };
    Output::new(LIST_COMMAND, &result, text)
}

async fn adopt(
    local: &Local,
    candidate_id: String,
    into_stack: Option<String>,
    trunk_branch: Option<String>,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let store = open_store().await?;
    let remedy_candidate_id = candidate_id.clone();
    let remedy_trunk_given = trunk_branch.is_some();
    let adopted = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::adopt_stack_candidate_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack_commands::StackAdoptionRequest {
                    candidate_id,
                    into_stack_id: into_stack,
                    trunk_branch,
                },
                canonical,
                &job_context,
            )
        })
        .await
        .map_err(|failure| with_trunk_remedy(failure, &remedy_candidate_id, remedy_trunk_given))?;
    let text = views::stack::create(&adopted);
    Output::new(ADOPT_COMMAND, &StackResult::Adopt(adopted), text)
}

async fn remote_readout(
    local: &Local,
    store: &store::SqlStore,
) -> Result<RemoteStackReadout, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
    let listing = stack_commands::list_stacks_for_repository_impl(
        &STACK_SERVICES,
        store,
        identity,
        repo_path,
    )
    .await?;
    let cached =
        remote_stacks::read_cached_open_pull_requests(store, local.path().to_path_buf()).await;
    Ok(remote_stacks::read_remote_stacks(&cached, &listing))
}

async fn candidates(local: &Local) -> Result<Output, Failure> {
    let store = open_store().await?;
    let readout = remote_readout(local, &store).await?;
    let text = views::stack::remote_candidates(&readout);
    let result = StackResult::Candidates {
        remote_name: readout.remote_name,
        stacks: readout.stacks.iter().map(remote_stack_row).collect(),
        gap: readout.gap.as_ref().map(|gap| format!("{gap:?}")),
    };
    Output::new(CANDIDATES_COMMAND, &result, text)
}

async fn adopt_remote(
    local: &Local,
    branches: Vec<String>,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let store = open_store().await?;
    let session =
        DashboardSession::open_admitted(Arc::clone(&store), local.scope(), local.mutation_gate())?;
    let path = local.path().to_path_buf();
    let readout = session
        .with_repository_lease(path.clone(), || async { Ok(remote_readout(local, &store).await) })
        .await??;
    let remote_name = readout
        .remote_name
        .ok_or_else(|| Error::Validation { reason: NO_REMOTE_STACK_CANDIDATES.to_owned() })?;
    let request = remote_stacks::member_fetch_request(&remote_name, &branches)?;
    let source =
        local.transport_credentials(&TransportOperation::Fetch { request }, &token).await?;
    let warnings: CredentialWarningSink =
        Arc::new(|warning| eprintln!("{CREDENTIAL_WARNING_PREFIX}{warning}"));
    let adopted = remote_stacks::adopt_remote_stack_with(
        &session,
        path,
        remote_name,
        branches,
        Arc::new(SingleSourceCredentials(source)),
        Box::new(move |profile| match token.provider_token(profile) {
            Ok(api_token) => Ok(api_token),
            Err(Failure::Local(error)) => Err(error),
            Err(failure) => Err(Error::Ipc { detail: failure.message() }),
        }),
        warnings,
    )
    .await?;
    let text = views::stack::create(&adopted);
    Output::new(ADOPT_COMMAND, &StackResult::Adopt(adopted), text)
}

async fn show(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let stored =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity, stack_id).await?;
    let repo_path = repo_path_string(local)?;
    let shown = blocking(move || stack_commands::resolve_live_tips(&repo_path, stored)).await?;
    let text = views::stack::show(&shown.stack) + &views::stack::stale_lines(&shown.stale_tips);
    let result = StackResult::Show(Box::new(shown.stack));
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
    let result = StackResult::Create(Box::new(created));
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
    let result = StackResult::Update(Box::new(updated));
    Output::new(UPDATE_COMMAND, &result, text)
}

async fn rename(local: &Local, stack_id: String, name: String) -> Result<Output, Failure> {
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let stack = stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity, stack_id).await?;
    let updated = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, _job_context| {
            stack_commands::rename_stack_impl(&STACK_SERVICES, store, stack, name, canonical)
        })
        .await?;
    let text = views::stack::show(&updated);
    let result = StackResult::Rename(Box::new(updated));
    Output::new(RENAME_COMMAND, &result, text)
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

const ADOPT_TRUNK_REMEDY: &str = "rerun with the trunk branch used for discovery:";

fn with_trunk_remedy(failure: Failure, candidate_id: &str, trunk_given: bool) -> Failure {
    match failure {
        Failure::Local(error @ Error::StackCandidateStale) if !trunk_given => {
            let warning = format!(
                "{ADOPT_TRUNK_REMEDY} gv stack adopt {} --trunk-branch <trunk>",
                crate::views::shell_quote(candidate_id)
            );
            Failure::LocalWithWarning { error: Box::new(error), warning }
        }
        other => other,
    }
}

const ADOPT_REWRITTEN_REMEDY: &str = "if the rewrite is intended, run";

fn with_adopt_remedy(failure: Failure, stack_id: &str) -> Failure {
    match failure {
        Failure::Local(error) => match &error {
            Error::Stack {
                reason: shared_errors::StackRejection::ExpectedTipMismatch { branch_name, .. },
            } => {
                let warning = format!(
                    "{ADOPT_REWRITTEN_REMEDY} `gv stack sync {} --adopt-rewritten {}`",
                    crate::views::shell_quote(stack_id),
                    crate::views::shell_quote(branch_name)
                );
                Failure::LocalWithWarning { error: Box::new(error), warning }
            }
            _ => Failure::Local(error),
        },
        other => other,
    }
}

async fn preview(
    local: &Local,
    stack_id: String,
    show_before: bool,
    show_verdicts: bool,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let remedy_stack_id = stack_id.clone();
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity.clone(), stack_id).await?;
    let data_dir = data_dir::app_data_dir()?;
    let preview = blocking(move || {
        stack_commands::preview_stack_restack_impl(
            &STACK_SERVICES,
            repo_path,
            stack,
            identity,
            &data_dir,
        )
    })
    .await
    .map_err(|failure| with_adopt_remedy(failure, &remedy_stack_id))?;
    let text = views::stack::preview(&preview, show_before, show_verdicts);
    let result = StackResult::Preview(preview);
    Output::new(PREVIEW_COMMAND, &result, text)
}

async fn reconcile(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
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

async fn sync(
    local: &Local,
    stack_id: String,
    adopt_rewritten: Vec<String>,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let remedy_stack_id = stack_id.clone();
    let stack = stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity, stack_id).await?;
    let updated = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, job_context| {
            stack_commands::sync_stack_impl(
                &STACK_SERVICES,
                store,
                repo_path,
                stack,
                &adopt_rewritten,
                canonical,
                &job_context,
            )
        })
        .await
        .map_err(|failure| with_adopt_remedy(failure, &remedy_stack_id))?;
    let text = views::stack::show(&updated);
    let result = StackResult::Sync(Box::new(updated));
    Output::new(SYNC_COMMAND, &result, text)
}

async fn restack(local: &Local, stack_id: String) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let remedy_stack_id = stack_id.clone();
    let stack =
        stack_commands::get_stack_impl(&STACK_SERVICES, &store, identity.clone(), stack_id).await?;
    let stack_for_preview = stack.clone();
    let data_dir = data_dir::app_data_dir()?;
    let preview = blocking(move || {
        stack_commands::preview_stack_restack_impl(
            &STACK_SERVICES,
            repo_path,
            stack_for_preview,
            identity,
            &data_dir,
        )
    })
    .await
    .map_err(|failure| with_adopt_remedy(failure, &remedy_stack_id))?;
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

fn token_credentials(
    local: &Local,
    token: &TokenArgs,
    remote_name: &str,
) -> Result<Option<Arc<dyn git_engine::RepositoryCredentials>>, Failure> {
    if !token.selected() {
        return Ok(None);
    }
    let path = repo_path_string(local)?;
    let Some(remote) = git_engine::configured_remote_credential_identity(
        &path,
        remote_name,
        git_engine::RemoteIntent::Push,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )?
    else {
        return Ok(None);
    };
    let source = Arc::new(token.source(remote, git_engine::RemoteIntent::Push)?);
    Ok(Some(Arc::new(SingleSourceCredentials(source))))
}

async fn linked_credentials(
    local: &Local,
    store: &Arc<store::SqlStore>,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>, Failure> {
    let linked = crate::commands::pr::linked_account(store, local).await?;
    Ok(provider_first_credentials(store, local.path(), &linked.profile)?)
}

async fn submission_credentials(
    local: &Local,
    store: &Arc<store::SqlStore>,
    token: &TokenArgs,
    remote_name: &str,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>, Failure> {
    match token_credentials(local, token, remote_name)? {
        Some(credentials) => Ok(credentials),
        None => linked_credentials(local, store).await,
    }
}

async fn push_recovery_credentials(
    local: &Local,
    store: &Arc<store::SqlStore>,
    token: &TokenArgs,
    remote_name: &str,
) -> Result<Arc<dyn git_engine::RepositoryCredentials>, Failure> {
    if let Some(credentials) = token_credentials(local, token, remote_name)? {
        return Ok(credentials);
    }
    let common = identity_path(local)?;
    let sql = Arc::clone(store);
    let found = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            find_linked_account_blocking(&sql, &canonical, &common)
        })
        .await?;
    Ok(recovery_credentials(found.lookup, store, local.path()).await?)
}

async fn submission_provider(
    local: &Local,
    store: &Arc<store::SqlStore>,
    token: &TokenArgs,
) -> Result<Arc<dyn SubmissionProvider>, Failure> {
    let linked = crate::commands::pr::linked_account(store, local).await?;
    let provider_token = token.provider_token(&linked.profile)?;
    let warnings: CredentialWarningSink =
        Arc::new(|warning| eprintln!("{CREDENTIAL_WARNING_PREFIX}{warning}"));
    Ok(LinkedSubmissionProvider::open(linked, store, provider_token, warnings).await?)
}

fn encode_submission_confirmation(preview: &StackSubmissionPreview) -> Result<String, Failure> {
    let bytes = serde_json::to_vec(&SubmissionConfirmation {
        version: SUBMISSION_CONFIRMATION_VERSION,
        preview: preview.clone(),
    })
    .map_err(|error| Error::Validation { reason: format!("{SUBMIT_TOKEN_INVALID}: {error}") })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn decode_submission_confirmation(token: &str) -> Result<StackSubmissionPreview, Failure> {
    if token.len() > SUBMIT_TOKEN_MAX_BYTES {
        return Err(Error::Validation { reason: SUBMIT_TOKEN_INVALID.to_owned() }.into());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Validation { reason: SUBMIT_TOKEN_INVALID.to_owned() })?;
    let confirmation: SubmissionConfirmation = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: SUBMIT_TOKEN_INVALID.to_owned() })?;
    if confirmation.version != SUBMISSION_CONFIRMATION_VERSION {
        return Err(Error::Validation { reason: SUBMIT_TOKEN_INVALID.to_owned() }.into());
    }
    Ok(confirmation.preview)
}

async fn submit_preview(
    local: &Local,
    stack_id: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let (preview, confirmation_token) =
        submission_preview_with_token(local, stack_id, token).await?;
    let text = views::stack::submission_preview(&preview, &confirmation_token);
    Output::new(
        SUBMIT_PREVIEW_COMMAND,
        &StackResult::SubmitPreview { preview: Box::new(preview), confirmation_token },
        text,
    )
}

async fn submission_preview_with_token(
    local: &Local,
    stack_id: String,
    token: TokenArgs,
) -> Result<(StackSubmissionPreview, String), Failure> {
    let repo_path = repo_path_string(local)?;
    let canonical = identity_path(local)?;
    let store = open_store().await?;
    let provider = submission_provider(local, &store, &token).await?;
    let stack = stack_commands::get_stack_impl(
        &STACK_SERVICES,
        &store,
        canonical.clone(),
        stack_id.clone(),
    )
    .await?;
    let repositories =
        gitvane_core::stack_submission::bound_repositories(&store, provider.as_ref(), &stack)
            .await?;
    let remote =
        gitvane_core::stack_submission::submission_push_remote(&repo_path, &stack, &repositories)?;
    let credentials = submission_credentials(local, &store, &token, &remote).await?;
    let preview = blocking(move || {
        gitvane_core::stack_submission::preview_stack_submission_impl(
            &store,
            provider.as_ref(),
            credentials.as_ref(),
            &canonical,
            StackSubmissionPreviewRequest {
                root_branch: None,
                repo_path,
                stack_id: StackId::new(stack_id),
            },
        )
    })
    .await?;
    let confirmation_token = encode_submission_confirmation(&preview)?;
    Ok((preview, confirmation_token))
}

async fn submit(
    local: &Local,
    stack_id: String,
    confirm: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let preview = decode_submission_confirmation(&confirm)?;
    if preview.stack_id.as_str() != stack_id {
        return Err(Error::Validation { reason: SUBMIT_TOKEN_MISMATCH.to_owned() }.into());
    }
    let store = open_store().await?;
    let credentials = submission_credentials(local, &store, &token, &preview.remote_name).await?;
    let provider = submission_provider(local, &store, &token).await?;
    let job = stack_job_id();
    let receipt = local
        .stack_mutation(MutationInterruption::ResumableAtSafePoint, move |canonical, context| {
            gitvane_core::stack_submission::confirm_stack_submission_impl(
                &canonical,
                store,
                provider,
                credentials,
                preview,
                job,
                &context,
            )
        })
        .await?;
    match &receipt.outcome {
        StackSubmissionOutcome::Completed => {}
        StackSubmissionOutcome::Rejected { .. } => {
            return Err(Error::Provider {
                provider: SUBMIT_COMMAND.to_owned(),
                detail: format!("{SUBMIT_REJECTED}: {}", receipt.operation_id.as_str()),
            }
            .into());
        }
        StackSubmissionOutcome::Uncertain { .. } => {
            return Err(Error::Provider {
                provider: SUBMIT_COMMAND.to_owned(),
                detail: format!("{SUBMIT_UNCERTAIN}: {}", receipt.operation_id.as_str()),
            }
            .into());
        }
    }
    let text = views::stack::submission_receipt(&receipt);
    Output::new(SUBMIT_COMMAND, &StackResult::Submit(Box::new(receipt)), text)
}

async fn submit_recover(
    local: &Local,
    stack_id: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let canonical = identity_path(local)?;
    let store = open_store().await?;
    let uncertain = find_uncertain_submission(&store, canonical, &stack_id).await?;
    let (credentials, provider) = if uncertain.needs_provider()? {
        let provider = submission_provider(local, &store, &token).await?;
        (linked_credentials(local, &store).await?, Some(provider))
    } else {
        let StackStepAction::LeasePush { remote_name, .. } = &uncertain.action else {
            return Err(Error::Validation { reason: SUBMIT_OPERATION_MISSING.to_owned() }.into());
        };
        (push_recovery_credentials(local, &store, &token, remote_name).await?, None)
    };
    let operation_id = uncertain.operation_id.clone();
    let operation = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            let source = credentials.for_repository(&canonical);
            recover_submission_step(
                &store,
                &canonical,
                &operation_id,
                source.as_ref(),
                provider.as_deref(),
            )
        })
        .await?;
    let outcome = operation
        .steps
        .iter()
        .find(|step| step.ordinal == uncertain.ordinal)
        .map(|step| step.state)
        .ok_or_else(|| Error::Validation { reason: SUBMIT_OPERATION_MISSING.to_owned() })?;
    let text = views::stack::submission_recovery(&operation, outcome);
    Output::new(SUBMIT_RECOVER_COMMAND, &StackResult::SubmitRecover { operation, outcome }, text)
}

fn encode_bind_provider_confirmation(
    preview: &StackProviderBindPreview,
) -> Result<String, Failure> {
    let bytes = serde_json::to_vec(&BindProviderConfirmation {
        version: SUBMISSION_CONFIRMATION_VERSION,
        preview: preview.clone(),
    })
    .map_err(|error| Error::Validation {
        reason: format!("{BIND_PROVIDER_TOKEN_INVALID}: {error}"),
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn decode_bind_provider_confirmation(
    token: &str,
    stack_id: &str,
) -> Result<StackProviderBindPreview, Failure> {
    if token.len() > SUBMIT_TOKEN_MAX_BYTES {
        return Err(Error::Validation { reason: BIND_PROVIDER_TOKEN_INVALID.to_owned() }.into());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Validation { reason: BIND_PROVIDER_TOKEN_INVALID.to_owned() })?;
    let confirmation: BindProviderConfirmation = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: BIND_PROVIDER_TOKEN_INVALID.to_owned() })?;
    if confirmation.version != SUBMISSION_CONFIRMATION_VERSION {
        return Err(Error::Validation { reason: BIND_PROVIDER_TOKEN_INVALID.to_owned() }.into());
    }
    if confirmation.preview.original.id.as_str() != stack_id {
        return Err(Error::Validation { reason: BIND_PROVIDER_TOKEN_MISMATCH.to_owned() }.into());
    }
    Ok(confirmation.preview)
}

async fn bind_provider_preview(
    local: &Local,
    stack_id: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let canonical = identity_path(local)?;
    let store = open_store().await?;
    let provider = submission_provider(local, &store, &token).await?;
    let preview = blocking(move || {
        gitvane_core::stack_provider_binding::preview_stack_provider_binding_impl(
            &store,
            provider.as_ref(),
            &repo_path,
            &canonical,
            &stack_id,
        )
    })
    .await?;
    let confirmation_token = encode_bind_provider_confirmation(&preview)?;
    let text = views::stack::bind_provider_preview(&preview, &confirmation_token);
    Output::new(
        BIND_PROVIDER_PREVIEW_COMMAND,
        &StackResult::BindProviderPreview { preview: Box::new(preview), confirmation_token },
        text,
    )
}

async fn bind_provider(
    local: &Local,
    stack_id: String,
    confirm: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let preview = decode_bind_provider_confirmation(&confirm, &stack_id)?;
    let repo_path = repo_path_string(local)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let provider = submission_provider(local, &store, &token).await?;
    let bound = local
        .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
            context.checkpoint()?;
            gitvane_core::stack_provider_binding::confirm_stack_provider_binding_impl(
                &store,
                provider.as_ref(),
                &repo_path,
                &identity,
                preview,
            )
        })
        .await?;
    let text = views::stack::bind_provider(&bound);
    Output::new(BIND_PROVIDER_COMMAND, &StackResult::BindProvider(Box::new(bound)), text)
}

fn encode_land_confirmation(preview: &StackLandPreview) -> Result<String, Failure> {
    let bytes = serde_json::to_vec(&LandConfirmation {
        version: SUBMISSION_CONFIRMATION_VERSION,
        preview: preview.clone(),
    })
    .map_err(|error| Error::Validation { reason: format!("{LAND_TOKEN_INVALID}: {error}") })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn decode_land_confirmation(token: &str, stack_id: &str) -> Result<StackLandPreview, Failure> {
    if token.len() > SUBMIT_TOKEN_MAX_BYTES {
        return Err(Error::Validation { reason: LAND_TOKEN_INVALID.to_owned() }.into());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Validation { reason: LAND_TOKEN_INVALID.to_owned() })?;
    let confirmation: LandConfirmation = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: LAND_TOKEN_INVALID.to_owned() })?;
    if confirmation.version != SUBMISSION_CONFIRMATION_VERSION {
        return Err(Error::Validation { reason: LAND_TOKEN_INVALID.to_owned() }.into());
    }
    if confirmation.preview.stack_id.as_str() != stack_id {
        return Err(Error::Validation { reason: LAND_TOKEN_MISMATCH.to_owned() }.into());
    }
    Ok(confirmation.preview)
}

async fn land_preview(
    local: &Local,
    stack_id: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let repo_path = repo_path_string(local)?;
    let canonical = identity_path(local)?;
    let store = open_store().await?;
    let stack = stack_commands::get_stack_impl(
        &STACK_SERVICES,
        &store,
        canonical.clone(),
        stack_id.clone(),
    )
    .await?;
    if stack.nodes.is_empty() {
        return Err(Error::Stack { reason: StackRejection::LandEmpty { stack_id } }.into());
    }
    let provider = submission_provider(local, &store, &token).await?;
    let preview = blocking(move || {
        gitvane_core::stack_land::preview_stack_land_impl(
            &store,
            provider.as_ref(),
            &canonical,
            Path::new(&repo_path),
            &stack_id,
        )
    })
    .await?;
    let confirmation_token = encode_land_confirmation(&preview)?;
    let text = views::stack::land_preview(&preview, &confirmation_token);
    Output::new(
        LAND_PREVIEW_COMMAND,
        &StackResult::LandPreview { preview, confirmation_token },
        text,
    )
}

async fn land(
    local: &Local,
    stack_id: String,
    confirm: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let preview = decode_land_confirmation(&confirm, &stack_id)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let provider = submission_provider(local, &store, &token).await?;
    let receipt = local
        .stack_mutation(MutationInterruption::ResumableAtSafePoint, move |canonical, context| {
            context.checkpoint()?;
            gitvane_core::stack_land::confirm_stack_land_impl(
                store,
                provider.as_ref(),
                &identity,
                &canonical,
                preview,
            )
        })
        .await?;
    let recovery_token = receipt.recoverable.then_some(confirm);
    let text = views::stack::land_receipt(&receipt, recovery_token.as_deref());
    Output::new(LAND_COMMAND, &StackResult::Land { receipt, recovery_token }, text)
}

async fn land_recover(
    local: &Local,
    stack_id: String,
    confirm: String,
    token: TokenArgs,
) -> Result<Output, Failure> {
    let preview = decode_land_confirmation(&confirm, &stack_id)?;
    let identity = identity_path(local)?;
    let store = open_store().await?;
    let provider = submission_provider(local, &store, &token).await?;
    let receipt = local
        .stack_mutation(MutationInterruption::Unsupported, move |canonical, context| {
            context.checkpoint()?;
            gitvane_core::stack_land::recover_stack_land_impl(
                store,
                provider.as_ref(),
                &identity,
                &canonical,
                preview,
            )
        })
        .await?;
    let recovery_token = receipt.recoverable.then_some(confirm);
    let text = views::stack::land_receipt(&receipt, recovery_token.as_deref());
    Output::new(LAND_RECOVER_COMMAND, &StackResult::LandRecover { receipt, recovery_token }, text)
}
