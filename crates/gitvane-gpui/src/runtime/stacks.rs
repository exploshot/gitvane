use gitvane_core::stack_land::{RememberedLanding, StackLandApproval, StackLandRun, StackLandStop};
use providers::contract::dto::ChangeRequestState;

use crate::model::OpenPullRequest;

use super::*;

const HEAD_REVISION: &str = "HEAD";

impl RepositoryRuntime {
    pub fn stranded_by(
        &self,
        path: PathBuf,
        old_tip: String,
    ) -> RuntimeFuture<(Vec<String>, Result<Option<String>>)> {
        self.on_session(move |session| async move {
            let old_tip = resolve_revision(&session, &path, old_tip).await?;
            let new_tip = resolve_revision(&session, &path, HEAD_REVISION.to_owned()).await?;
            if new_tip == old_tip {
                return Ok((Vec::new(), Ok(None)));
            }
            let operation = DestructiveOperation::RewriteRange {
                upstream_oid: Some(new_tip),
                head_oid: old_tip,
            };
            let read = ReadOperation::DestructivePreview { operation };
            let preview = session.load(path.clone(), read).await?;
            let above = preview.into_preview_destructive_operation()?.branches_above;
            if above.is_empty() {
                return Ok((above, Ok(None)));
            }
            let stack = stack_panel::read_stack_listing(&session, path).await.map(|listing| {
                listing
                    .stacks
                    .into_iter()
                    .find(|stack| stack.nodes.iter().any(|node| above.contains(&node.branch_name)))
                    .map(|stack| stack.id.as_str().to_owned())
            });
            Ok((above, stack))
        })
    }

    pub fn recall_landings(
        &self,
        path: PathBuf,
        sink: CredentialWarningSink,
    ) -> ReadFuture<Vec<RememberedLanding>> {
        self.on_session_started(move |session| async move {
            stack_panel::recall_landings(&session, path, sink).await
        })
    }

    pub fn read_stacks(&self, path: PathBuf, wanted: Option<String>) -> ReadFuture<StackPanelData> {
        self.on_session_started(move |session| async move {
            stack_panel::read_stack_panel(&session, path, wanted).await
        })
    }

    pub fn recent_local_paths(&self) -> Vec<String> {
        self.session.service().with_snapshot(|snapshot| {
            snapshot
                .rows
                .iter()
                .filter(|row| !row.is_remote())
                .map(|row| row.path().to_owned())
                .collect()
        })
    }

    pub fn read_stack_listing(&self, path: PathBuf) -> RuntimeFuture<StackListing> {
        self.on_session(move |session| async move {
            stack_panel::read_stack_listing(&session, path).await
        })
    }

    pub fn read_stack_plan(&self, path: PathBuf) -> RuntimeFuture<Option<store::StackPlanDraft>> {
        self.on_session(
            move |session| async move { stack_panel::load_stack_plan(&session, path).await },
        )
    }

