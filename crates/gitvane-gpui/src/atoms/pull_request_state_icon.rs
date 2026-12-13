use gpui::Svg;
use gpui::prelude::*;
use shared_types::pr_query::PrQueryState;

use crate::atoms::{IconName, icon};
use crate::theme;

pub fn pull_request_state_visual(state: &PrQueryState, draft: bool) -> (IconName, u32) {
    let palette = theme::palette();
    match state {
        PrQueryState::Open if draft => (IconName::GitPullRequest, palette.text_muted),
        PrQueryState::Open => (IconName::GitPullRequest, palette.success),
        PrQueryState::Merged => (IconName::GitMerge, palette.accent),
        PrQueryState::Closed | PrQueryState::Locked => (IconName::CircleX, palette.danger),
    }
}

pub fn pull_request_state_icon(state: &PrQueryState, draft: bool) -> Svg {
    let (name, color) = pull_request_state_visual(state, draft);
    icon(name, color)
}
