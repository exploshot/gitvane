use crate::commands::account::{AccountCommand, ProviderAccountCommand};
use crate::commands::agent::AgentCommand;
use crate::commands::agent::{OWNERS_COMMAND, OwnershipPage};
use crate::commands::agent_conflict;
use crate::commands::branch::BranchCommand;
use crate::commands::git::{
    ConflictPlanCommand, FileCommand, GitCommand, PatchCommand, RebasePlanCommand,
};
use crate::commands::issue::{IssueCommand, ProviderIssueCommand};
use crate::commands::lease::{self, LeaseCommand};
use crate::output::write_output;
use crate::reply::{Failure, Output, Reply};
use crate::{Cli, Command, GlobalArgs, Target, commands};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::{Arg, ArgAction, CommandFactory, Parser};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use shared_errors::{Error, ErrorClass};
use shared_types::BranchIntegrationPreview;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_leases::RepositoryLeaseHandoff;

const MCP_BYTE_ARRAY_JSON_MULTIPLIER: usize = 4;
const MCP_FRAME_OVERHEAD_BYTES: usize = 1024 * 1024;
const MAX_FRAME_ID_PREFIX_BYTES: usize = 4 * 1024;
pub const MAX_LINE_BYTES: usize = MCP_BYTE_ARRAY_JSON_MULTIPLIER
    * git_engine::MAX_MERGED_CONFLICT_CONTENT_BYTES
    + MCP_FRAME_OVERHEAD_BYTES;
pub const MAX_ARGUMENTS: usize = 64;
const MIN_EMITTED_VALUES: usize = 1;
const MAX_FORCE_FLAGS: usize = 2;
const PROTOCOL_VERSION: &str = "2025-06-18";
const SERVER_NAME: &str = "gv";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const JSON_OPERATION: &str = "cli_mcp_json";
const IO_OPERATION: &str = "cli_mcp_io";
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const PARSE_ERROR: i32 = -32700;
const OVERSIZED_FRAME: &str = "MCP frame exceeds the line limit";
const INVALID_VERSION: &str = "jsonrpc must be 2.0";
const INVALID_ID: &str = "id must be a string or integer";
const UNKNOWN_METHOD: &str = "unknown MCP method";
const UNKNOWN_TOOL: &str = "unknown MCP tool";
const TOO_MANY_ARGUMENTS: &str = "too many tool arguments";
const INVALID_COMMAND: &str = "invalid command arguments";
const INVALID_FRAME: &str = "invalid JSON-RPC frame";
const INVALID_TOOL_PARAMS: &str = "invalid tool parameters";
const OPTION_LIKE_POSITIONAL: &str =
    "positional tool argument must not start with an option prefix";
const OPTION_PREFIX: char = '-';
pub(crate) const MCP_STDIN_UNAVAILABLE: &str = "MCP tool input_file must name a file";
const FILE_SAVE_TOOL: &str = "git.file.save";
const FILE_APPLY_SUGGESTION_TOOL: &str = "git.file.apply-suggestion";
const LAYER_FETCH_TOOL: &str = "layer.fetch";
const LAYER_REMOVE_TOOL: &str = "layer.remove";
const FILE_READ_TOOL: &str = "git.file.read";
const PATCH_APPLY_TOOL: &str = "git.patch.apply";
const PATCH_FROM_COMMIT_TOOL: &str = "git.patch.from-commit";
const AGENT_RUN_AUTHOR_TOOL: &str = "agent.run.author";
const CONFLICT_RESOLVE_TOOL: &str = "git.conflicts.resolve-plan";
const INPUT_FILE_ARG: &str = "input_file";
const STDIN_PATH: &str = "-";
const GLOBAL_OVERRIDE: &str = "tool arguments must not override the server's global options";
const PROVIDER_TOKEN_ENV_REFUSED: &str = "MCP provider tools use only the saved credential";
const PROVIDER_TOKEN_ENV: &str = "token_env";
const PROVIDER_REMOTE_ID_REFUSED: &str = "MCP provider tools use the admitted repository";
const PROVIDER_REMOTE_ID: &str = "remote_id";
const ANTIGRAVITY_ACCOUNT_ARG: &str = "antigravity_account";
const ANTIGRAVITY_REFUSED: &str = "MCP tools cannot choose Antigravity for a run";
const RESOURCE_DIR_OVERRIDE: &str = "MCP tools cannot override the host resource directory";
const RESOURCE_DIR_ARG: &str = "resource_dir";
const RESOURCE_DIR_TOOLS: [&str; 3] =
    ["review.local.check.run", "review.local.agent.capability", "review.local.agent.start"];
const TOOL_PATH_SEPARATOR: char = '.';
const EXCLUDED_TOOL: &str = "mcp";
const EXCLUDED_AGENT_MODEL_TOOLS: [&str; 5] = [
    "agent.model.add",
    "agent.model.remove",
    "agent.model.reorder",
    "agent.model.enable",
    "agent.model.concurrency",
];
const REVIEW_TOOL_PREFIX: &str = "review.";
const PREVIEW_TOOL_PREFIX: &str = "preview.";
const REVIEW_DRAFT_SAVE_TOOL: &str = "review.draft";
const REVIEW_DRAFT_PAYLOAD_ARG: &str = "payload";
const OPERATOR_ONLY_TOOLS: &[&str] = &[
    "device.changes",
    "device.revert",
    "device.trust",
    "device.untrust",
    "companion.list",
    "companion.allow",
    "companion.deny",
    "companion.revoke",
    "companion.serve",
    "space.list",
    "space.create",
    "space.device-code",
    "space.admit",
    "space.join",
    "space.members",
    "space.remove",
    "space.recovery-code",
    "space.recover",
    "space.link",
    "space.unlink",
    "space.sync",
    "space.delete",
    "space.take-version",
    "space.drop-trust",
    "team-document.create",
    "team-document.rebind",
    "team-document.sync",
    "team-document.sync-peer",
    "team-document.serve",
    "pr.thread-open",
    "pr.thread-post-back",
    "preview.config.authorize",
    "preview.config.approve",
    "preview.config.edit",
    "preview.compare",
    "account.provider.connect",
    "account.provider.disconnect",
    "account.provider.oauth.availability",
    "account.provider.oauth.begin",
    "account.provider.oauth.verify",
    "account.provider.oauth.callback",
    "account.provider.oauth.poll",
    "account.provider.oauth.cancel",
    "settings.set",
    "issue.jira.transition",
    "issue.jira.comment",
    "issue.jira.link-pr",
    "issue.tracker.connect",
    "issue.tracker.add",
    "issue.tracker.update",
    "issue.tracker.forget-credentials",
    "issue.tracker.disconnect",
    "issue.tracker.bind",
    "issue.tracker.unbind",
    "issue.tracker.browse",
    "issue.provider.browse",
    "issue.provider.transition",
    "issue.comment",
    "issue.set",
    "issue.time",
    "issue.link",
    "issue.create",
    "feedback.submit",
    "store.compact",
    "store.export",
    "store.import",
    "review.submit",
    "review.provider.submit",
    "review.provider.reply",
    "review.provider.resolve",
    "review.provider.unresolve",
    "review.provider.edit",
    "review.provider.delete",
    "review.provider.react",
    "review.provider.thread",
    "review.provider.conversation",
    "review.provider.minimize",
    "review.provider.pending-start",
    "review.provider.pending-submit",
    "review.provider.dismiss",
    "review.analysis.start",
    "pr.browse",
    "pr.start",
    "pr.create",
    "flow.approve",
    "flow.reject",
    "flow.run.approve",
    "flow.run.reject",
    "multiplan.approve",
    "multiplan.answer",
    "multiplan.reopen",
    "multiplan.read",
    "multiplan.suggestion",
    "multiplan.agent-questions",
    "multiplan.open-pr",
    "multiplan.edit.title",
    "multiplan.edit.plan",
    "multiplan.edit.link",
    "multiplan.edit.rename",
    "multiplan.edit.remove",
    "multiplan.edit.group",
    "multiplan.edit.rename-group",
    "multiplan.edit.remove-group",
    "multiplan.edit.order",
    "multiplan.edit.unorder",
    "multiplan.edit.size",
    "multiplan.edit.estimate",
    "multiplan.edit.add-step",
    "multiplan.edit.rename-step",
    "multiplan.edit.step-done",
    "multiplan.edit.move-step",
    "multiplan.edit.remove-step",
    "multiplan.edit.undo",
    "pr.merge",
    "pr.enable-auto-merge",
    "pr.disable-auto-merge",
    "pr.enqueue",
    "pr.dequeue",
    "pr.close",
    "pr.reopen",
    "pr.ready",
    "pr.draft",
    "pr.rerun-checks",
    "pr.rerun-job",
    "pr.request-reviewers",
    "pr.remove-reviewers",
    "pr.labels",
    "pr.checkout",
    "pr.cache.pin",
    "pr.cache.unpin",
    "pr.cache.evict",
    "pr.cache.sync",
    "pr.outbox-flush",
    "pr.outbox-retry",
    "pr.outbox-discard",
    "pr.outbox-resolve",
    "pr.defer",
    "pr.undefer",
    "push",
    "subtree.push",
    "stack.submit",
    "stack.submit-recover",
    "stack.land",
    "stack.land-recover",
    "stack.bind-provider",
];
const BRANCH_DELETE_TOOL: &str = "branch.delete";
const REMOTE_BRANCH_ARGS: [&str; 2] = ["on_remote", "into"];
const REMOTE_BRANCH_DELETE_REFUSED: &str = "MCP tools cannot delete branches on a remote";
const GRANTED_PROVIDER_TOOLS: &[&str] =
    &["account.provider.map", "issue.provider.list", "issue.provider.show"];