    pub fn save_stack_plan(
        &self,
        path: PathBuf,
        draft: store::StackPlanDraft,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            stack_panel::save_stack_plan(&session, path, draft).await
        })
    }

    pub fn discard_stack_plan(&self, path: PathBuf) -> RuntimeFuture<bool> {
        self.on_session(move |session| async move {
            stack_panel::discard_stack_plan(&session, path).await
        })
    }

    pub fn create_stack_from_plan(&self, path: PathBuf) -> RuntimeFuture<shared_types::Stack> {
        self.on_session(move |session| async move {
            stack_panel::create_stack_from_plan(&session, path).await
        })
    }

    pub fn read_stack_imports(&self, path: PathBuf) -> RuntimeFuture<StackImportReadout> {
        self.on_session(move |session| async move {
            stack_panel::read_import_offers(&session, path).await
        })
    }

    pub fn read_conflict_agent(
        &self,
        path: PathBuf,
        operation_id: String,
        branch_name: String,
    ) -> RuntimeFuture<ConflictAgentReadout> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let repository = conflict_agent_admission(&session, &path)?;
            conflict_agent::readout(
                session.store(),
                resolve_run_services(&run_services, &session)?.as_ref(),
                &conflict_agent_profile_root()?,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
            )
            .await
        })
    }

    pub fn follow_conflict_agent(
        &self,
        path: PathBuf,
        operation_id: String,
        branch_name: String,
        run_id: AgentRunId,
    ) -> RuntimeFuture<ConflictAgentProposal> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            let repository = conflict_agent_admission(&session, &path)?;
            conflict_agent::follow(
                session.store(),
                resolve_run_services(&run_services, &session)?.as_ref(),
                &workspace_runtime::app_data::app_data_dir()?,
                PausedNodeTarget {
                    repository: &repository,
                    operation_id,
                    branch_name: &branch_name,
                },
                run_id,
            )
            .await
        })
    }

    pub fn run_stack_plan(
        &self,
        path: PathBuf,
        plan: StackPlan,
        sink: CredentialWarningSink,
    ) -> RuntimeFuture<StackOutcome> {
        let run_services = Arc::clone(&self.run_services);
        self.on_session(move |session| async move {
            match plan {
                StackPlan::AdoptTip(stack) => {
                    stack_panel::update_stack(&session, path, stack).await?;
                }
                StackPlan::AdoptRewritten(stack, rewrites) => {
                    stack_panel::adopt_rewritten(&session, path, *stack, rewrites).await?;
                }
                StackPlan::Preview(stack, root_branch) => {
                    let preview =
                        stack_panel::preview_restack(&session, path, stack, root_branch).await?;
                    return Ok(StackOutcome::Previewed(Box::new(preview)));
                }
                StackPlan::PreviewSubmission(stack_id, root_branch) => {
                    let preview = stack_panel::preview_submission(
                        &session,
                        path,
                        stack_id.as_str().to_owned(),
                        root_branch,
                        sink,
                    )
                    .await?;
                    return Ok(StackOutcome::SubmissionPreviewed(Box::new(preview)));
                }
                StackPlan::Submit(submission) => {
                    let receipt =
                        stack_panel::confirm_submission(&session, path, *submission, sink).await?;
                    return Ok(StackOutcome::Submitted(Box::new(receipt)));
                }
                StackPlan::PreviewLand(stack_id) => {
                    let preview = stack_panel::preview_land(
                        &session,
                        path,
                        stack_id.as_str().to_owned(),
                        sink,
                    )
                    .await?;
                    return Ok(StackOutcome::LandPreviewed(Box::new(preview)));
                }
                StackPlan::ForgetLanding(stack_id) => {
                    let stack_id = stack_id.as_str().to_owned();
                    stack_panel::forget_landing(&session, path, stack_id).await?;
                }
                StackPlan::Land(offer, stop) => {
                    let run = stack_panel::land_stack(&session, path, *offer, stop, sink).await?;
                    return Ok(StackOutcome::Landed(Box::new(run)));
                }
                StackPlan::ContinueLanding(approval, stop) => {
                    let run = continue_landing(&session, path, *approval, stop, sink).await?;
                    return Ok(StackOutcome::Landed(Box::new(run)));
                }
                StackPlan::ReadLayer(preview, number) => {
                    let request =
                        stack_panel::read_land_layer(&session, path, *preview, number, sink)
                            .await?;
                    let observed = match request.state {
                        ChangeRequestState::Open => OpenPullRequest::Open {
                            head: request.head_oid,
                            updated_at: Some(request.updated_at.epoch_seconds()),
                        },
                        ChangeRequestState::Merged
                        | ChangeRequestState::Closed
                        | ChangeRequestState::Locked => OpenPullRequest::Gone,
                    };
                    return Ok(StackOutcome::LayerRead(number, observed));
                }
                StackPlan::MarkMerged { stack_id, branch_name } => {
                    stack_panel::mark_layer_merged(&session, path, stack_id, branch_name, sink)
                        .await?;
                }
                StackPlan::RecoverSubmission(stack_id) => {
                    stack_panel::recover_submission(&session, path, stack_id, sink).await?;
                    return Ok(StackOutcome::Recovered);
                }
                StackPlan::CheckUpstream(stacks, summaries, scan) => {
                    let check =
                        stack_panel::check_upstream_merges(&session, path, stacks, summaries, scan)
                            .await?;
                    return Ok(StackOutcome::UpstreamChecked(Box::new(check)));
                }
                StackPlan::Reparent(plan) => {
                    stack_panel::reparent_onto_upstream(&session, path, *plan).await?;
                }
                StackPlan::Apply(stack, preview) => {
                    stack_panel::apply_restack(&session, path, stack, *preview).await?;
                }
                StackPlan::Continue { operation_id, branch_name } => {
                    stack_panel::continue_restack(&session, path, operation_id, branch_name)
                        .await?;
                }
                StackPlan::Skip { operation_id, branch_name } => {
                    stack_panel::skip_restack_node(&session, path, operation_id, branch_name)
                        .await?;
                }
                StackPlan::ConflictAgent { operation_id, branch_name } => {
                    let repository = conflict_agent_admission(&session, &path)?;
                    let run = conflict_agent::start(
                        session.store(),
                        resolve_run_services(&run_services, &session)?.as_ref(),
                        &conflict_agent_profile_root()?,
                        PausedNodeTarget {
                            repository: &repository,
                            operation_id,
                            branch_name: &branch_name,
                        },
                        || repository.validate(),
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentStarted(run.run_id));
                }
                StackPlan::AcceptConflictAgent { operation_id, branch_name, run_id } => {
                    stack_panel::accept_conflict_agent(
                        &session,
                        path,
                        operation_id,
                        branch_name,
                        run_id,
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentSettled);
                }
                StackPlan::RejectConflictAgent { operation_id, branch_name, run_id } => {
                    let repository = conflict_agent_admission(&session, &path)?;
                    conflict_agent::discard_draft(
                        session.store().as_ref(),
                        &repository,
                        &operation_id,
                        &branch_name,
                        run_id,
                    )
                    .await?;
                    return Ok(StackOutcome::ConflictAgentSettled);
                }
                StackPlan::Abort(operation_id) => {
                    stack_panel::abort_restack(&session, path, operation_id).await?;
                }
                StackPlan::Restore(operation_id) => {
                    stack_panel::restore_backup(&session, path, operation_id).await?;
                }
                StackPlan::RefreshCheckout(operation_id) => {
                    let refresh =
                        stack_panel::refresh_checkouts(&session, path, operation_id).await?;
                    return Ok(StackOutcome::CheckoutsRefreshed(refresh.refreshed_checkouts.len()));
                }
                StackPlan::Adopt(candidate_id, into_stack_id) => {
                    stack_panel::adopt_candidate(&session, path, candidate_id, into_stack_id)
                        .await?;
                }
                StackPlan::AdoptRemote { remote_name, branches } => {
                    adopt_remote_stack(&session, path, remote_name, branches, sink).await?;
                }
                StackPlan::CheckoutRemote { remote_name, branch_name } => {
                    checkout_remote_tip(&session, path, remote_name, branch_name, sink).await?;
                }
                StackPlan::Rename(stack, name) => {
                    stack_panel::rename_stack(&session, path, stack, name).await?;
                }
                StackPlan::Import(tool, preview) => {
                    let outcome =
                        stack_panel::confirm_import(&session, path, tool, *preview, sink).await?;
                    return Ok(StackOutcome::Imported(Box::new(outcome)));
                }
            }
            Ok(StackOutcome::Done)
        })
    }
}

async fn continue_landing(
    session: &DashboardSession,
    path: PathBuf,
    mut approval: StackLandApproval,
    stop: StackLandStop,
    sink: CredentialWarningSink,
) -> Result<StackLandRun> {
    let mut fetched_again = false;
    loop {
        let request = shared_types::FetchRequest {
            remote_name: approval.preview.remote_name.clone(),
            refspecs: Vec::new(),
            prune: false,
            download_tags: false,
        };
        let operation = TransportOperation::Fetch { request };
        transport_on(session, path.clone(), operation, true, None)
            .await?
            .result
            .and_then(TransportResult::into_fetch_remote)?;
        let run = stack_panel::continue_land(
            session,
            path.clone(),
            approval,
            stop.clone(),
            Arc::clone(&sink),
        )
        .await?;
        if fetched_again || !run.receipt.trunk_missing {
            return Ok(run);
        }
        fetched_again = true;
        approval = run.approval;
    }
}
