use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::FlowExecution;
use shared_types::release_flow::ReleasePreview;

use crate::flow_service::FlowService;

impl FlowService {
    pub async fn preview_release(
        &self,
        _flow_id: String,
        _version: u32,
        _repository_path: String,
        _tag_name: Option<String>,
    ) -> Result<(ReleasePreview, String)> {
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    }

    pub async fn start_release(
        &self,
        _flow_id: String,
        _version: u32,
        _repository_path: String,
        _tag_name: Option<String>,
        _digest: String,
    ) -> Result<FlowExecution> {
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    }

    pub async fn preview_remaining(&self, _id: String) -> Result<(ReleasePreview, String)> {
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    }

    pub async fn resume_release(
        &self,
        _id: String,
        _expected_revision: u64,
        _digest: Option<String>,
    ) -> Result<FlowExecution> {
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    }

    pub async fn close_release(
        &self,
        _id: String,
        _expected_revision: u64,
        _put_back: bool,
    ) -> Result<FlowExecution> {
        Err(Error::Flow { reason: FlowRejection::ReleaseNotAvailableHere })
    }
}