const REMOTE_PR_HIDDEN_TOOLS: &[&str] = &[
    "pr.inbox.filter.list",
    "pr.inbox.filter.upsert",
    "pr.inbox.filter.delete",
    "pr.link.local",
    "pr.link.branch",
    "pr.link.bind",
    "pr.link.review-tab",
    "pr.issue.link",
    "pr.issue.unlink",
    "pr.issue.list",
    "pr.start-check",
];
const PATH_KEYED_TRACKER_TOOLS: &[&str] = &[
    "issue.tracker.bindings",
    "issue.tracker.preview",
    "issue.tracker.previews",
    "issue.tracker.sources",
    "issue.tracker.asset",
    "issue.tracker.assigned",
    "issue.tracker.open",
];
const LOCAL_WORKDIR_FILE_TOOLS: [&str; 2] = ["git.file.open", "git.file.reveal"];
const EXCLUDED_AGENT_INTERACTION_TOOLS: [&str; 20] = [
    "agent.stop-host",
    "agent.launch-profile.set",
    "agent.launch-profile.clear",
    "agent.env.status",
    "agent.env.rebuild",
    "agent.env.prune",
    "agent.env.hosts",
    "agent.env.approve-hosts",
    "agent.lease.repair",
    "agent.bus.mode",
    "agent.bus.release",
    "agent.bus.mailbox-mode",
    "agent.bus.release-run",
    "agent.bus.bridge",
    "agent.tool.grant-approve",
    "agent.tool.waiting",
    "agent.tool.answer",
    "agent.tool.server",
    "agent.tool.scope",
    "agent.conflict.discard",
];
const AUTHORIZED_CONFLICT_TOOLS: [&str; 2] = ["agent.conflict.dispatch", "agent.conflict.accept"];
const PATH_INSPECTION_TOOLS: [&str; 2] = ["repo.path.canonicalize", "repo.path.probe"];
const AUTHORIZED_RETENTION_TOOL: &str = "agent.model.retention.set";
const EXECUTABLE_PARENT_TOOL: &str = "graph";
const EXCLUDED_REPOSITORY_TOOLS: [&str; 10] = [
    "repo.open",
    "repo.recent.set",
    "repo.recent.remove",
    "repo.recent.relocate",
    "repo.recent.pin",
    "repo.recent.unpin",
    "repo.store",
    "repo.grant",
    "repo.settings.show",
    "repo.settings.set",
];
const EXCLUDED_OPERATOR_TOOLS: [&str; 12] = [
    "account.model",
    "account.gitvane",
    "agent.run.attach",
    "remote-host.connect",
    "remote-host.reopen",
    "remote.worker.launch",
    "remote.worker.logs",
    "remote-host.consent.grant",
    "remote-host.consent.revoke",
    "clone",
    "init",
    "forge.repos",
];
const LEASE_TAKE_TOOL: &str = "lease.take";
const LOG_TOOL: &str = "log";
const LOG_REFS_ARG: &str = "refs";
const LOG_PATHS_ARG: &str = "paths";
const NESTED_MISSING: &str = "lease.take over MCP requires a trailing -- TOOL [ARGS...]";
const NESTED_NOT_UTF8: &str = "lease.take trailing command must be valid UTF-8";
const NESTED_UNKNOWN: &str = "lease.take trailing command must name an advertised MCP tool";
const NESTED_TAKE: &str = "lease.take must not nest another lease.take";
const NESTED_COMMAND_ARG: &str = "command";
const CONFIRM_ARGUMENT: &str = "confirm";
const PREVIEW_RECEIPT_ARGUMENT: &str = "preview_receipt";
const INTEGRATE_RUN_TOOL: &str = "branch.integrate.run";
const INTEGRATE_UNDO_TOOL: &str = "branch.integrate.undo";
const INTEGRATE_PREVIEW_TOOL: &str = "branch.integrate.preview";
const INTEGRATE_UNDO_PREVIEW_TOOL: &str = "branch.integrate.undo-preview";
const PREVIEW_RECEIPT_REQUIRED: &str = "confirmation requires a matching MCP preview receipt";
const NESTED_PREVIEW_REQUIRED: &str = "integration confirmation must be a direct MCP tool call";
const RECEIPT_OPERATION: &str = "cli_mcp_preview_receipt";
const RECEIPT_BYTES: usize = 24;
const RECEIPT_LIFETIME: Duration = Duration::from_secs(600);
pub const MAX_PENDING_PREVIEW_RECEIPTS: usize = 128;
const RECEIPT_CAPACITY_INCONSISTENT: &str = "preview receipt capacity is inconsistent";
const INTEGRATION_OPERATIONS: [&str; 3] = ["fast-forward", "merge", "rebase"];
const FIRST_POSITIONAL_INDEX: usize = 1;
pub const MCP_LOG_PAGE_LIMIT: u32 = 50;
pub const MCP_OUTPUT_BUDGET_BYTES: usize = 131_072;
pub const MAX_REQUEST_ID_BYTES: usize = 256;
const MCP_READ_PAGE_BYTES: usize = 8 * 1024;
const MCP_MIN_READ_PAGE_BYTES: usize = 1;
const MCP_READ_OFFSET_ARG: &str = "offset";
const MCP_READ_LIMIT_ARG: &str = "limit";
const MCP_CONTENT_DIGEST_ARG: &str = "contentDigest";
const MCP_CONTENT_DIGEST_MISSING: &str = "MCP paged read requires a content digest";
const MCP_CONTENT_DIGEST_MISMATCH: &str = "MCP paged read input changed between pages";
const SHA256_HEX_BYTES: usize = 64;
const MCP_READ_RANGE_INVALID: &str = "invalid MCP read byte range";
const MCP_READ_RANGE_BOUNDARY: &str = "MCP read offset must be a UTF-8 boundary";
const MCP_READ_LIMIT_BOUNDARY: &str = "MCP read limit must include a full UTF-8 character";
const MCP_RECEIPT_PATH_FIELDS: [&str; 3] = ["appliedPaths", "conflictedPaths", "skippedPaths"];
const MCP_RECEIPT_INITIAL_PATHS: usize = 256;
const MCP_VALUE_OVERHEAD_BYTES: usize = 16;
const MCP_JSON_SEPARATOR_BYTES: usize = 1;
const MCP_JSON_ESCAPE_MULTIPLIER: usize = 6;
const MCP_PARTIAL_FAILURE_BUDGET_DIVISOR: usize = 2;
const MCP_EMBEDDED_REPLY_COPIES: usize = 2;
const MCP_INTEGRATION_PREVIEW_TEXT_BYTES: usize = 2048;
const MCP_TRUNCATION_WARNING: &str = "MCP tool output was truncated to the reply limit";
const MCP_RESPONSE_TOO_LARGE: &str = "MCP tool response exceeds the reply limit";
const MCP_REQUEST_ID_TOO_LARGE: &str = "MCP request id exceeds the byte limit";
const REBASE_PARSE_TOOL: &str = "git.rebase.parse";
const REBASE_EXECUTE_TOOL: &str = "git.rebase.execute";
const INITIAL_GRAPH_TOOL: &str = "graph.initial";
const TRACKER_ASSET_TOOL: &str = "issue.tracker.asset";
const TRACKER_ASSET_TOO_LARGE_CODE: &str = "mcp_asset_too_large";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    jsonrpc: String,
    method: String,
    #[serde(default, deserialize_with = "deserialize_id")]
    id: Option<Value>,
    #[serde(default)]
    params: Option<Value>,
}

fn deserialize_id<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToolCall {
    name: String,
    #[serde(default = "empty_arguments")]
    arguments: Value,
    #[serde(default)]
    _meta: Option<Value>,
}

struct ReadRange {
    offset: usize,
    limit: usize,
    expected_digest: Option<String>,
}

#[derive(Serialize)]
struct Tool {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
    #[serde(skip)]
    command: clap::Command,
}

struct PreviewReceipt {
    payload: Value,
    expires_at: Instant,
}

#[derive(Default)]
struct PreviewReceipts(BTreeMap<String, PreviewReceipt>);

impl PreviewReceipts {
    fn expire(&mut self) {
        let now = Instant::now();
        self.0.retain(|_, receipt| receipt.expires_at > now);
    }

