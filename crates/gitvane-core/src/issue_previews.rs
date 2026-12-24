use std::future::Future;
use std::sync::Arc;

use shared_errors::Error;
use shared_types::RepositoryTrackerBinding;
use workspace_runtime::issue_previews::{TrackerPreviewOperation, TrackerPreviewResult};

use crate::issue_trackers::{self, TrackerService};

pub async fn execute<F, Fut, E>(
    service: &TrackerService,
    operation: TrackerPreviewOperation,
    admitted: F,
) -> Result<TrackerPreviewResult, E>
where
    F: FnOnce(Arc<store::SqlStore>, String) -> Fut,
    Fut: Future<Output = Result<Vec<RepositoryTrackerBinding>, E>>,
    E: From<Error> + for<'a> From<&'a Error>,
{
    match operation {
        TrackerPreviewOperation::Lookup { repo_path, connection_id, issue_id, request_id } => {
            let outcome = match request_id {
                Some(request_id) => {
                    issue_trackers::preview_request_mode_admitted(
                        service,
                        repo_path,
                        connection_id,
                        issue_id,
                        request_id,
                        false,
                        admitted,
                    )
                    .await?
                }
                None => {
                    issue_trackers::preview_admitted(
                        service,
                        repo_path,
                        connection_id,
                        issue_id,
                        admitted,
                    )
                    .await?
                }
            };
            Ok(TrackerPreviewResult::Preview(outcome))
        }
        TrackerPreviewOperation::Warm { repo_path, connection_id, issue_ids, request_id } => {
            let outcomes = issue_trackers::batch_previews_admitted(
                service,
                repo_path,
                connection_id,
                issue_ids,
                request_id,
                admitted,
            )
            .await?;
            Ok(TrackerPreviewResult::Warmed(outcomes))
        }
        TrackerPreviewOperation::Refresh { repo_path, connection_id, issue_id, request_id } => {
            let outcome = issue_trackers::preview_request_mode_admitted(
                service,
                repo_path,
                connection_id,
                issue_id,
                request_id,
                true,
                admitted,
            )
            .await?;
            Ok(TrackerPreviewResult::Preview(outcome))
        }
        TrackerPreviewOperation::Sources { repo_path, issue_id } => {
            let outcomes =
                issue_trackers::sources_admitted(service, repo_path, issue_id, admitted).await?;
            Ok(TrackerPreviewResult::Sourced(outcomes))
        }
        TrackerPreviewOperation::Cancel { request_id } => {
            service.cancel_preview_request(&request_id)?;
            Ok(TrackerPreviewResult::Cancelled)
        }
    }
}
