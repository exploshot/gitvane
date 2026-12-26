use sha2::{Digest, Sha256};
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowExecution, FlowNodeType};
use shared_types::release_flow::{ReleasePlanRequest, ReleasePreview, ReleaseStep};

use crate::blocking::run_blocking;
use crate::flows;

use crate::flow_service::FlowService;

const PREVIEW_OPERATION: &str = "release_preview";

impl FlowService {
    pub async fn preview_release(
        &self,
        flow_id: String,
        version: u32,
        repository_path: String,
        tag_name: Option<String>,
    ) -> Result<(ReleasePreview, String)> {
        let definition = self
            .store
            .get_flow(flow_id)
            .await?
            .versions
            .into_iter()
            .find(|saved| saved.number == version)
            .ok_or(Error::Flow { reason: FlowRejection::NotFound })?
            .definition;
        run_blocking(PREVIEW_OPERATION, move || {
            preview_definition(&definition, &repository_path, tag_name)
        })
        .await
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

fn release_steps(definition: &FlowDefinition) -> Vec<ReleaseStep> {
    let mut steps = Vec::new();
    let mut current = definition
        .nodes
        .iter()
        .find(|node| node.kind == FlowNodeType::PackageReceived)
        .map(|node| node.id.as_str());
    for _ in &definition.nodes {
        let Some(edge) = definition.edges.iter().find(|edge| Some(edge.from.as_str()) == current)
        else {
            break;
        };
        current = Some(edge.to.as_str());
        steps.extend(definition.nodes.iter().filter(|node| node.id == edge.to).filter_map(
            |node| {
                let settings = node.settings.release.clone()?;
                Some(ReleaseStep { node_id: node.id.clone(), settings })
            },
        ));
    }
    steps
}

pub fn preview_definition(
    definition: &FlowDefinition,
    repository_path: &str,
    tag_name: Option<String>,
) -> Result<(ReleasePreview, String)> {
    flows::validate(definition)?;
    let steps = release_steps(definition);
    let first_node_id = steps
        .first()
        .map(|step| step.node_id.clone())
        .ok_or(Error::Flow { reason: FlowRejection::Settings })?;
    let request = ReleasePlanRequest { steps, first_node_id, tag_name, isolation: None };
    let preview = git_engine::release_preview(
        repository_path,
        &request,
        git_engine::GitEnvironmentPolicy::HonourCaller,
    )?;
    let plan = serde_json::to_vec(&preview.plan)
        .map_err(|_| Error::Flow { reason: FlowRejection::Settings })?;
    let digest = Sha256::digest(plan).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((preview, digest))
}