    fn issue(&mut self, payload: Value) -> Result<String, Error> {
        let mut bytes = [0; RECEIPT_BYTES];
        getrandom::fill(&mut bytes).map_err(|error| Error::Repo {
            operation: RECEIPT_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        let token = URL_SAFE_NO_PAD.encode(bytes);
        self.expire();
        if self.0.len() >= MAX_PENDING_PREVIEW_RECEIPTS {
            let oldest = self
                .0
                .iter()
                .min_by_key(|(_, receipt)| receipt.expires_at)
                .map(|(token, _)| token.clone())
                .ok_or_else(|| Error::Validation {
                    reason: RECEIPT_CAPACITY_INCONSISTENT.to_owned(),
                })?;
            self.0.remove(&oldest);
        }
        self.0.insert(
            token.clone(),
            PreviewReceipt { payload, expires_at: Instant::now() + RECEIPT_LIFETIME },
        );
        Ok(token)
    }

    fn confirm(&mut self, tool: &str, arguments: &mut Value) -> Result<(), Error> {
        if !matches!(tool, INTEGRATE_RUN_TOOL | INTEGRATE_UNDO_TOOL) {
            return Ok(());
        }
        let object =
            arguments.as_object_mut().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        if object.get(CONFIRM_ARGUMENT) != Some(&Value::Bool(true)) {
            return Err(argument_error(INVALID_TOOL_PARAMS));
        }
        let token = object
            .remove(PREVIEW_RECEIPT_ARGUMENT)
            .and_then(|value| value.as_str().map(str::to_owned))
            .ok_or_else(|| argument_error(PREVIEW_RECEIPT_REQUIRED))?;
        let expected = receipt_payload(tool, object)?;
        self.expire();
        if self.0.get(&token).map(|receipt| &receipt.payload) != Some(&expected) {
            return Err(argument_error(PREVIEW_RECEIPT_REQUIRED));
        }
        self.0.remove(&token);
        Ok(())
    }

    fn attach(&mut self, tool: &str, id: &Value, output: &mut Output) -> Result<(), Error> {
        self.expire();
        if tool == INTEGRATE_PREVIEW_TOOL {
            let preview: BranchIntegrationPreview =
                serde_json::from_value(output.result.clone()).map_err(json_error)?;
            output.result["candidates"] = json!([]);
            output.result["previewReceipts"] = json!([]);
            let mut truncated =
                truncate_string(&mut output.text, MCP_INTEGRATION_PREVIEW_TEXT_BYTES);
            let original_warning = output.warning.clone();
            output.warning = Some(MCP_TRUNCATION_WARNING.to_owned());
            for candidate in &preview.candidates {
                let receipt_count = output.result["previewReceipts"]
                    .as_array()
                    .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                    .len();
                if receipt_count + INTEGRATION_OPERATIONS.len() > MAX_PENDING_PREVIEW_RECEIPTS {
                    truncated = true;
                    break;
                }
                let candidate_value = serde_json::to_value(candidate).map_err(json_error)?;
                let candidates = output.result["candidates"]
                    .as_array_mut()
                    .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                candidates.push(candidate_value);
                let mut issued = Vec::with_capacity(INTEGRATION_OPERATIONS.len());
                for operation in INTEGRATION_OPERATIONS {
                    let payload = json!({
                        "source_ref": preview.source_ref,
                        "target_ref": candidate.target_ref,
                        "operation": operation,
                        "expected_source_oid": preview.source_oid,
                        "expected_target_oid": candidate.target_oid,
                    });
                    let receipt = self.issue(payload)?;
                    let receipts = output.result["previewReceipts"]
                        .as_array_mut()
                        .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                    receipts.push(json!({
                        "targetRef": candidate.target_ref,
                        "operation": operation,
                        "previewReceipt": &receipt,
                    }));
                    issued.push(receipt);
                }
                let reply = Reply::from_output(output);
                let response = tool_response_value(id, &reply, false)?;
                if serde_json::to_vec(&response).map_err(json_error)?.len()
                    > MCP_OUTPUT_BUDGET_BYTES
                {
                    output.result["candidates"]
                        .as_array_mut()
                        .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                        .pop();
                    let receipts = output.result["previewReceipts"]
                        .as_array_mut()
                        .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                    for token in issued {
                        receipts.pop();
                        self.0.remove(&token);
                    }
                    truncated = true;
                    break;
                }
            }
            if !truncated && output.text.len() <= MCP_OUTPUT_BUDGET_BYTES {
                output.warning = original_warning;
            }
        } else if tool == INTEGRATE_UNDO_PREVIEW_TOOL {
            let payload = json!({
                "branch_ref": output.result["branchRef"],
                "expected_current_oid": output.result["expectedCurrentOid"],
                "previous_oid": output.result["previousOid"],
            });
            let receipt = self.issue(payload)?;
            output.result["previewReceipt"] = json!(receipt);
        }
        Ok(())
    }
}

fn receipt_payload(tool: &str, object: &Map<String, Value>) -> Result<Value, Error> {
    let names: &[&str] = if tool == INTEGRATE_RUN_TOOL {
        &["source_ref", "target_ref", "operation", "expected_source_oid", "expected_target_oid"]
    } else {
        &["branch_ref", "expected_current_oid", "previous_oid"]
    };
    let mut payload = Map::new();
    for name in names {
        let value = object.get(*name).ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        payload.insert((*name).to_owned(), value.clone());
    }
    Ok(Value::Object(payload))
}

fn empty_arguments() -> Value {
    json!({})
}

pub async fn serve(
    global: &GlobalArgs,
    authorize_conflict_operations: bool,
    authorize_retention_set: bool,
    allow_path_inspection: bool,
) -> Result<(), Error> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut input = stdin.lock();
    let mut output = stdout.lock();
    let tools = tools(
        global,
        authorize_conflict_operations,
        allow_path_inspection,
        authorize_retention_set,
    );
    let mut receipts = PreviewReceipts::default();
    let conflict_host = OnceCell::new();
    let served = async {
        while let Some(frame) = read_frame(&mut input)? {
            let response = match frame {
                Ok(bytes) => process(&bytes, global, &tools, &mut receipts, &conflict_host).await?,
                Err(Some(id)) => Some(rpc_error(id, INVALID_REQUEST, OVERSIZED_FRAME)),
                Err(None) => Some(rpc_error(Value::Null, PARSE_ERROR, OVERSIZED_FRAME)),
            };
            if let Some(response) = response {
                write_frame(&mut output, &response)?;
            }
        }
        Ok::<(), Error>(())
    }
    .await;
    let stopped = match conflict_host.into_inner() {
        Some(host) => host.shutdown().await,
        None => Ok(()),
    };
    served.and(stopped)
}

fn tools(
    global: &GlobalArgs,
    authorize_conflict_operations: bool,
    allow_path_inspection: bool,
    authorize_retention_set: bool,
) -> Vec<Tool> {
    let mut result = Vec::new();
    collect_tools(
        &Cli::command(),
        &mut Vec::new(),
        &mut result,
        global,
        authorize_conflict_operations,
        allow_path_inspection,
        authorize_retention_set,
    );
    result
}

fn collect_tools(
    command: &clap::Command,
    path: &mut Vec<String>,
    result: &mut Vec<Tool>,
    global: &GlobalArgs,
    authorize_conflict_operations: bool,
    allow_path_inspection: bool,
    authorize_retention_set: bool,
) {
    for child in command.get_subcommands() {
        path.push(child.get_name().to_owned());
        let name = path.join(".");
        let excluded = name == EXCLUDED_TOOL
            || EXCLUDED_REPOSITORY_TOOLS.contains(&name.as_str())
            || EXCLUDED_OPERATOR_TOOLS.contains(&name.as_str());
        if !excluded {
            let has_subcommands = child.get_subcommands().next().is_some();
            if (!has_subcommands
                || child.get_arguments().next().is_some()
                || name == EXECUTABLE_PARENT_TOOL)
                && tool_available(
                    &name,
                    global,
                    authorize_conflict_operations,
                    allow_path_inspection,
                    authorize_retention_set,
                )
            {
                result.push(Tool {
                    input_schema: tool_schema(&name, child),
                    name,
                    description: child.get_about().map(ToString::to_string),
                    command: child.clone(),
                });
            }
            if has_subcommands {
                collect_tools(
                    child,
                    path,
                    result,
                    global,
                    authorize_conflict_operations,
                    allow_path_inspection,
                    authorize_retention_set,
                );
            }
        }
        path.pop();
    }
}

fn tool_available(
    name: &str,
    global: &GlobalArgs,
    authorize_conflict_operations: bool,
    allow_path_inspection: bool,
    authorize_retention_set: bool,
) -> bool {
    !EXCLUDED_AGENT_MODEL_TOOLS.contains(&name)
        && !EXCLUDED_AGENT_INTERACTION_TOOLS.contains(&name)
        && (authorize_conflict_operations || !AUTHORIZED_CONFLICT_TOOLS.contains(&name))
        && (!PATH_INSPECTION_TOOLS.contains(&name)
            || (allow_path_inspection && global.remote.is_none()))
        && (authorize_retention_set || name != AUTHORIZED_RETENTION_TOOL)
        && !OPERATOR_ONLY_TOOLS.contains(&name)
        && (!name.starts_with(REVIEW_TOOL_PREFIX) || global.remote.is_none())
        && (!name.starts_with(PREVIEW_TOOL_PREFIX) || global.remote.is_none())
        && (!PATH_KEYED_TRACKER_TOOLS.contains(&name)
            || global.remote.is_none()
            || global.ssh_host.is_some())
        && (!LOCAL_WORKDIR_FILE_TOOLS.contains(&name) || global.remote.is_none())
        && (!REMOTE_PR_HIDDEN_TOOLS.contains(&name) || global.remote.is_none())
        && (!GRANTED_PROVIDER_TOOLS.contains(&name)
            || (global.remote.is_some() && global.grant.is_some()))
}

fn tool_schema(tool: &str, command: &clap::Command) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for arg in command.get_arguments() {
        let name = arg.get_id().as_str();
        if (GRANTED_PROVIDER_TOOLS.contains(&tool)
            && (name == PROVIDER_TOKEN_ENV || name == PROVIDER_REMOTE_ID))
            || (RESOURCE_DIR_TOOLS.contains(&tool) && name == RESOURCE_DIR_ARG)
            || (tool == AGENT_RUN_AUTHOR_TOOL && name == ANTIGRAVITY_ACCOUNT_ARG)
            || (tool == BRANCH_DELETE_TOOL && REMOTE_BRANCH_ARGS.contains(&name))
        {
            continue;
        }
        if required_in_tool(tool, arg) {
            required.push(name.to_owned());
        }
        let mut field = match arg.get_action() {
            ArgAction::SetTrue | ArgAction::SetFalse => {
                json!({"type": "boolean"})
            }
            ArgAction::Count => {
                json!({"type": "integer", "minimum": 0, "maximum": MAX_FORCE_FLAGS})
            }
            ArgAction::Append => {
                json!({"type": "array", "items": {"type": "string"}})
            }
            _ if arg.get_num_args().is_some_and(|range| range.max_values() > 1) => {
                json!({"type": "array", "items": {"type": "string"}})
            }
            _ if numeric_arg(arg) => json!({"type": "integer"}),
            _ => json!({"type": "string"}),
        };
        if matches!(tool, INTEGRATE_RUN_TOOL | INTEGRATE_UNDO_TOOL) && name == CONFIRM_ARGUMENT {
            field["const"] = json!(true);
        }
        if field["type"] == "array" {
            let minimum = if required_in_tool(tool, arg) {
                match arg.get_num_args() {
                    Some(range) => range.min_values().max(MIN_EMITTED_VALUES),
                    None => MIN_EMITTED_VALUES,
                }
            } else {
                0
            };
            field["minItems"] = json!(minimum);
            field["maxItems"] = json!(max_array_items(tool, command, arg));
        }
        if rejects_empty_value(arg) {
            if field["type"] == "array" {
                field["items"]["minLength"] = json!(1);
            } else if field["type"] == "string" {
                field["minLength"] = json!(1);
            }
        }
        if tool == CONFLICT_RESOLVE_TOOL && name == "resolutions" {
            field["maxLength"] = json!(MAX_LINE_BYTES - MCP_FRAME_OVERHEAD_BYTES);
        }
        let possible: Vec<_> = arg
            .get_possible_values()
            .into_iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| value.get_name().to_owned())
            .collect();
        if !possible.is_empty() && field["type"] == "string" {
            field["enum"] = json!(possible);
        }
        if let Some(help) = arg.get_help() {
            field["description"] = json!(help.to_string());
        }
        properties.insert(name.to_owned(), field);
    }
    if matches!(tool, INTEGRATE_RUN_TOOL | INTEGRATE_UNDO_TOOL) {
        properties.insert(
            PREVIEW_RECEIPT_ARGUMENT.to_owned(),
            json!({"type": "string", "minLength": 1, "description": "Receipt from the matching preview tool"}),
        );
        required.push(PREVIEW_RECEIPT_ARGUMENT.to_owned());
    }
    if is_paged_read(tool) {
        properties.insert(MCP_READ_OFFSET_ARG.to_owned(), json!({"type": "integer", "minimum": 0}));
        properties.insert(
            MCP_READ_LIMIT_ARG.to_owned(),
            json!({"type": "integer", "minimum": MCP_MIN_READ_PAGE_BYTES, "maximum": MCP_READ_PAGE_BYTES}),
        );
        if matches!(tool, REBASE_PARSE_TOOL | INITIAL_GRAPH_TOOL) {
            properties.insert(
                MCP_CONTENT_DIGEST_ARG.to_owned(),
                json!({"type": "string", "minLength": SHA256_HEX_BYTES, "maxLength": SHA256_HEX_BYTES}),
            );
        }
    }
    let mut schema = json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false});
    let groups: Vec<_> = command
        .get_groups()
        .filter(|group| group.is_required_set())
        .map(|group| {
            let names: BTreeSet<_> = group.get_args().map(|arg| arg.as_str()).collect();
            let choices: Vec<_> = command
                .get_arguments()
                .filter(|arg| names.contains(arg.get_id().as_str()))
                .map(emitted_arg_clause)
                .collect();
            (choices, group.clone().is_multiple())
        })
        .filter(|(choices, _)| !choices.is_empty())
        .collect();
    if groups.len() == 1 {
        for (choices, multiple) in groups {
            let keyword = if multiple { "anyOf" } else { "oneOf" };
            schema[keyword] = json!(choices);
        }
    } else if !groups.is_empty() {
        schema["allOf"] = json!(
            groups
                .into_iter()
                .map(|(choices, multiple)| {
                    if multiple { json!({"anyOf": choices}) } else { json!({"oneOf": choices}) }
                })
                .collect::<Vec<_>>()
        );
    }
    let source = match tool {
        FILE_SAVE_TOOL | FILE_APPLY_SUGGESTION_TOOL => Some("request"),
        PATCH_APPLY_TOOL => Some("patch"),
        REBASE_PARSE_TOOL | REBASE_EXECUTE_TOOL => Some("plan"),
        CONFLICT_RESOLVE_TOOL => Some("resolutions"),
        _ => None,
    };
    if let Some(source) = source {
        let source_clause =
            json!({"anyOf": [{"required": [source]}, {"required": [INPUT_FILE_ARG]}]});
        if let Some(all_of) = schema["allOf"].as_array_mut() {
            all_of.push(source_clause);
        } else {
            schema["allOf"] = json!([source_clause]);
        }
    }
    if tool == AGENT_RUN_AUTHOR_TOOL {
        let selection = json!({"anyOf": [{"required": ["run_id"]}, {"required": ["title"]}]});
        if let Some(all_of) = schema["allOf"].as_array_mut() {
            all_of.push(selection);
        } else {
            schema["allOf"] = json!([selection]);
        }
    }
    if matches!(tool, LAYER_FETCH_TOOL | LAYER_REMOVE_TOOL) {
        let selection = json!({"anyOf": [
            {"required": ["name"]},
            {"required": ["all"], "properties": {"all": {"const": true}}}
        ]});
        if let Some(all_of) = schema["allOf"].as_array_mut() {
            all_of.push(selection);
        } else {
            schema["allOf"] = json!([selection]);
        }
    }
    let mut conflicts = BTreeMap::new();
    for arg in command.get_arguments() {
        for other in command.get_arg_conflicts_with(arg) {
            add_conflict(&mut conflicts, arg, other);
        }
        if arg.is_exclusive_set() {
            for other in command.get_arguments() {
                add_conflict(&mut conflicts, arg, other);
            }
        }
    }
    for group in command.get_groups().filter(|group| !(*group).clone().is_multiple()) {
        let names: BTreeSet<_> = group.get_args().map(|arg| arg.as_str()).collect();
        let members: Vec<_> =
            command.get_arguments().filter(|arg| names.contains(arg.get_id().as_str())).collect();
        for (index, first) in members.iter().enumerate() {
            for other in members.iter().skip(index + 1) {
                add_conflict(&mut conflicts, first, other);
            }
        }
    }
    let exclusions: Vec<_> = conflicts
        .into_iter()
        .map(|(_, (first, second))| {
            json!({"not": {"allOf": [emitted_arg_clause(first), emitted_arg_clause(second)]}})
        })
        .collect();
    if !exclusions.is_empty() {
        if let Some(all_of) = schema["allOf"].as_array_mut() {
            all_of.extend(exclusions);
        } else {
            schema["allOf"] = json!(exclusions);
        }
    }
    if tool == LOG_TOOL {
        let optional_booleans: Vec<_> = command
            .get_arguments()
            .filter(|arg| matches!(arg.get_action(), ArgAction::SetTrue))
            .map(|arg| arg.get_id().as_str())
            .collect();
        let exclusions = (MIN_EMITTED_VALUES + MIN_EMITTED_VALUES
            ..=command.get_arguments().count())
            .flat_map(|property_count| {
                let joint_limit = MAX_ARGUMENTS
                    - MIN_EMITTED_VALUES
                    - (property_count - MIN_EMITTED_VALUES - MIN_EMITTED_VALUES);
                let optional_booleans = &optional_booleans;
                (MIN_EMITTED_VALUES..=joint_limit).flat_map(move |paths_min| {
                    let refs_min = joint_limit - paths_min + MIN_EMITTED_VALUES;
                    (0_u32..(1_u32 << optional_booleans.len())).map(move |false_mask| {
                        let boolean_clauses: Vec<_> = optional_booleans
                            .iter()
                            .enumerate()
                            .map(|(index, name)| {
                                let is_false = json!({
                                    "required": [name],
                                    "properties": {(*name): {"const": false}}
                                });
                                if false_mask & (1 << index) == 0 {
                                    json!({"not": is_false})
                                } else {
                                    is_false
                                }
                            })
                            .collect();
                        json!({"not": {"allOf": [
                            {"required": [LOG_REFS_ARG, LOG_PATHS_ARG]},
                            {"minProperties": property_count + false_mask.count_ones() as usize},
                            {"properties": {
                                (LOG_REFS_ARG): {"minItems": refs_min},
                                (LOG_PATHS_ARG): {"minItems": paths_min}
                            }},
                            {"allOf": boolean_clauses}
                        ]}})
                    })
                })
            })
            .collect::<Vec<_>>();
        if let Some(all_of) = schema["allOf"].as_array_mut() {
            all_of.extend(exclusions);
        } else {
            schema["allOf"] = json!(exclusions);
        }
    }
    schema
}

