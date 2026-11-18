use gpui::Keystroke;

use super::commit_card::CardMove;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_SLASH, KEY_UP};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullRequestKey {
    Move(CardMove),
    Open,
    FocusSearch,
    Escape,
}

impl PullRequestKey {
    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        let modifiers = &keystroke.modifiers;
        if modifiers.control || modifiers.shift || modifiers.platform || modifiers.alt {
            return None;
        }
        match keystroke.key.as_str() {
            KEY_DOWN => Some(Self::Move(CardMove::Next)),
            KEY_UP => Some(Self::Move(CardMove::Previous)),
            KEY_ENTER => Some(Self::Open),
            KEY_SLASH => Some(Self::FocusSearch),
            KEY_ESCAPE => Some(Self::Escape),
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
