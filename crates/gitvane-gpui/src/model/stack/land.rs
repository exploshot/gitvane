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
    pub trunk: String,
    pub note: &'static str,
    pub layers: Vec<StackLandLine>,
}

fn state_chip(state: StackLandState, position: Option<i64>) -> StackChip {
    let (label, tone) = match state {
        StackLandState::Merged => (copy::STACK_LAND_MERGED.to_owned(), BadgeTone::Success),
        StackLandState::Closed => (copy::STACK_LAND_CLOSED.to_owned(), BadgeTone::Neutral),
        StackLandState::NotMerged => (copy::STACK_LAND_NOT_MERGED.to_owned(), BadgeTone::Warning),
        StackLandState::Uncertain => (copy::STACK_LAND_UNCERTAIN.to_owned(), BadgeTone::Warning),
        StackLandState::Pending => (copy::STACK_LAND_PENDING.to_owned(), BadgeTone::Quiet),
        StackLandState::Queued => (copy::stack_land_queued(position), BadgeTone::Info),
    };
    chip(label, tone)
}

impl StackModel {
    pub fn land_plan(&self) -> Result<StackPlan, StackRefusal> {
        Ok(StackPlan::PreviewLand(self.selected()?.id.clone()))
    }

    pub fn set_land_offer(&mut self, preview: StackLandPreview) {
        self.land_offer = Some(preview);
    }

    pub fn cancel_land(&mut self) {
        self.land_offer = None;
    }

    pub fn confirm_land(&mut self) -> Option<StackPlan> {
        self.land_offer.take().map(|preview| StackPlan::Land(Box::new(preview)))
    }

    pub fn set_landed(&mut self, preview: StackLandPreview, receipt: StackLandReceipt) {
        self.landed = Some((preview, receipt));
    }

    pub fn continue_land_plan(&self) -> Result<StackPlan, StackRefusal> {
        let selected = &self.selected()?.id;
        match &self.landed {
            Some((preview, receipt))
                if receipt.stack_id == *selected
                    && receipt
                        .results_bottom_to_top
                        .iter()
                        .any(|result| result.state == StackLandState::Uncertain) =>
            {
                Ok(StackPlan::RecoverLand(Box::new(preview.clone())))
            }
            _ => self.land_plan(),
        }
    }

    pub(super) fn can_continue_land(&self, stack_id: &StackId) -> bool {
        self.landed.as_ref().is_some_and(|(_, receipt)| {
            receipt.stack_id == *stack_id
                && receipt.results_bottom_to_top.iter().any(|result| {
                    !matches!(result.state, StackLandState::Merged | StackLandState::Closed)
                })
        })
    }

    pub(super) fn land_state_chip(&self, stack_id: &StackId, branch: &str) -> Option<StackChip> {
        let (_, receipt) =
            self.landed.as_ref().filter(|(_, receipt)| receipt.stack_id == *stack_id)?;
        receipt
            .results_bottom_to_top
            .iter()
            .find(|result| result.branch_name == branch)
            .map(|result| state_chip(result.state, result.queue_position))
    }

    pub(super) fn land_dialog(&self) -> Option<StackLandDialog> {
        let preview = self.land_offer.as_ref()?;
        Some(StackLandDialog {
            trunk: preview.trunk_branch.clone(),
            note: match preview.merge_queue {
                true => copy::STACK_LAND_QUEUE_NOTE,
                false => copy::STACK_LAND_CONTAINED_NOTE,
            },
            layers: preview
                .requests_bottom_to_top
                .iter()
                .filter(|request| request.state == ProviderRequestState::Open)
                .map(|request| StackLandLine {
                    branch: request.branch_name.clone(),
                    pull_request: copy::stack_land_number(request.binding.change_request_number),
                    detail: copy::stack_land_base(&request.current_base),
                })
                .collect(),
        })
    }
}