fn emitted_arg_clause(arg: &Arg) -> Value {
    let name = arg.get_id().as_str();
    match arg.get_action() {
        ArgAction::SetTrue => json!({"required": [name], "properties": {(name): {"const": true}}}),
        ArgAction::SetFalse => {
            json!({"required": [name], "properties": {(name): {"const": false}}})
        }
        ArgAction::Count => {
            json!({"required": [name], "properties": {(name): {"minimum": MIN_EMITTED_VALUES}}})
        }
        ArgAction::Append => {
            json!({"required": [name], "properties": {(name): {"minItems": MIN_EMITTED_VALUES}}})
        }
        _ if arg.get_num_args().is_some_and(|range| range.max_values() > 1) => {
            json!({"required": [name], "properties": {(name): {"minItems": MIN_EMITTED_VALUES}}})
        }
        _ => json!({"required": [name]}),
    }
}

fn required_in_tool(tool: &str, arg: &Arg) -> bool {
    arg.is_required_set()
        || (tool == LEASE_TAKE_TOOL && arg.get_id() == NESTED_COMMAND_ARG)
        || (tool == REVIEW_DRAFT_SAVE_TOOL && arg.get_id() == REVIEW_DRAFT_PAYLOAD_ARG)
}

fn positional_index(command: &clap::Command, arg: &Arg) -> Option<usize> {
    if !arg.is_positional() {
        return None;
    }
    if let Some(index) = arg.get_index() {
        return Some(index);
    }
    command
        .get_positionals()
        .filter(|other| other.get_index().is_none())
        .position(|other| other.get_id() == arg.get_id())
        .map(|position| position + FIRST_POSITIONAL_INDEX)
}

fn max_array_items(tool: &str, command: &clap::Command, arg: &Arg) -> usize {
    let other_words: usize = command
        .get_arguments()
        .filter(|other| other.get_id() != arg.get_id())
        .map(|other| match other.get_action() {
            ArgAction::Count => MAX_FORCE_FLAGS,
            _ => match (required_in_tool(tool, other), other.get_num_args()) {
                (true, Some(range)) => range.min_values().max(MIN_EMITTED_VALUES),
                _ => MIN_EMITTED_VALUES,
            },
        })
        .sum();
    let positional_separator = usize::from(if arg.is_positional() {
        arg.is_last_set() || !command.get_positionals().any(Arg::is_last_set)
    } else {
        command.get_positionals().next().is_some()
    });
    MAX_ARGUMENTS.saturating_sub(other_words + positional_separator)
}

fn add_conflict<'a>(
    conflicts: &mut BTreeMap<(String, String), (&'a Arg, &'a Arg)>,
    first: &'a Arg,
    second: &'a Arg,
) {
    let first_name = first.get_id().as_str();
    let second_name = second.get_id().as_str();
    if first_name != second_name {
        let pair = if first_name < second_name { (first, second) } else { (second, first) };
        conflicts.insert((pair.0.get_id().to_string(), pair.1.get_id().to_string()), pair);
    }
}

fn rejects_empty_value(arg: &Arg) -> bool {
    let probe = clap::Command::new("probe")
        .arg(Arg::new("value").long("value").value_parser(arg.get_value_parser().clone()));
    probe.try_get_matches_from(["probe", "--value="]).is_err()
}

fn numeric_arg(arg: &clap::Arg) -> bool {
    let parser = arg.get_value_parser().type_id();
    signed_numeric_arg(arg)
        || parser == clap::builder::ValueParser::from(clap::value_parser!(u32)).type_id()
        || parser == clap::builder::ValueParser::from(clap::value_parser!(u64)).type_id()
        || parser == clap::builder::ValueParser::from(clap::value_parser!(usize)).type_id()
}

fn signed_numeric_arg(arg: &clap::Arg) -> bool {
    arg.get_value_parser().type_id()
        == clap::builder::ValueParser::from(clap::value_parser!(i64)).type_id()
}

