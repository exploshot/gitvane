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
        Ok(StackPlan::PreviewLand(self.selected()?.id.clone()))
    }

    pub fn set_land_offer(&mut self, offer: StackLandOffer, repository: String) {
        self.land_offer = Some((offer, repository));
    }

    pub fn cancel_land(&mut self) {
        self.land_offer = None;
    }

    pub fn confirm_land(&mut self) -> Option<StackPlan> {
        self.land_offer.take().map(|(offer, _)| StackPlan::Land(Box::new(offer)))
    }

    pub fn set_landed(&mut self, receipt: StackLandReceipt) {
        self.landed = Some(receipt);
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

    pub(super) fn can_continue_land(&self, stack_id: &StackId) -> bool {
        self.landed.as_ref().is_some_and(|receipt| {
            receipt.stack_id == *stack_id
                && receipt.results_bottom_to_top.iter().any(|result| {
                    !matches!(result.state, StackLandState::Merged | StackLandState::Closed)
                })
        })
    }

    pub(super) fn land_state_chip(&self, stack_id: &StackId, branch: &str) -> Option<StackChip> {
        self.landed
            .as_ref()
            .filter(|receipt| receipt.stack_id == *stack_id)?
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
                    detail: action_line(write.action, &preview.trunk_branch),
                })
                .collect(),
            stop: offer.rehearsal.stop.clone(),
        })
    }
}
