use gpui::Keystroke;

use super::commit_card::CardMove;
use crate::element_ids::{
    KEY_DOWN, KEY_END, KEY_ENTER, KEY_ESCAPE, KEY_G, KEY_HOME, KEY_J, KEY_K, KEY_SLASH, KEY_UP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestKey {
    Move(CardMove),
    Open,
    FocusSearch,
    Escape,
}

#[derive(Debug, Default)]
pub struct PullRequestKeys {
    jump_pending: bool,
}

impl PullRequestKeys {
    pub fn reset(&mut self) {
        self.jump_pending = false;
    }

    pub fn resolve(&mut self, keystroke: &Keystroke) -> Option<PullRequestKey> {
        let first_g = std::mem::take(&mut self.jump_pending);
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.platform || modifiers.alt {
            return None;
        }
        let key = keystroke.key.as_str();
        if modifiers.shift {
            return (key == KEY_G).then_some(PullRequestKey::Move(CardMove::Last));
        }
        match key {
            KEY_DOWN | KEY_J => Some(PullRequestKey::Move(CardMove::Next)),
            KEY_UP | KEY_K => Some(PullRequestKey::Move(CardMove::Previous)),
            KEY_HOME => Some(PullRequestKey::Move(CardMove::First)),
            KEY_END => Some(PullRequestKey::Move(CardMove::Last)),
            KEY_G if first_g => Some(PullRequestKey::Move(CardMove::First)),
            KEY_G => {
                self.jump_pending = true;
                None
            }
            KEY_ENTER => Some(PullRequestKey::Open),
            KEY_SLASH => Some(PullRequestKey::FocusSearch),
            KEY_ESCAPE => Some(PullRequestKey::Escape),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeStep {
    ClearQuery,
    ClearSelection,
    Leave,
}

pub fn escape_step(has_query: bool, has_selection: bool) -> EscapeStep {
    if has_query {
        EscapeStep::ClearQuery
    } else if has_selection {
        EscapeStep::ClearSelection
    } else {
        EscapeStep::Leave
    }
}