async fn process(
    bytes: &[u8],
    global: &GlobalArgs,
    tools: &[Tool],
    receipts: &mut PreviewReceipts,
    conflict_host: &OnceCell<agent_conflict::ConflictHost>,
) -> Result<Option<Value>, Error> {
    let value: Value = match serde_json::from_slice(bytes) {
        Ok(value) => value,
        Err(_) => return Ok(Some(rpc_error(Value::Null, PARSE_ERROR, INVALID_FRAME))),
    };
    let request: Request = match serde_json::from_value(value) {
        Ok(request) => request,
        Err(_) => return Ok(Some(rpc_error(Value::Null, INVALID_REQUEST, INVALID_FRAME))),
    };
    let Some(id) = request.id else {
        return Ok(None);
    };
    if !valid_id(&id) {
        return Ok(Some(rpc_error(Value::Null, INVALID_REQUEST, INVALID_ID)));
    }
    if serde_json::to_vec(&id).map_err(json_error)?.len() > MAX_REQUEST_ID_BYTES {
        return Ok(Some(rpc_error(Value::Null, INVALID_REQUEST, MCP_REQUEST_ID_TOO_LARGE)));
    }
    if request.jsonrpc != gitvane_core::rpc::JSON_RPC_VERSION {
        return Ok(Some(rpc_error(id, INVALID_REQUEST, INVALID_VERSION)));
    }
    let result = match request.method.as_str() {
        "initialize" => json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER_NAME, "version": SERVER_VERSION}
        }),
        "tools/list" => json!({"tools": tools}),
        "tools/call" => {
            return call(id, request.params, global, tools, receipts, conflict_host)
                .await
                .map(Some);
        }
        _ => return Ok(Some(rpc_error(id, METHOD_NOT_FOUND, UNKNOWN_METHOD))),
    };
    gitvane_core::rpc::success(id, result).map(Some).map_err(json_error)
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()
}

async fn call(
    id: Value,
    params: Option<Value>,
    global: &GlobalArgs,
    tools: &[Tool],
    receipts: &mut PreviewReceipts,
    conflict_host: &OnceCell<agent_conflict::ConflictHost>,
) -> Result<Value, Error> {
    let mut call: ToolCall = match params {
        Some(value) => match serde_json::from_value(value) {
            Ok(call) => call,
            Err(_) => return Ok(rpc_error(id, INVALID_PARAMS, INVALID_TOOL_PARAMS)),
        },
        None => return Ok(rpc_error(id, INVALID_PARAMS, INVALID_TOOL_PARAMS)),
    };
    let Some(tool) = tools.iter().find(|tool| tool.name == call.name) else {
        return Ok(rpc_error(id, INVALID_PARAMS, UNKNOWN_TOOL));
    };
    if let Err(error) = receipts.confirm(&call.name, &mut call.arguments) {
        return Ok(rpc_error(id, INVALID_PARAMS, &error.to_string()));
    }
    if call.arguments.get(INPUT_FILE_ARG).and_then(Value::as_str) == Some(STDIN_PATH) {
        return Ok(rpc_error(id, INVALID_PARAMS, MCP_STDIN_UNAVAILABLE));
    }
    let range = match read_range(&call.name, &mut call.arguments) {
        Ok(range) => range,
        Err(error) => return Ok(rpc_error(id, INVALID_PARAMS, &error.to_string())),
    };
    if call.name == LEASE_TAKE_TOOL
        && call
            .arguments
            .as_object()
            .is_some_and(|arguments| !arguments.contains_key(NESTED_COMMAND_ARG))
    {
        return tool_response(id, Reply::failure(&validation(NESTED_MISSING)), true);
    }
    let arguments = match tool_arguments(tool, &call.arguments) {
        Ok(arguments) => arguments,
        Err(error) => return Ok(rpc_error(id, INVALID_PARAMS, &error.to_string())),
    };
    let (mut reply, is_error) =
        match run_tool(&call.name, arguments, global, tools, conflict_host).await {
            Ok(output) if call.name == TRACKER_ASSET_TOOL => {
                return asset_tool_response(id, output);
            }
            Ok(mut output) => {
                if !output.is_error()
                    && let Err(error) = receipts.attach(&call.name, &id, &mut output)
                {
                    let failure = Failure::from(error);
                    let mut reply = Reply::failure(&failure);
                    bound_failure_reply(&mut reply)?;
                    return tool_response(id, reply, true);
                }
                if !output.is_error()
                    && let Some(range) = range
                    && let Err(error) = page_read_output(&mut output, range)
                {
                    return tool_response(id, Reply::failure(&Failure::from(error)), true);
                }
                let is_error = output.is_error();
                if is_error && bound_output(&mut output)? {
                    output = output.with_warning(Some(MCP_TRUNCATION_WARNING.to_owned()));
                }
                (Reply::from_output(&output), is_error)
            }
            Err(failure) => (Reply::failure(&failure), true),
        };
    bound_failure_reply(&mut reply)?;
    tool_response(id, reply, is_error)
}

fn is_paged_read(name: &str) -> bool {
    matches!(name, FILE_READ_TOOL | PATCH_FROM_COMMIT_TOOL | REBASE_PARSE_TOOL | INITIAL_GRAPH_TOOL)
}

fn read_range(name: &str, input: &mut Value) -> Result<Option<ReadRange>, Error> {
    if !is_paged_read(name) {
        return Ok(None);
    }
    let fields = input.as_object_mut().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
    let offset = match fields.remove(MCP_READ_OFFSET_ARG) {
        Some(value) => value.as_u64().and_then(|value| usize::try_from(value).ok()),
        None => Some(0),
    }
    .ok_or_else(|| argument_error(MCP_READ_RANGE_INVALID))?;
    let limit = match fields.remove(MCP_READ_LIMIT_ARG) {
        Some(value) => value.as_u64().and_then(|value| usize::try_from(value).ok()),
        None => Some(MCP_READ_PAGE_BYTES),
    }
    .filter(|limit| (MCP_MIN_READ_PAGE_BYTES..=MCP_READ_PAGE_BYTES).contains(limit))
    .ok_or_else(|| argument_error(MCP_READ_RANGE_INVALID))?;
    let expected_digest = if matches!(name, REBASE_PARSE_TOOL | INITIAL_GRAPH_TOOL) {
        match fields.remove(MCP_CONTENT_DIGEST_ARG) {
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|digest| digest.len() == SHA256_HEX_BYTES)
                    .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                    .to_owned(),
            ),
            None if offset > 0 => return Err(argument_error(MCP_CONTENT_DIGEST_MISSING)),
            None => None,
        }
    } else {
        None
    };
    Ok(Some(ReadRange { offset, limit, expected_digest }))
}

fn page_read_output(output: &mut Output, range: ReadRange) -> Result<(), Error> {
    let content = if matches!(output.command, REBASE_PARSE_TOOL | INITIAL_GRAPH_TOOL) {
        Cow::Owned(serde_json::to_string(&output.result).map_err(json_error)?)
    } else {
        let content = if output.command == FILE_READ_TOOL {
            match output.result.get("kind").and_then(Value::as_str) {
                Some("editable") => output.result.get("content").and_then(Value::as_str),
                Some("unavailable") => return Ok(()),
                _ => None,
            }
        } else {
            output.result.as_str()
        }
        .ok_or_else(|| Error::Repo {
            operation: JSON_OPERATION,
            path: None,
            detail: INVALID_TOOL_PARAMS.to_owned(),
        })?;
        Cow::Borrowed(content)
    };
    let digest = match output.command {
        REBASE_PARSE_TOOL => Some(
            output
                .content_digest
                .as_deref()
                .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                .to_owned(),
        ),
        INITIAL_GRAPH_TOOL => Some(format!("{:x}", Sha256::digest(content.as_bytes()))),
        _ => None,
    };
    if range.expected_digest.as_deref().is_some_and(|expected| Some(expected) != digest.as_deref())
    {
        return Err(argument_error(MCP_CONTENT_DIGEST_MISMATCH));
    }
    let total_bytes = content.len();
    if range.offset > total_bytes || !content.is_char_boundary(range.offset) {
        return Err(argument_error(MCP_READ_RANGE_BOUNDARY));
    }
    let mut end = range.offset.saturating_add(range.limit).min(total_bytes);
    while !content.is_char_boundary(end) {
        end -= 1;
    }
    if end == range.offset && end < total_bytes {
        return Err(argument_error(MCP_READ_LIMIT_BOUNDARY));
    }
    let page = content
        .get(range.offset..end)
        .ok_or_else(|| argument_error(MCP_READ_RANGE_BOUNDARY))?
        .to_owned();
    let next_offset = (end < total_bytes).then_some(end);
    if output.command == FILE_READ_TOOL {
        let fields =
            output.result.as_object_mut().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        fields.insert("content".to_owned(), json!(page));
        fields.insert("offset".to_owned(), json!(range.offset));
        fields.insert("totalBytes".to_owned(), json!(total_bytes));
        fields.insert("nextOffset".to_owned(), json!(next_offset));
    } else {
        let mut result = json!({
            "content": page,
            "offset": range.offset,
            "totalBytes": total_bytes,
            "nextOffset": next_offset
        });
        if let Some(digest) = digest {
            result[MCP_CONTENT_DIGEST_ARG] = json!(digest);
        }
        output.result = result;
    }
    Ok(())
}

pub fn asset_tool_response(id: Value, output: Output) -> Result<Value, Error> {
    let reply = Reply::from_output(&output);
    let response = tool_response_value(&id, &reply, output.is_error())?;
    if serde_json::to_vec(&response).map_err(json_error)?.len() > MCP_OUTPUT_BUDGET_BYTES {
        let failure = Failure::Remote {
            code: TRACKER_ASSET_TOO_LARGE_CODE,
            class: ErrorClass::Refused,
            message: MCP_RESPONSE_TOO_LARGE.to_owned(),
        };
        return tool_response(id, Reply::failure(&failure), true);
    }
    Ok(response)
}

pub fn bound_failure_reply(reply: &mut Reply) -> Result<(), Error> {
    bound_failure_reply_to_budget(reply, MCP_OUTPUT_BUDGET_BYTES)
}

