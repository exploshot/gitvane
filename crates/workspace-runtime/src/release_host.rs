use crate::flow_execution::FlowProgress;
use shared_errors::Result;
use shared_types::agent_runtime::IsolationClass;
use shared_types::branch_integration::BranchIntegrationRequest;
use shared_types::local_checks::LocalCheckResult;
use shared_types::release_flow::{
    PromoteBranchOutcome, PromoteBranchRequest, ReleasePlanRequest, ReleasePreview, ReleasePushHook,
};
use shared_types::{PushOutcome, PushRefspecRequest, TagCreateOutcome, TagCreateRequest};
use std::{future::Future, pin::Pin};

pub type ReleaseFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

pub struct ReleaseRefState {
    pub ref_name: String,
    pub local: Option<String>,
    pub remote: Option<String>,
    pub peeled: Option<String>,
    pub parents: Vec<String>,
    pub tree: Option<String>,
    pub tag_message: Option<String>,
}

pub struct ReleaseCommandRequest {
    pub commit: String,
    pub command: String,
    pub isolation: IsolationClass,
    pub timeout_secs: u64,
}

pub trait ReleaseHost: Send + Sync {
    fn preview(&self, request: ReleasePlanRequest) -> ReleaseFuture<'_, ReleasePreview>;
    fn refs(&self, remote: String, names: Vec<String>) -> ReleaseFuture<'_, Vec<ReleaseRefState>>;
    fn push_hook(&self, remote: String) -> ReleaseFuture<'_, Option<ReleasePushHook>>;
    fn fetch(&self, remote: String) -> ReleaseFuture<'_, u32>;
    fn promote(&self, request: PromoteBranchRequest) -> ReleaseFuture<'_, PromoteBranchOutcome>;
    fn finish_conflict(
        &self,
        session: BranchIntegrationRequest,
        worktree_path: String,
    ) -> ReleaseFuture<'_, Option<String>>;
    fn tag(&self, request: TagCreateRequest) -> ReleaseFuture<'_, TagCreateOutcome>;
    fn remove_tag(&self, name: String, object: String) -> ReleaseFuture<'_, ()>;
    fn push(&self, request: PushRefspecRequest) -> ReleaseFuture<'_, PushOutcome>;
    fn run_command<'a>(
        &'a self,
        request: ReleaseCommandRequest,
        progress: &'a dyn FlowProgress,
    ) -> ReleaseFuture<'a, LocalCheckResult>;
    fn confirm_commit(&self, commit: String) -> ReleaseFuture<'_, ()>;
}
