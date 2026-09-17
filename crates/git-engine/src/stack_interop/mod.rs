mod assembly;
mod gh_stack;
mod git_butler;
mod graphite;
mod source;

use serde::Serialize;
use shared_errors::{Error, StackRejection};
use shared_types::{
    ForeignStackTool, Stack, StackId, StackImportPreview, StackImportRecord, StackMembershipChoice,
    StackUnimportableItem,
};

use crate::stack_graph::rejected;
use crate::stack_repository::{StackRepository, STACK_ANCESTRY_MAX_COMMITS};

pub const FOREIGN_STACK_MAX_BRANCHES: usize = 4_096;
pub const FOREIGN_STACK_MAX_STACKS: usize = 1_024;
pub const FOREIGN_STACK_JSON_MAX_BYTES: u64 = 1_048_576;
pub const FOREIGN_STACK_PULL_REQUEST_INFO_MAX_BYTES: u64 = 16_777_216;
pub const FOREIGN_STACK_MAX_PULL_REQUESTS: usize = 16_384;
pub const FOREIGN_STACK_DATABASE_MAX_BYTES: u64 = 67_108_864;
pub const FOREIGN_STACK_TEXT_MAX_BYTES: usize = 1_024;

const TOOL_NOT_DETECTED_REASON: &str = "no stack metadata of the requested tool was found";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForeignStackDetection {
    pub tool: ForeignStackTool,
    pub location: String,
    pub format: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ForeignStackImportRequest<'a> {
    pub repo_path: &'a str,
    pub tool: ForeignStackTool,
    pub repository_identity: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackImportPlan {
    pub record: StackImportRecord,
    pub imported_stacks: Vec<Stack>,
    pub rewritten_existing_stacks: Vec<Stack>,
    pub emptied_existing_stack_ids: Vec<StackId>,
}

#[derive(Serialize)]
pub(crate) enum ForeignFork {
    Recorded(String),
    MergeBase,
    Missing,
}

#[derive(Serialize)]
pub(crate) struct ForeignBranch {
    pub(crate) name: String,
    pub(crate) parent: String,
    pub(crate) fork: ForeignFork,
    pub(crate) change_request_numbers: Vec<u64>,
    pub(crate) frozen: bool,
}

#[derive(Serialize)]
pub(crate) struct ForeignStack {
    pub(crate) trunk: String,
    pub(crate) trunk_fallback_ref: Option<String>,
    pub(crate) branches: Vec<ForeignBranch>,
}

#[derive(Serialize)]
pub(crate) struct ForeignRead {
    pub(crate) detection: ForeignStackDetection,
    pub(crate) stacks: Vec<ForeignStack>,
    pub(crate) skipped: Vec<StackUnimportableItem>,
}

pub fn detect_foreign_stack(
    repo_path: &str,
    tool: ForeignStackTool,
) -> Result<Option<ForeignStackDetection>, Error> {
    let repository = StackRepository::open(repo_path, STACK_ANCESTRY_MAX_COMMITS)?;
    Ok(read_foreign(&repository, tool)?.map(|read| read.detection))
}

pub fn preview_foreign_stack_import(
    request: &ForeignStackImportRequest<'_>,
    existing_stacks: &[Stack],
    previewed_at_unix_ms: i64,
) -> Result<StackImportPreview, Error> {
    let repository = StackRepository::open(request.repo_path, STACK_ANCESTRY_MAX_COMMITS)?;
    let Some(read) = read_foreign(&repository, request.tool)? else {
        return Err(Error::Validation { reason: TOOL_NOT_DETECTED_REASON.to_string() });
    };
    assembly::build_preview(
        &repository,
        read,
        request.repository_identity,
        existing_stacks,
        previewed_at_unix_ms,
    )
}

pub fn confirm_foreign_stack_import(
    request: &ForeignStackImportRequest<'_>,
    existing_stacks: &[Stack],
    preview: &StackImportPreview,
    choices: &[StackMembershipChoice],
    imported_at_unix_ms: i64,
) -> Result<StackImportPlan, Error> {
    let repository = StackRepository::open(request.repo_path, STACK_ANCESTRY_MAX_COMMITS)?;
    let rebuilt = match read_foreign(&repository, request.tool)? {
        Some(read) => assembly::build_preview(
            &repository,
            read,
            request.repository_identity,
            existing_stacks,
            imported_at_unix_ms,
        )?,
        None => return Err(state_changed(request.tool)),
    };
    if !assembly::same_preview(&rebuilt, preview) {
        return Err(state_changed(request.tool));
    }
    assembly::build_plan(&repository, rebuilt, existing_stacks, choices, imported_at_unix_ms)
}

fn read_foreign(
    repository: &StackRepository,
    tool: ForeignStackTool,
) -> Result<Option<ForeignRead>, Error> {
    let git = repository.git_repository();
    match tool {
        ForeignStackTool::GhStack => gh_stack::read(git.path()),
        ForeignStackTool::Graphite => graphite::read(git.commondir()),
        ForeignStackTool::GitButler => git_butler::read(git),
    }
}

pub(crate) fn tool_label(tool: ForeignStackTool) -> &'static str {
    match tool {
        ForeignStackTool::GhStack => gh_stack::TOOL_LABEL,
        ForeignStackTool::Graphite => graphite::TOOL_LABEL,
        ForeignStackTool::GitButler => git_butler::TOOL_LABEL,
    }
}

pub(crate) fn schema_unsupported(tool: ForeignStackTool, found: impl Into<String>) -> Error {
    rejected(StackRejection::ForeignSchemaUnsupported {
        tool: tool_label(tool).to_string(),
        found: found.into(),
    })
}

pub(crate) fn tool_busy(tool: ForeignStackTool) -> Error {
    rejected(StackRejection::ForeignToolBusy { tool: tool_label(tool).to_string() })
}

fn state_changed(tool: ForeignStackTool) -> Error {
    rejected(StackRejection::ForeignStateChanged { tool: tool_label(tool).to_string() })
}
