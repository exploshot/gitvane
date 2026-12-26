use gpui::Keystroke;

use super::CardMove;
use crate::element_ids::{
    KEY_DOWN, KEY_END, KEY_F10, KEY_HOME, KEY_MENU, KEY_PAGE_DOWN, KEY_PAGE_UP, KEY_SPACE, KEY_UP,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionGesture {
    Replace,
    Toggle,
    Range,
}

impl SelectionGesture {
    pub fn of(shift: bool, toggle: bool) -> Self {
        if shift {
            Self::Range
        } else if toggle {
            Self::Toggle
        } else {
            Self::Replace
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeKey {
    Extend(CardMove),
    ExtendPage(CardMove),
    Page(CardMove),
    Toggle,
    Menu,
}

impl RangeKey {
    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        let modifiers = &keystroke.modifiers;
        if modifiers.alt {
            return None;
        }
        let primary = modifiers.control || modifiers.platform;
        match (keystroke.key.as_str(), modifiers.shift, primary) {
            (KEY_SPACE, true, false) | (KEY_SPACE, false, true) => Some(Self::Toggle),
            (KEY_MENU, false, false) | (KEY_F10, true, false) => Some(Self::Menu),
            (KEY_UP, true, false) => Some(Self::Extend(CardMove::Previous)),
            (KEY_DOWN, true, false) => Some(Self::Extend(CardMove::Next)),
            (KEY_HOME, true, false) => Some(Self::Extend(CardMove::First)),
            (KEY_END, true, false) => Some(Self::Extend(CardMove::Last)),
            (KEY_PAGE_UP, true, false) => Some(Self::ExtendPage(CardMove::Previous)),
            (KEY_PAGE_DOWN, true, false) => Some(Self::ExtendPage(CardMove::Next)),
            (KEY_PAGE_UP, false, false) => Some(Self::Page(CardMove::Previous)),
            (KEY_PAGE_DOWN, false, false) => Some(Self::Page(CardMove::Next)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitSelection {
    anchor: Option<String>,
    end: Option<String>,
    members: Vec<String>,
}

impl CommitSelection {
    pub fn replace(&mut self, sha: &str) {
        self.anchor = Some(sha.to_owned());
        self.end = Some(sha.to_owned());
        self.members = vec![sha.to_owned()];
    }

    pub fn toggle(&mut self, sha: &str) {
        match self.members.iter().position(|member| member == sha) {
            Some(position) => {
                self.members.remove(position);
                self.end = self.members.last().cloned();
                self.anchor = self.members.first().cloned();
            }
            None => {
                self.anchor.get_or_insert_with(|| sha.to_owned());
                self.end = Some(sha.to_owned());
                self.members.push(sha.to_owned());
            }
        }
    }

    pub fn select_range(&mut self, shas: Vec<String>, end: &str) {
        self.members = shas;
        self.end = Some(end.to_owned());
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn anchor(&self) -> Option<&str> {
        self.anchor.as_deref()
    }

    pub fn end(&self) -> Option<&str> {
        self.end.as_deref()
    }

    pub fn members(&self) -> &[String] {
        &self.members
    }

    pub fn contains(&self, sha: &str) -> bool {
        self.members.iter().any(|member| member == sha)
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn compare_endpoints(&self) -> Option<(&str, &str)> {
        match (self.anchor.as_deref(), self.end.as_deref()) {
            (Some(anchor), Some(end)) if self.members.len() > 1 && anchor != end => {
                Some((anchor, end))
            }
            _ => None,
        }
    }
}