pub fn tool_response(id: Value, mut reply: Reply, mut is_error: bool) -> Result<Value, Error> {
    let name = match &reply {
        Reply::Success { command, .. }
        | Reply::Incomplete { command, .. }
        | Reply::PartialFailure { command, .. } => *command,
        Reply::Failure { .. } => "",
    };
    let mut budget = MCP_OUTPUT_BUDGET_BYTES;
    let mut kept_receipt_paths = None;
    let mut previous_receipt_bytes = None;
    let mut minimal_receipt = false;
    loop {
        let response = tool_response_value(&id, &reply, is_error)?;
        let response_bytes = serde_json::to_vec(&response).map_err(json_error)?.len();
        if response_bytes <= MCP_OUTPUT_BUDGET_BYTES {
            return Ok(response);
        }
        if trim_ownership_reply(&mut reply)? {
            continue;
        }
        if minimal_receipt {
            return Err(Error::Repo {
                operation: JSON_OPERATION,
                path: None,
                detail: MCP_RESPONSE_TOO_LARGE.to_owned(),
            });
        }
        if !is_error && name == PATCH_APPLY_TOOL {
            let total_paths = receipt_path_count(&reply)?;
            if previous_receipt_bytes.is_some_and(|previous| response_bytes >= previous) {
                minimal_patch_receipt(&mut reply, total_paths)?;
                minimal_receipt = true;
                continue;
            }
            let keep = match kept_receipt_paths {
                Some(count) => count / 2,
                None => total_paths.min(MCP_RECEIPT_INITIAL_PATHS),
            };
            if keep == 0 {
                minimal_patch_receipt(&mut reply, total_paths)?;
                minimal_receipt = true;
                continue;
            }
            truncate_patch_receipt(&mut reply, total_paths, keep)?;
            kept_receipt_paths = Some(keep);
            previous_receipt_bytes = Some(response_bytes);
            continue;
        }
        if !is_error {
            reply = Reply::failure(&Failure::from(Error::Validation {
                reason: MCP_RESPONSE_TOO_LARGE.to_owned(),
            }));
            is_error = true;
            continue;
        }
        budget = budget.saturating_sub(
            (response_bytes - MCP_OUTPUT_BUDGET_BYTES) / MCP_EMBEDDED_REPLY_COPIES + 1,
        );
        if budget == 0 {
            return Err(Error::Repo {
                operation: JSON_OPERATION,
                path: None,
                detail: MCP_RESPONSE_TOO_LARGE.to_owned(),
            });
        }
        bound_tool_reply_to_budget(&mut reply, budget)?;
    }
}

fn tool_response_value(id: &Value, reply: &Reply, is_error: bool) -> Result<Value, Error> {
    let text = reply.to_json()?;
    let structured: Value = serde_json::from_str(&text).map_err(json_error)?;
    let result = json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": structured,
        "isError": is_error
    });
    gitvane_core::rpc::success(id, result).map_err(json_error)
}

fn trim_ownership_reply(reply: &mut Reply) -> Result<bool, Error> {
    let Reply::Success { command, result, .. } = reply else {
        return Ok(false);
    };
    if *command != OWNERS_COMMAND {
        return Ok(false);
    }
    let page: OwnershipPage = serde_json::from_value(result.clone()).map_err(json_error)?;
    let OwnershipPage::AvailablePage { mut rows, next_cursor: original_cursor } = page else {
        return Ok(false);
    };
    let next_cursor = if rows.len() > 1 {
        rows.pop();
        rows.last().map(|row| row.path_cursor.clone())
    } else if let Some(row) = rows.first_mut() {
        if !row.shrink_for_mcp() {
            return Ok(false);
        }
        original_cursor
    } else {
        return Ok(false);
    };
    *result = serde_json::to_value(OwnershipPage::AvailablePage { rows, next_cursor })
        .map_err(json_error)?;
    Ok(true)
}

fn minimal_patch_receipt(reply: &mut Reply, total_paths: usize) -> Result<(), Error> {
    let Reply::Success { result, warning, .. } = reply else {
        return Err(argument_error(INVALID_TOOL_PARAMS));
    };
    *result = json!({
        "appliedPaths": [],
        "conflictedPaths": [],
        "skippedPaths": [],
        "totalPathCount": total_paths,
        "truncated": true
    });
    *warning = None;
    Ok(())
}

fn receipt_path_count(reply: &Reply) -> Result<usize, Error> {
    let Reply::Success { result, .. } = reply else {
        return Err(argument_error(INVALID_TOOL_PARAMS));
    };
    if let Some(count) = result.get("totalPathCount").and_then(Value::as_u64) {
        return usize::try_from(count).map_err(|_| argument_error(INVALID_TOOL_PARAMS));
    }
    MCP_RECEIPT_PATH_FIELDS.iter().try_fold(0, |count, field| {
        let paths = result
            .get(field)
            .and_then(Value::as_array)
            .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        Ok(count + paths.len())
    })
}

fn truncate_patch_receipt(reply: &mut Reply, total_paths: usize, keep: usize) -> Result<(), Error> {
    let Reply::Success { result, .. } = reply else {
        return Err(argument_error(INVALID_TOOL_PARAMS));
    };
    let fields = result.as_object_mut().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
    let mut remaining = keep;
    for field in MCP_RECEIPT_PATH_FIELDS {
        let paths = fields
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        let kept = paths.len().min(remaining);
        paths.truncate(kept);
        remaining -= kept;
    }
    fields.insert("totalPathCount".to_owned(), json!(total_paths));
    fields.insert("truncated".to_owned(), json!(true));
    Ok(())
}

fn bound_tool_reply_to_budget(reply: &mut Reply, limit: usize) -> Result<(), Error> {
    let (skeleton, result, warning) = match reply {
        Reply::Success { schema_version, command, result, warning } => (
            Reply::Success {
                schema_version: *schema_version,
                command,
                result: Value::Null,
                warning: None,
            },
            result,
            warning,
        ),
        Reply::Incomplete { schema_version, code, class, message, command, result, warning } => (
            Reply::Incomplete {
                schema_version: *schema_version,
                code,
                class,
                message,
                command,
                result: Value::Null,
                warning: None,
            },
            result,
            warning,
        ),
        Reply::Failure { .. } | Reply::PartialFailure { .. } => {
            return bound_failure_reply_to_budget(reply, limit);
        }
    };
    let empty_result_bytes = serde_json::to_string(&Value::Null).map_err(json_error)?.len();
    let envelope_bytes = skeleton.to_json()?.len() - empty_result_bytes;
    let mut budget = limit
        .saturating_sub(envelope_bytes + MCP_TRUNCATION_WARNING.len() + MCP_VALUE_OVERHEAD_BYTES);
    let result_truncated = bound_value(result, &mut budget)?;
    let warning_truncated = match warning.as_mut() {
        Some(value) if budget <= MCP_VALUE_OVERHEAD_BYTES => {
            value.clear();
            true
        }
        Some(value) => bound_string(value, &mut budget)?,
        None => false,
    };
    if result_truncated || warning_truncated {
        *warning = Some(MCP_TRUNCATION_WARNING.to_owned());
    }
    Ok(())
}

fn bound_failure_reply_to_budget(reply: &mut Reply, limit: usize) -> Result<(), Error> {
    let (skeleton, message, warning, mut result) = match reply {
        Reply::Failure { schema_version, code, class, message, micro_vm_refusal, warning } => (
            Reply::Failure {
                schema_version: *schema_version,
                code: code.clone(),
                class,
                message: String::new(),
                micro_vm_refusal: *micro_vm_refusal,
                warning: None,
            },
            message,
            warning,
            None,
        ),
        Reply::PartialFailure {
            schema_version,
            code,
            class,
            message,
            micro_vm_refusal,
            command,
            result,
            warning,
        } => (
            Reply::PartialFailure {
                schema_version: *schema_version,
                code: code.clone(),
                class,
                message: String::new(),
                micro_vm_refusal: *micro_vm_refusal,
                command,
                result: Value::Null,
                warning: None,
            },
            message,
            warning,
            Some(result),
        ),
        Reply::Success { .. } | Reply::Incomplete { .. } => return Ok(()),
    };
    let empty_message_bytes = serde_json::to_string("").map_err(json_error)?.len();
    let empty_result_bytes = match result.as_ref() {
        Some(_) => serde_json::to_string(&Value::Null).map_err(json_error)?.len(),
        None => 0,
    };
    let envelope_bytes = skeleton.to_json()?.len() - empty_message_bytes - empty_result_bytes;
    let mut budget = limit
        .saturating_sub(envelope_bytes + MCP_TRUNCATION_WARNING.len() + MCP_VALUE_OVERHEAD_BYTES);
    let result_truncated = match result.as_mut() {
        Some(value) => {
            let mut result_budget = budget / MCP_PARTIAL_FAILURE_BUDGET_DIVISOR;
            let allocated = result_budget;
            let truncated = bound_value(value, &mut result_budget)?;
            budget -= allocated - result_budget;
            truncated
        }
        None => false,
    };
    let message_truncated = bound_string(message, &mut budget)?;
    let warning_truncated = match warning.as_mut() {
        Some(value) if budget <= MCP_VALUE_OVERHEAD_BYTES => {
            value.clear();
            true
        }
        Some(value) => bound_string(value, &mut budget)?,
        None => false,
    };
    if result_truncated || message_truncated || warning_truncated {
        *warning = Some(MCP_TRUNCATION_WARNING.to_owned());
    }
    Ok(())
}

pub fn bound_output(output: &mut Output) -> Result<bool, Error> {
    let mut result_budget = MCP_OUTPUT_BUDGET_BYTES
        .saturating_sub(MCP_TRUNCATION_WARNING.len() + MCP_VALUE_OVERHEAD_BYTES);
    let result_truncated = bound_value(&mut output.result, &mut result_budget)?;
    let warning_truncated = match output.warning.as_mut() {
        Some(warning) if result_budget <= MCP_VALUE_OVERHEAD_BYTES => {
            warning.clear();
            true
        }
        Some(warning) => {
            result_budget -= MCP_VALUE_OVERHEAD_BYTES;
            bound_string(warning, &mut result_budget)?
        }
        None => false,
    };
    let text_truncated = truncate_string(&mut output.text, MCP_OUTPUT_BUDGET_BYTES);
    Ok(result_truncated || warning_truncated || text_truncated)
}

fn bound_value(value: &mut Value, budget: &mut usize) -> Result<bool, Error> {
    if *budget <= MCP_VALUE_OVERHEAD_BYTES {
        *value = Value::Null;
        return Ok(true);
    }
    *budget -= MCP_VALUE_OVERHEAD_BYTES;
    match value {
        Value::String(text) => bound_string(text, budget),
        Value::Array(values) => {
            let mut truncated = false;
            let mut kept = 0;
            for value in values.iter_mut() {
                if *budget <= MCP_VALUE_OVERHEAD_BYTES {
                    truncated = true;
                    break;
                }
                truncated |= bound_value(value, budget)?;
                kept += 1;
            }
            if kept < values.len() {
                values.truncate(kept);
                values.shrink_to_fit();
                truncated = true;
            }
            Ok(truncated)
        }
        Value::Object(fields) => {
            let keys: Vec<_> = fields.keys().cloned().collect();
            let mut truncated = false;
            for key in keys {
                let key_bytes = serde_json::to_string(&key).map_err(json_error)?.len();
                if *budget <= key_bytes.saturating_add(MCP_VALUE_OVERHEAD_BYTES) {
                    fields.remove(&key);
                    truncated = true;
                    continue;
                }
                *budget -= key_bytes;
                if let Some(value) = fields.get_mut(&key) {
                    truncated |= bound_value(value, budget)?;
                }
            }
            Ok(truncated)
        }
        Value::Number(number) => {
            let additional_bytes = number
                .to_string()
                .len()
                .saturating_add(MCP_JSON_SEPARATOR_BYTES)
                .saturating_sub(MCP_VALUE_OVERHEAD_BYTES);
            if additional_bytes > *budget {
                *value = Value::Null;
                return Ok(true);
            }
            *budget -= additional_bytes;
            Ok(false)
        }
        Value::Null | Value::Bool(_) => Ok(false),
    }
}

