use std::collections::{BTreeMap, HashSet};

use super::{RefSection, RefSectionKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionDrag {
    pub kind: RefSectionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarEdit {
    Toggle(RefSectionKind),
    Move { dragged: RefSectionKind, target: RefSectionKind },
}

pub const ARRANGEABLE_SECTIONS: [RefSectionKind; 8] = [
    RefSectionKind::Branches,
    RefSectionKind::Remotes,
    RefSectionKind::Tags,
    RefSectionKind::Stashes,
    RefSectionKind::Worktrees,
    RefSectionKind::Submodules,
    RefSectionKind::Subtrees,
    RefSectionKind::PullRequests,
];

const ORDER_KEY_PREFIX: &str = "sidebar-order";
const HIDDEN_KEY_PREFIX: &str = "sidebar-hidden";
const KEY_SEPARATOR: &str = ":";

impl RefSectionKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::RemoteHost => "section-remote-host",
            Self::Branches => "section-branches",
            Self::Remotes => "section-remotes",
            Self::Tags => "section-tags",
            Self::Stashes => "section-stashes",
            Self::Worktrees => "section-worktrees",
            Self::Submodules => "section-submodules",
            Self::Subtrees => "section-subtrees",
            Self::PullRequests => "section-pull-requests",
        }
    }
}

fn order_key(position: usize, kind: RefSectionKind) -> String {
    format!("{ORDER_KEY_PREFIX}{KEY_SEPARATOR}{position}{KEY_SEPARATOR}{}", kind.slug())
}

fn hidden_key(kind: RefSectionKind) -> String {
    format!("{HIDDEN_KEY_PREFIX}{KEY_SEPARATOR}{}", kind.slug())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarLayout {
    order: Vec<RefSectionKind>,
    hidden: HashSet<RefSectionKind>,
    present: Vec<RefSectionKind>,
}

impl Default for SidebarLayout {
    fn default() -> Self {
        Self {
            order: ARRANGEABLE_SECTIONS.to_vec(),
            hidden: HashSet::new(),
            present: ARRANGEABLE_SECTIONS.to_vec(),
        }
    }
}

impl SidebarLayout {
    pub fn restore(saved: &BTreeMap<String, bool>) -> Self {
        let saved_true = |key: String| saved.get(&key) == Some(&true);
        let mut positioned = ARRANGEABLE_SECTIONS
            .iter()
            .filter_map(|kind| {
                (0..ARRANGEABLE_SECTIONS.len())
                    .find(|position| saved_true(order_key(*position, *kind)))
                    .map(|position| (position, *kind))
            })
            .collect::<Vec<_>>();
        positioned.sort_by_key(|(position, _)| *position);
        let mut order = positioned.into_iter().map(|(_, kind)| kind).collect::<Vec<_>>();
        let missing = ARRANGEABLE_SECTIONS
            .iter()
            .filter(|kind| !order.contains(kind))
            .copied()
            .collect::<Vec<_>>();
        order.extend(missing);
        let hidden = ARRANGEABLE_SECTIONS
            .iter()
            .filter(|kind| saved_true(hidden_key(**kind)))
            .copied()
            .collect::<HashSet<_>>();
        Self { order, hidden, ..Self::default() }
    }

    pub fn arrange(&self, mut sections: Vec<RefSection>) -> Vec<RefSection> {
        sections.retain(|section| !self.hidden.contains(&section.kind));
        sections.sort_by_key(|section| self.position(section.kind));
        sections
    }

    pub fn is_visible(&self, kind: RefSectionKind) -> bool {
        !self.hidden.contains(&kind)
    }

    pub fn can_toggle(&self, kind: RefSectionKind) -> bool {
        self.hidden.contains(&kind)
            || self.present.iter().any(|other| *other != kind && !self.hidden.contains(other))
    }

    pub fn present(&mut self, present: Vec<RefSectionKind>) -> bool {
        let all_hidden =
            !present.is_empty() && present.iter().all(|kind| self.hidden.contains(kind));
        if all_hidden {
            self.hidden.retain(|kind| !present.contains(kind));
        }
        self.present = present;
        all_hidden
    }

    pub fn apply(&mut self, edit: SidebarEdit) -> bool {
        match edit {
            SidebarEdit::Toggle(kind) => self.toggle(kind),
            SidebarEdit::Move { dragged, target } => self.move_to(dragged, target),
        }
    }

    pub fn toggle(&mut self, kind: RefSectionKind) -> bool {
        if !self.can_toggle(kind) {
            return false;
        }
        if !self.hidden.remove(&kind) {
            self.hidden.insert(kind);
        }
        true
    }

    pub fn move_to(&mut self, dragged: RefSectionKind, target: RefSectionKind) -> bool {
        let (Some(from), Some(to)) = (self.position(dragged), self.position(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        self.order.remove(from);
        self.order.insert(to, dragged);
        true
    }

    pub fn edits(&self) -> BTreeMap<String, Option<bool>> {
        let positions = ARRANGEABLE_SECTIONS.iter().enumerate().flat_map(|(position, _)| {
            ARRANGEABLE_SECTIONS.iter().map(move |kind| (position, *kind))
        });
        let order = positions.map(|(position, kind)| {
            (order_key(position, kind), (self.order.get(position) == Some(&kind)).then_some(true))
        });
        let hidden = ARRANGEABLE_SECTIONS
            .iter()
            .map(|kind| (hidden_key(*kind), self.hidden.contains(kind).then_some(true)));
        order.chain(hidden).collect()
    }

    fn position(&self, kind: RefSectionKind) -> Option<usize> {
        self.order.iter().position(|ordered| *ordered == kind)
    }
}
