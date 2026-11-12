use gpui::{Keystroke, SharedString};
use shared_types::CommitNode;

use crate::copy;
use crate::model::GraphRefView;
use crate::model::detail::initials;
use crate::model::times::relative_long;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardMove {
    Next,
    Previous,
    First,
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardKey {
    Move(CardMove),
    Select,
    Open,
    Dismiss,
}

impl CardKey {
    pub fn of(keystroke: &Keystroke) -> Option<Self> {
        let modifiers = &keystroke.modifiers;
        let held = modifiers.control || modifiers.shift || modifiers.platform;
        match (keystroke.key.as_str(), modifiers.alt, held) {
            (_, _, true) => None,
            ("down", true, _) => Some(Self::Open),
            ("down", false, _) => Some(Self::Move(CardMove::Next)),
            ("up", false, _) => Some(Self::Move(CardMove::Previous)),
            ("home", false, _) => Some(Self::Move(CardMove::First)),
            ("end", false, _) => Some(Self::Move(CardMove::Last)),
            ("enter", false, _) => Some(Self::Select),
            ("escape", false, _) => Some(Self::Dismiss),
            _ => None,
        }
    }
}

pub fn cursor_target(movement: CardMove, current: Option<usize>, total: usize) -> Option<usize> {
    let last = total.checked_sub(1)?;
    let target = match (movement, current) {
        (CardMove::Next, Some(index)) => index + 1,
        (CardMove::Next, None) | (CardMove::First, _) | (CardMove::Previous, None) => 0,
        (CardMove::Previous, Some(index)) => index.saturating_sub(1),
        (CardMove::Last, _) => last,
    };
    Some(target.min(last))
}

pub fn scroll_into_view(index: usize, row_px: f32, viewport_px: f32, offset_px: f32) -> f32 {
    if viewport_px <= 0.0 {
        return offset_px;
    }
    let top = index as f32 * row_px;
    let bottom = top + row_px;
    if top < offset_px {
        top
    } else if bottom > offset_px + viewport_px {
        (bottom - viewport_px).max(0.0)
    } else {
        offset_px
    }
}

#[derive(Debug, Clone)]
pub struct CommitCardView {
    pub sha: String,
    pub summary: SharedString,
    pub body: Option<SharedString>,
    pub author: SharedString,
    pub author_email: SharedString,
    pub initials: SharedString,
    pub committer: SharedString,
    pub committer_email: SharedString,
    pub when: SharedString,
    pub parents: Vec<String>,
    pub refs: Vec<GraphRefView>,
}

impl CommitCardView {
    pub fn new(node: &CommitNode, date: &str, refs: Vec<GraphRefView>, now: i64) -> Self {
        let relative = relative_long(now, node.author.timestamp);
        Self {
            sha: node.sha.clone(),
            summary: SharedString::from(node.summary.clone()),
            body: node
                .body
                .as_deref()
                .map(str::trim)
                .filter(|body| !body.is_empty())
                .map(|body| SharedString::from(body.to_owned())),
            author: SharedString::from(node.author.name.clone()),
            author_email: SharedString::from(node.author.email.clone()),
            initials: SharedString::from(initials(&node.author.name)),
            committer: SharedString::from(node.committer.name.clone()),
            committer_email: SharedString::from(node.committer.email.clone()),
            when: SharedString::from(format!(
                "{date}{}{relative}",
                copy::COMMIT_CARD_DATE_SEPARATOR
            )),
            parents: node.parents.clone(),
            refs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardTimer {
    pub epoch: u64,
    pub delay_ms: u64,
    pub show: bool,
}

#[derive(Debug, Default)]
pub struct CommitCard {
    open: Option<String>,
    pinned: bool,
    keyboard_pinned: bool,
    epoch: u64,
    pin_generation: u64,
    cursor: Option<String>,
    copied: bool,
}

impl CommitCard {
    pub fn open(&self) -> Option<&str> {
        self.open.as_deref()
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn copied(&self) -> bool {
        self.copied
    }

    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }

    pub fn set_cursor(&mut self, sha: Option<String>) {
        self.cursor = sha;
    }

    pub fn mark_copied(&mut self) {
        self.copied = true;
    }

    pub fn hover(&mut self, sha: &str, entered: bool) -> Option<CardTimer> {
        self.epoch += 1;
        let open = self.open.as_deref() == Some(sha);
        if entered && open || !entered && (!open || self.keyboard_pinned) {
            return None;
        }
        let delay_ms = if entered {
            theme::COMMIT_CARD_OPEN_DELAY_MS
        } else {
            theme::COMMIT_CARD_CLOSE_DELAY_MS
        };
        Some(CardTimer { epoch: self.epoch, delay_ms, show: entered })
    }

    pub fn settle(&mut self, timer: CardTimer, sha: String) -> Option<u64> {
        if timer.epoch != self.epoch {
            return None;
        }
        self.copied = false;
        self.pinned = false;
        self.keyboard_pinned = false;
        self.pin_generation += 1;
        self.open = timer.show.then_some(sha);
        timer.show.then_some(self.pin_generation)
    }

    pub fn open_pinned(&mut self, sha: String) {
        self.epoch += 1;
        self.pin_generation += 1;
        self.copied = false;
        self.open = Some(sha);
        self.pinned = true;
        self.keyboard_pinned = true;
    }

    pub fn pin(&mut self, generation: u64) -> bool {
        let due = generation == self.pin_generation && self.open.is_some() && !self.pinned;
        self.pinned |= due;
        due
    }

    pub fn dismiss(&mut self) -> bool {
        let was_open = self.open.take().is_some();
        self.epoch += 1;
        self.pin_generation += 1;
        self.pinned = false;
        self.keyboard_pinned = false;
        self.copied = false;
        was_open
    }
}