fn bound_string(text: &mut String, budget: &mut usize) -> Result<bool, Error> {
    let encoded_bytes = serde_json::to_string(text).map_err(json_error)?.len();
    if encoded_bytes <= *budget {
        *budget -= encoded_bytes;
        return Ok(false);
    }
    let truncated = truncate_string(text, *budget / MCP_JSON_ESCAPE_MULTIPLIER);
    *budget = (*budget).saturating_sub(text.len().saturating_mul(MCP_JSON_ESCAPE_MULTIPLIER));
    Ok(truncated)
}

fn truncate_string(value: &mut String, max_bytes: usize) -> bool {
    if value.len() <= max_bytes {
        return false;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value.truncate(end);
    value.shrink_to_fit();
    true
}

fn tool_arguments(tool: &Tool, input: &Value) -> Result<Vec<String>, Error> {
    let object = input.as_object().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
    if RESOURCE_DIR_TOOLS.contains(&tool.name.as_str()) && object.contains_key(RESOURCE_DIR_ARG) {
        return Err(argument_error(RESOURCE_DIR_OVERRIDE));
    }
    if tool
        .command
        .get_arguments()
        .any(|arg| required_in_tool(&tool.name, arg) && !object.contains_key(arg.get_id().as_str()))
    {
        return Err(argument_error(INVALID_TOOL_PARAMS));
    }
    if matches!(tool.name.as_str(), INTEGRATE_RUN_TOOL | INTEGRATE_UNDO_TOOL)
        && object.get(CONFIRM_ARGUMENT) != Some(&Value::Bool(true))
    {
        return Err(argument_error(INVALID_TOOL_PARAMS));
    }
    let mut options = Vec::new();
    let mut positionals = BTreeMap::new();
    for (name, value) in object {
        if GRANTED_PROVIDER_TOOLS.contains(&tool.name.as_str()) && name == PROVIDER_TOKEN_ENV {
            return Err(argument_error(PROVIDER_TOKEN_ENV_REFUSED));
        }
        if GRANTED_PROVIDER_TOOLS.contains(&tool.name.as_str()) && name == PROVIDER_REMOTE_ID {
            return Err(argument_error(PROVIDER_REMOTE_ID_REFUSED));
        }
        if RESOURCE_DIR_TOOLS.contains(&tool.name.as_str()) && name == RESOURCE_DIR_ARG {
            return Err(argument_error(RESOURCE_DIR_OVERRIDE));
        }
        let arg = tool
            .command
            .get_arguments()
            .find(|arg| arg.get_id().as_str() == name)
            .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
        let mut words = Vec::new();
        match arg.get_action() {
            ArgAction::SetTrue => {
                let selected =
                    value.as_bool().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                if selected {
                    words.push(option_name(arg).map_err(argument_error)?);
                }
            }
            ArgAction::SetFalse => {
                let selected =
                    value.as_bool().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                if !selected {
                    words.push(option_name(arg).map_err(argument_error)?);
                }
            }
            ArgAction::Count => {
                let count = value.as_u64().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                if count > MAX_FORCE_FLAGS as u64 {
                    return Err(argument_error(INVALID_TOOL_PARAMS));
                }
                for _ in 0..count {
                    words.push(option_name(arg).map_err(argument_error)?);
                }
            }
            ArgAction::Append => {
                let values = value.as_array().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                for value in values {
                    words.push(
                        value
                            .as_str()
                            .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                            .to_owned(),
                    );
                }
            }
            _ if arg.get_num_args().is_some_and(|range| range.max_values() > 1) => {
                let values = value.as_array().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?;
                for value in values {
                    words.push(
                        value
                            .as_str()
                            .ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?
                            .to_owned(),
                    );
                }
            }
            _ if signed_numeric_arg(arg) => {
                words.push(
                    value.as_i64().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?.to_string(),
                );
            }
            _ if numeric_arg(arg) => {
                words.push(
                    value.as_u64().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?.to_string(),
                );
            }
            _ => words.push(
                value.as_str().ok_or_else(|| argument_error(INVALID_TOOL_PARAMS))?.to_owned(),
            ),
        }
        if let Some(index) = positional_index(&tool.command, arg) {
            positionals.insert(index, (arg.is_last_set(), words));
        } else if matches!(arg.get_action(), ArgAction::Append | ArgAction::Set) {
            let flag = option_name(arg).map_err(argument_error)?;
            for word in words {
                options.push(format!("{flag}={word}"));
            }
        } else {
            options.extend(words);
        }
    }
    if !positionals.is_empty() {
        let has_last_positional = tool.command.get_positionals().any(Arg::is_last_set);
        let mut first = true;
        for (is_last, words) in positionals.into_values() {
            if words.is_empty() {
                continue;
            }
            let separated = is_last || (first && !has_last_positional);
            if separated {
                options.push("--".to_owned());
            } else if words.iter().any(|word| word.starts_with(OPTION_PREFIX)) {
                return Err(argument_error(OPTION_LIKE_POSITIONAL));
            }
            options.extend(words);
            first = false;
        }
    }
    if options.len() > MAX_ARGUMENTS {
        return Err(argument_error(TOO_MANY_ARGUMENTS));
    }
    Ok(options)
}

fn argument_error(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn option_name(arg: &clap::Arg) -> Result<String, &'static str> {
    if let Some(long) = arg.get_long() {
        return Ok(format!("--{long}"));
    }
    if let Some(short) = arg.get_short() {
        return Ok(format!("-{short}"));
    }
    Err(INVALID_TOOL_PARAMS)
}

async fn run_tool(
    name: &str,
    arguments: Vec<String>,
    global: &GlobalArgs,
    tools: &[Tool],
    conflict_host: &OnceCell<agent_conflict::ConflictHost>,
) -> Result<Output, Failure> {
    let cli = parse_tool(name, arguments, global)?;
    match cli.command {
        Command::Agent {
            command:
                AgentCommand::Conflict {
                    command:
                        command @ (agent_conflict::ConflictCommand::Available
                        | agent_conflict::ConflictCommand::Dispatch { .. }),
                },
        } => {
            let host = conflict_host
                .get_or_try_init(|| agent_conflict::initialize_host(&cli.global))
                .await?;
            let target = Target::open(&cli.global).await?;
            let local = target.local()?;
            agent_conflict::run_with_services(
                command,
                local,
                Some(host.services()),
                agent_conflict::DispatchResponse::Submitted,
            )
            .await
        }
        Command::Lease { command: LeaseCommand::Take { owner, task, command } } => {
            let mut nested = parse_nested(command, global, tools)?;
            if nested_stdin_input(&nested.command) {
                return Err(validation(MCP_STDIN_UNAVAILABLE));
            }
            if let Command::Log {
                limit,
                follow: None,
                path: None,
                pickaxe_string: None,
                pickaxe_regex: None,
                ..
            } = &mut nested.command
            {
                *limit =
                    Some(limit.map_or(MCP_LOG_PAGE_LIMIT, |value| value.min(MCP_LOG_PAGE_LIMIT)));
            }
            let target = Target::open(&cli.global).await?;
            let output = lease::take_in_process(&target, &owner, &task, |handoff| async move {
                run_contained(nested.command, &nested.global, Some(handoff)).await
            })
            .await;
            let closed = target.close().await;
            Failure::settle(output, closed)
        }
        Command::Log {
            limit,
            cursor,
            graph,
            author,
            since,
            until,
            oneline,
            follow,
            refs,
            pickaxe_string,
            pickaxe_regex,
            path,
            paths,
        } => {
            let bounded_limit = if follow.is_some()
                || path.is_some()
                || !paths.is_empty()
                || pickaxe_string.is_some()
                || pickaxe_regex.is_some()
            {
                limit
            } else {
                Some(limit.map_or(MCP_LOG_PAGE_LIMIT, |value| value.min(MCP_LOG_PAGE_LIMIT)))
            };
            run_contained(
                Command::Log {
                    limit: bounded_limit,
                    cursor,
                    graph,
                    author,
                    since,
                    until,
                    oneline,
                    follow,
                    refs,
                    pickaxe_string,
                    pickaxe_regex,
                    path,
                    paths,
                },
                &cli.global,
                None,
            )
            .await
        }
        command => run_contained(command, &cli.global, None).await,
    }
}

fn nested_stdin_input(command: &Command) -> bool {
    let input_file = match command {
        Command::Git {
            command: GitCommand::File { command: FileCommand::Save { input_file, .. } },
        }
        | Command::Git {
            command: GitCommand::Patch { command: PatchCommand::Apply { input_file, .. } },
        }
        | Command::Git {
            command: GitCommand::Rebase { command: RebasePlanCommand::Parse { input_file, .. } },
        }
        | Command::Git {
            command: GitCommand::Rebase { command: RebasePlanCommand::Execute { input_file, .. } },
        }
        | Command::Git {
            command:
                GitCommand::Conflicts { command: ConflictPlanCommand::ResolvePlan { input_file, .. } },
        } => input_file,
        _ => return false,
    };
    input_file.as_deref().and_then(std::path::Path::to_str) == Some(STDIN_PATH)
}

async fn run_contained(
    mut command: Command,
    global: &GlobalArgs,
    lease: Option<Arc<RepositoryLeaseHandoff>>,
) -> Result<Output, Failure> {
    if let Command::Pr { command: pr_command } = &mut command
        && pr_command.needs_mcp_account_scope()
        && global.remote.is_some()
    {
        let granted_id = granted_pr_account_id(global).await?;
        pr_command.enforce_mcp_account_scope(&granted_id)?;
    }
    if let Command::Flow { command } = &command
        && Box::pin(commands::flow::starts_antigravity(command, global)).await?
    {
        return Err(validation(ANTIGRAVITY_REFUSED));
    }
    if let Command::Account {
        command:
            AccountCommand::Provider {
                command: ProviderAccountCommand::Map { connection_id, full_path, remote_id, .. },
            },
    } = &command
    {
        if remote_id.is_some() {
            return Err(
                Error::ProviderRepositoryNotAdmitted { repository: full_path.clone() }.into()
            );
        }
        admit_provider_issue(global, connection_id, full_path).await?;
    }
    if let Command::Issue {
        command:
            IssueCommand::Provider {
                command:
                    ProviderIssueCommand::List { connection_id, repository, remote_id, .. }
                    | ProviderIssueCommand::Show { connection_id, repository, remote_id, .. },
            },
    } = &command
    {
        if remote_id.is_some() {
            return Err(
                Error::ProviderRepositoryNotAdmitted { repository: repository.clone() }.into()
            );
        }
        admit_provider_issue(global, connection_id, repository).await?;
    }
    commands::run_with_placement(
        command,
        global,
        git_engine::WorktreePlacement::ContainedInRepository,
        lease,
        true,
    )
    .await
}

async fn granted_pr_account_id(global: &GlobalArgs) -> Result<String, Failure> {
    let target = Target::open(global).await?;
    let remotes = match target.read(ReadOperation::Remotes {}).await {
        Ok(ReadResult::Remotes(remotes)) => Ok(remotes),
        Ok(_) => Err(Error::ProviderRepositoryNotAdmitted {
            repository: global
                .grant
                .clone()
                .ok_or_else(|| Error::Validation { reason: GLOBAL_OVERRIDE.to_owned() })?,
        }
        .into()),
        Err(error) => Err(error),
    };
    let remotes = Failure::settle(remotes, target.close().await)?;
    let sql = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let link = gitvane_core::repository_provider_links::resolve_remote_forward_link(&sql, &remotes)
        .await?;
    match link.resolution {
        shared_types::ForwardRepositoryLinkResolution::Resolved { repository } => {
            Ok(repository.provider_account_id)
        }
        _ => Err(Error::ProviderRepositoryNotAdmitted {
            repository: global
                .grant
                .clone()
                .ok_or_else(|| Error::Validation { reason: GLOBAL_OVERRIDE.to_owned() })?,
        }
        .into()),
    }
}

async fn admit_provider_issue(
    global: &GlobalArgs,
    connection_id: &str,
    repository: &str,
) -> Result<(), Failure> {
    if global.remote.is_none() || global.grant.is_none() {
        return Err(
            Error::ProviderRepositoryNotAdmitted { repository: repository.to_owned() }.into()
        );
    }
    let target = Target::open(global).await?;
    let remotes = match target.read(ReadOperation::Remotes {}).await {
        Ok(ReadResult::Remotes(remotes)) => Ok(remotes),
        Ok(_) => {
            Err(Error::ProviderRepositoryNotAdmitted { repository: repository.to_owned() }.into())
        }
        Err(error) => Err(error),
    };
    let remotes = Failure::settle(remotes, target.close().await)?;
    let store = store::open_peer_sql_store(&crate::data_dir::app_data_dir()?)?;
    let profile = store::get_provider_profile(&store, connection_id)?.ok_or_else(|| {
        Error::RecordNotFound { table: "provider profiles", detail: connection_id.to_owned() }
    })?;
    gitvane_core::provider_accounts::admit_provider_issue_repository(
        &profile, repository, &remotes,
    )?;
    Ok(())
}

fn parse_tool(name: &str, arguments: Vec<String>, global: &GlobalArgs) -> Result<Cli, Failure> {
    let mut argv = vec![OsString::from(SERVER_NAME)];
    if let Some(path) = &global.repo {
        argv.push(OsString::from("--repo"));
        argv.push(path.as_os_str().to_owned());
    }
    if let Some(path) = &global.remote {
        argv.push(OsString::from("--remote"));
        argv.push(path.as_os_str().to_owned());
    }
    if let Some(grant) = &global.grant {
        argv.push(OsString::from("--grant"));
        argv.push(OsString::from(grant));
    }
    if let Some(ssh_host) = &global.ssh_host {
        argv.push(OsString::from("--ssh-host"));
        argv.push(OsString::from(ssh_host));
    }
    argv.extend(name.split(TOOL_PATH_SEPARATOR).map(OsString::from));
    argv.extend(arguments.into_iter().map(OsString::from));
    match Cli::try_parse_from(&argv) {
        Ok(cli) if overrides_global(&cli.global, global) => Err(validation(GLOBAL_OVERRIDE)),
        Ok(mut cli) => {
            let supplied = match &cli.command {
                Command::Account {
                    command:
                        AccountCommand::Provider {
                            command: ProviderAccountCommand::Map { token_env, .. },
                        },
                } => token_env.is_some(),
                Command::Issue {
                    command:
                        IssueCommand::Provider {
                            command:
                                ProviderIssueCommand::List { token_env, .. }
                                | ProviderIssueCommand::Show { token_env, .. },
                        },
                } => token_env.is_some(),
                _ => false,
            };
            if supplied {
                return Err(validation(PROVIDER_TOKEN_ENV_REFUSED));
            }
            if let Command::Agent { command: commands::agent::AgentCommand::Run { command } } =
                &cli.command
                && commands::agent::chooses_antigravity(command)?
            {
                return Err(validation(ANTIGRAVITY_REFUSED));
            }
            if matches!(
                &cli.command,
                Command::Branch { command: BranchCommand::Delete { on_remote: Some(_), .. } }
            ) {
                return Err(validation(REMOTE_BRANCH_DELETE_REFUSED));
            }
            if RESOURCE_DIR_TOOLS.contains(&name) {
                let overridden = match &cli.command {
                    Command::Review {
                        command: commands::review::ReviewCommand::Local { command },
                    } => {
                        matches!(
                            command,
                            commands::review_local::LocalCommand::Check {
                                command: commands::review_local::CheckCommand::Run {
                                    resource_dir: Some(_),
                                    ..
                                }
                            } | commands::review_local::LocalCommand::Agent {
                                command: commands::review_local::AgentReviewCommand::Capability {
                                    resource_dir: Some(_)
                                } | commands::review_local::AgentReviewCommand::Start {
                                    resource_dir: Some(_),
                                    ..
                                }
                            }
                        )
                    }
                    _ => false,
                };
                if overridden {
                    return Err(validation(RESOURCE_DIR_OVERRIDE));
                }
            }
            cli.preserve_diff_path_separator(&argv);
            Ok(cli)
        }
        Err(error) => {
            Err(Failure::Local(Error::Validation { reason: format!("{INVALID_COMMAND}: {error}") }))
        }
    }
}

fn parse_nested(
    command: Vec<OsString>,
    global: &GlobalArgs,
    tools: &[Tool],
) -> Result<Cli, Failure> {
    let words = command
        .into_iter()
        .map(OsString::into_string)
        .collect::<Result<Vec<String>, OsString>>()
        .map_err(|_| validation(NESTED_NOT_UTF8))?;
    let (name, consumed) = nested_tool(&words, tools)?;
    if name == LEASE_TAKE_TOOL {
        return Err(validation(NESTED_TAKE));
    }
    if matches!(name, INTEGRATE_RUN_TOOL | INTEGRATE_UNDO_TOOL) {
        return Err(validation(NESTED_PREVIEW_REQUIRED));
    }
    parse_tool(name, words.into_iter().skip(consumed).collect(), global)
}

fn nested_tool<'t>(words: &[String], tools: &'t [Tool]) -> Result<(&'t str, usize), Failure> {
    let first = words.first().ok_or_else(|| validation(NESTED_MISSING))?;
    tools
        .iter()
        .find_map(|tool| {
            if tool.name == *first {
                return Some((tool.name.as_str(), 1));
            }
            let path: Vec<&str> = tool.name.split(TOOL_PATH_SEPARATOR).collect();
            let matches = words.len() >= path.len()
                && path.iter().zip(words).all(|(segment, word)| *segment == word.as_str());
            matches.then_some((tool.name.as_str(), path.len()))
        })
        .ok_or_else(|| validation(NESTED_UNKNOWN))
}

