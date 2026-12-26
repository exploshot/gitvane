use std::sync::Arc;

use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::pull_request_text::{
    PullRequestText, TextWrite, read_pull_request_text, write_pull_request_text,
};
use tokio::runtime::Handle;

use super::{RuntimeFuture, run_on};
use crate::model::TextTarget;

#[derive(Clone)]
pub struct PullRequestTextAccess {
    handle: Handle,
    environment: Arc<ProviderEnvironment>,
}

impl PullRequestTextAccess {
    pub fn new(handle: Handle, environment: Arc<ProviderEnvironment>) -> Self {
        Self { handle, environment }
    }

    pub fn read(&self, target: TextTarget) -> RuntimeFuture<PullRequestText> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            read_pull_request_text(environment.provider(), &target.repository, target.number).await
        })
    }

    pub fn write(
        &self,
        target: TextTarget,
        seen: PullRequestText,
        new: PullRequestText,
    ) -> RuntimeFuture<TextWrite> {
        let environment = Arc::clone(&self.environment);
        run_on(&self.handle, async move {
            let TextTarget { repository, number } = target;
            write_pull_request_text(environment.provider(), repository, number, &seen, new).await
        })
    }
}
