use shared_types::provider::ProviderRequestState;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLandLine {
    pub branch: String,
    pub pull_request: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackLandDialog {
    pub subject: String,
    pub trunk: String,
    pub note: &'static str,
    pub writes: Vec<StackLandLine>,
    pub stop: Option<String>,
}

#[derive(Debug)]
pub(super) struct Landing {
    stack_id: StackId,
    numbers: Vec<u64>,
    stop: StackLandStop,
    waiting: Option<Waiting>,
}

#[derive(Debug)]
struct Waiting {
    approval: StackLandApproval,
    number: u64,
    head: String,
    updated_at: Option<i64>,
}

fn numbers_of(preview: &StackLandPreview) -> Vec<u64> {
    preview
        .requests_bottom_to_top
        .iter()
        .map(|request| request.binding.change_request_number)
        .collect()
}

fn landing_after(run: StackLandRun, stop: &StackLandStop) -> Option<Landing> {
    if run.receipt.failure.is_some() {
        return None;
    }
    let number = run
        .receipt
        .results_bottom_to_top
        .iter()
        .find(|result| result.state == StackLandState::Queued)?
        .change_request_number;
    let head = run
        .approval
        .preview
        .requests_bottom_to_top
        .iter()
        .find(|request| request.binding.change_request_number == number)?
        .binding
        .last_seen_head_oid
        .clone();
    Some(Landing {
        stack_id: run.approval.preview.stack_id.clone(),
        numbers: numbers_of(&run.approval.preview),
        stop: stop.clone(),
        waiting: Some(Waiting { approval: run.approval, number, head, updated_at: None }),
    })
}

fn state_chip(state: StackLandState, position: Option<i64>) -> StackChip {
    let (label, tone) = match state {
        StackLandState::Merged => (copy::STACK_LAND_MERGED.to_owned(), BadgeTone::Success),
        StackLandState::Closed => (copy::STACK_LAND_CLOSED.to_owned(), BadgeTone::Neutral),
        StackLandState::NotMerged => (copy::STACK_LAND_NOT_MERGED.to_owned(), BadgeTone::Warning),
        StackLandState::Uncertain => (copy::STACK_LAND_UNCERTAIN.to_owned(), BadgeTone::Warning),
        StackLandState::Stopped => (copy::STACK_LAND_STOPPED_CHIP.to_owned(), BadgeTone::Warning),
        StackLandState::Pending => (copy::STACK_LAND_PENDING.to_owned(), BadgeTone::Quiet),
        StackLandState::Queued => (copy::stack_land_queued(position), BadgeTone::Info),
    };
    chip(label, tone)
}

pub fn landing_summary(receipt: &StackLandReceipt) -> String {
    let layers = receipt.results_bottom_to_top.iter().map(|result| {
        let number = copy::stack_land_number(result.change_request_number);
        format!("{number} {}", state_chip(result.state, result.queue_position).label)
    });
    let mut summary = layers.collect::<Vec<_>>().join(", ");
    if let Some(failure) = &receipt.failure {
        summary.push_str(". ");
        summary.push_str(failure);
    }
    summary
}

fn action_line(action: StackLandAction, trunk: &str) -> String {
    match action {
        StackLandAction::Unstack => copy::STACK_LAND_UNSTACK.to_owned(),
        StackLandAction::Retarget => copy::stack_land_retarget(trunk),
        StackLandAction::Enqueue => copy::STACK_LAND_ENQUEUE.to_owned(),
        StackLandAction::Close => copy::STACK_LAND_CLOSE.to_owned(),
    }
}

impl StackModel {
    pub fn land_plan(&self) -> Result<StackPlan, StackRefusal> {
        if self.landing.is_some() {
            return Err(StackRefusal::LandingWaiting);
        }
        Ok(StackPlan::PreviewLand(self.selected()?.id.clone()))
    }

    pub fn set_land_offer(&mut self, offer: StackLandOffer, repository: String) {
        self.land_offer = Some((offer, repository));
    }

    pub fn cancel_land(&mut self) {
        self.land_offer = None;
    }

    pub fn confirm_land(&mut self) -> Option<Result<StackPlan, StackRefusal>> {
        let (offer, _) = self.land_offer.take()?;
        if self.landing.is_some() {
            return Some(Err(StackRefusal::LandingWaiting));
        }
        let stop = StackLandStop::default();
        self.landing = Some(Landing {
            stack_id: offer.preview.stack_id.clone(),
            numbers: numbers_of(&offer.preview),
            stop: stop.clone(),
            waiting: None,
        });
        Some(Ok(StackPlan::Land(Box::new(offer), stop)))
    }

    pub fn set_recalled(&mut self, landings: &[RememberedLanding]) {
        self.recalled = landings
            .iter()
            .map(|landing| (landing.stack_id.clone(), landing.state.clone().ok()))
            .collect();
    }

    pub fn forget_landing(&mut self) -> Option<StackPlan> {
        let stack_id = self.selected().ok()?.id.clone();
        if self.can_stop_landing(&stack_id) {
            self.stop_landing();
        }
        self.recalled.retain(|(id, _)| *id != stack_id);
        if self.landed.as_ref().is_some_and(|receipt| receipt.stack_id == stack_id) {
            self.landed = None;
        }
        Some(StackPlan::ForgetLanding(stack_id))
    }

    pub(super) fn remembers(&self, stack_id: &StackId) -> bool {
        self.recalled.iter().any(|(id, _)| id == stack_id)
    }

    pub fn set_landed(&mut self, stop: &StackLandStop, run: StackLandRun) {
        let current = self.landing.as_ref().map(|landing| landing.stop == *stop);
        if current == Some(false) {
            return;
        }
        self.recalled.retain(|(id, _)| *id != run.receipt.stack_id);
        self.landed = Some(run.receipt.clone());
        if current == Some(true) {
            self.landing = landing_after(run, stop);
        }
    }

    pub fn fail_landing(&mut self, stop: &StackLandStop) {
        if self.landing.as_ref().is_some_and(|landing| landing.stop == *stop) {
            self.landing = None;
        }
    }

    pub fn awaits_landing(&self) -> bool {
        self.landing.is_some()
    }

    pub fn stop_landing(&mut self) {
        if let Some(landing) = self.landing.take() {
            landing.stop.stop();
        }
    }

    pub fn stop_landing_of(&mut self, number: u64) -> bool {
        let covered =
            self.landing.as_ref().is_some_and(|landing| landing.numbers.contains(&number));
        if covered {
            self.stop_landing();
        }
        covered
    }

    pub fn landing_step(
        &mut self,
        observe: impl FnOnce(u64) -> OpenPullRequest,
    ) -> Option<StackPlan> {
        let landing = self.landing.as_mut()?;
        let waiting = landing.waiting.as_mut()?;
        let moved = match observe(waiting.number) {
            OpenPullRequest::Unreachable => false,
            OpenPullRequest::Unknown => {
                let preview = Box::new(waiting.approval.preview.clone());
                return Some(StackPlan::ReadLayer(preview, waiting.number));
            }
            OpenPullRequest::Gone => true,
            OpenPullRequest::Open { head, updated_at } => {
                let touched =
                    waiting.updated_at.zip(updated_at).is_some_and(|(seen, now)| seen != now);
                waiting.updated_at = updated_at.or(waiting.updated_at);
                head != waiting.head || touched
            }
        };
        if !moved {
            return None;
        }
        let waiting = landing.waiting.take()?;
        Some(StackPlan::ContinueLanding(Box::new(waiting.approval), landing.stop.clone()))
    }

    pub fn layer_read(&mut self, number: u64, observed: OpenPullRequest) -> Option<StackPlan> {
        let waiting = self.landing.as_ref()?.waiting.as_ref()?;
        if waiting.number != number {
            return None;
        }
        self.landing_step(|_| observed)
    }

    pub fn request_mark_merged(&mut self, branch_name: &str) -> Result<(), StackRefusal> {
        let stack = self.selected()?;
        let binding = stack
            .nodes
            .iter()
            .find(|node| node.branch_name == branch_name)
            .and_then(|node| node.provider_binding.as_ref())
            .ok_or(StackRefusal::UnknownRow)?;
        self.pending = Some(Pending::MarkMerged {
            stack_id: stack.id.as_str().to_owned(),
            branch_name: branch_name.to_owned(),
            subject: copy::stack_mark_merged_subject(
                branch_name,
                &short_oid(&binding.last_seen_head_oid),
                &stack.trunk_branch,
            ),
        });
        Ok(())
    }

    pub(super) fn can_stop_landing(&self, stack_id: &StackId) -> bool {
        self.landing.as_ref().is_some_and(|landing| landing.stack_id == *stack_id)
    }

    pub(super) fn can_continue_land(&self, stack: &Stack) -> bool {
        if self.can_stop_landing(&stack.id) {
            return false;
        }
        let unfinished = self.landed.as_ref().is_some_and(|receipt| {
            receipt.stack_id == stack.id
                && receipt.results_bottom_to_top.iter().any(|result| {
                    !matches!(result.state, StackLandState::Merged | StackLandState::Closed)
                })
        });
        let merged = |node: &StackNode| {
            node.provider_binding
                .as_ref()
                .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
        };
        unfinished
            || self.remembers(&stack.id)
            || stack.nodes.iter().any(merged) && !stack.nodes.iter().all(merged)
    }

    pub(super) fn land_state_chip(&self, stack_id: &StackId, branch: &str) -> Option<StackChip> {
        let recalled = || {
            let (_, receipt) = self.recalled.iter().find(|(id, _)| id == stack_id)?;
            receipt.as_ref()
        };
        self.landed
            .as_ref()
            .filter(|receipt| receipt.stack_id == *stack_id)
            .or_else(recalled)?
            .results_bottom_to_top
            .iter()
            .find(|result| result.branch_name == branch)
            .map(|result| state_chip(result.state, result.queue_position))
    }

    pub(super) fn land_dialog(&self) -> Option<StackLandDialog> {
        let (offer, repository) = self.land_offer.as_ref()?;
        let preview = &offer.preview;
        let stack = self.selected().ok().filter(|stack| stack.id == preview.stack_id)?;
        Some(StackLandDialog {
            subject: copy::stack_land_subject(repository, &stack_label(stack)),
            trunk: preview.trunk_branch.clone(),
            note: match preview.merge_queue {
                true if offer.rehearsal.queued.is_some() => copy::STACK_LAND_UNDER_WAY_NOTE,
                true => copy::STACK_LAND_QUEUE_NOTE,
                false => copy::STACK_LAND_CONTAINED_NOTE,
            },
            writes: offer
                .rehearsal
                .writes
                .iter()
                .map(|write| StackLandLine {
                    branch: write.branch_name.clone(),
                    pull_request: copy::stack_land_number(write.change_request_number),
                    detail: match write.later {
                        true => copy::stack_land_later(&action_line(
                            write.action,
                            &preview.trunk_branch,
                        )),
                        false => action_line(write.action, &preview.trunk_branch),
                    },
                })
                .collect(),
            stop: offer.rehearsal.stop.clone(),
        })
    }
}