fn validation(reason: &str) -> Failure {
    Failure::Local(Error::Validation { reason: reason.to_owned() })
}

fn overrides_global(parsed: &GlobalArgs, server: &GlobalArgs) -> bool {
    parsed.repo != server.repo
        || parsed.remote != server.remote
        || parsed.grant != server.grant
        || parsed.ssh_host != server.ssh_host
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": gitvane_core::rpc::JSON_RPC_VERSION, "id": id, "error": {"code": code, "message": message}})
}

type Frame = Result<Vec<u8>, Option<Value>>;

fn read_frame(reader: &mut impl BufRead) -> Result<Option<Frame>, Error> {
    let mut frame = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().map_err(io_error)?;
        if available.is_empty() {
            return if oversized {
                Ok(Some(Err(frame_id(&frame))))
            } else if frame.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Ok(frame)))
            };
        }
        let end = available.iter().position(|byte| *byte == b'\n').map(|index| index + 1);
        let length = match end {
            Some(length) => length,
            None => available.len(),
        };
        if !oversized && frame.len().saturating_add(length) > MAX_LINE_BYTES {
            oversized = true;
        }
        if !oversized {
            frame.extend_from_slice(&available[..length]);
        }
        reader.consume(length);
        if end.is_some() {
            return if oversized { Ok(Some(Err(frame_id(&frame)))) } else { Ok(Some(Ok(frame))) };
        }
    }
}

fn frame_id(frame: &[u8]) -> Option<Value> {
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in frame.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b',' if depth == 1 => {
                if index > MAX_FRAME_ID_PREFIX_BYTES {
                    return None;
                }
                let mut prefix = frame[..index].to_vec();
                prefix.push(b'}');
                if let Ok(value) = serde_json::from_slice::<Value>(&prefix)
                    && let Some(id) = value.get("id")
                    && valid_id(id)
                    && id.to_string().len() <= MAX_REQUEST_ID_BYTES
                {
                    return Some(id.clone());
                }
            }
            _ => {}
        }
    }
    None
}

fn write_frame(writer: &mut impl Write, value: &Value) -> Result<(), Error> {
    let mut frame = serde_json::to_vec(value).map_err(json_error)?;
    frame.push(b'\n');
    write_output(writer, frame)
}

fn json_error(error: serde_json::Error) -> Error {
    Error::Repo { operation: JSON_OPERATION, path: None, detail: error.to_string() }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Repo { operation: IO_OPERATION, path: None, detail: error.to_string() }
}
