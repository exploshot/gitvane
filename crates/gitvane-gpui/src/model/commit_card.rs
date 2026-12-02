use std::time::{Duration, Instant};

use gpui::{Keystroke, Pixels, Point, SharedString, point, px};
use shared_types::CommitNode;

use crate::atoms::AvatarSource;
use crate::copy;
use crate::element_ids::KEY_SPACE;
use crate::model::GraphRefView;
use crate::model::detail::initials;
use crate::model::person_picture::noreply_picture;
use crate::model::times::relative_long;
use crate::theme;

const ROW_FOCUS_REFS_KEY: &str = "right";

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
            ("enter" | KEY_SPACE, false, _) => Some(Self::Select),
            ("escape", false, _) => Some(Self::Dismiss),
            _ => None,
        }
    }

    pub fn focuses_refs(keystroke: &Keystroke) -> bool {
        Self::unmodified(keystroke, ROW_FOCUS_REFS_KEY)
    }

    fn unmodified(keystroke: &Keystroke, key: &str) -> bool {
        let modifiers = &keystroke.modifiers;
        let held = modifiers.control || modifiers.shift || modifiers.platform || modifiers.alt;
        !held && keystroke.key == key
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

pub fn near_end(total: usize, window_end: usize, viewport_rows: usize) -> bool {
    window_end + theme::COMMIT_PREFETCH_VIEWPORTS * viewport_rows >= total
}

pub fn scroll_into_view(index: usize, row_px: f32, viewport_px: f32, offset_px: f32) -> f32 {
    reveal_span(index as f32 * row_px, row_px, viewport_px, offset_px)
}

pub fn reveal_span(top: f32, height_px: f32, viewport_px: f32, offset_px: f32) -> f32 {
    if viewport_px <= 0.0 {
        return offset_px;
    }
    let bottom = top + height_px;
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
    pub picture: Option<AvatarSource>,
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
            picture: noreply_picture(&node.author.email),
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
    epoch: u64,
    cursor: Option<String>,
    hovering: Option<String>,
    copied: bool,
    pointer: Point<Pixels>,
    moved_at: Option<Instant>,
    anchor: Point<Pixels>,
}

impl CommitCard {
    pub fn open(&self) -> Option<&str> {
        self.open.as_deref()
    }

    pub fn hovering(&self) -> bool {
        self.hovering.is_some()
    }

    pub fn hovered(&self) -> Option<&str> {
        self.hovering.as_deref().or(self.open.as_deref())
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

    pub fn anchor(&self) -> Point<Pixels> {
        self.anchor
    }

    pub fn track_pointer(&mut self, pointer: Point<Pixels>) {
        self.pointer = pointer;
        self.moved_at = Some(Instant::now());
    }

    pub fn rest_remaining(&self, timer: CardTimer) -> Option<Duration> {
        if !timer.show {
            return None;
        }
        let rested = self.moved_at?.elapsed();
        Duration::from_millis(timer.delay_ms).checked_sub(rested).filter(|left| !left.is_zero())
    }

    pub fn mark_copied(&mut self) {
        self.copied = true;
    }

    pub fn hover(&mut self, sha: &str, entered: bool) -> Option<CardTimer> {
        if entered && self.hovering.as_deref() == Some(sha) {
            return None;
        }
        self.hovering = entered.then(|| sha.to_owned());
        self.epoch += 1;
        let open = self.open.as_deref() == Some(sha);
        if entered && open || !entered && (!open || self.pinned) {
            return None;
        }
        let delay_ms = if entered {
            theme::COMMIT_CARD_OPEN_DELAY_MS
        } else {
            theme::COMMIT_CARD_CLOSE_DELAY_MS
        };
        Some(CardTimer { epoch: self.epoch, delay_ms, show: entered })
    }

    pub fn widen_close(&self, timer: CardTimer, pointer: Point<Pixels>) -> CardTimer {
        if timer.show || self.open.is_none() || !self.in_safe_triangle(pointer) {
            return timer;
        }
        CardTimer { delay_ms: theme::HOVERCARD_SAFE_CLOSE_MS, ..timer }
    }

    fn in_safe_triangle(&self, pointer: Point<Pixels>) -> bool {
        let apex = self.anchor;
        let left = apex.x + px(theme::HOVERCARD_OFFSET_X_PX);
        let top = apex.y + px(theme::HOVERCARD_OFFSET_Y_PX);
        let right = left + px(theme::COMMIT_CARD_WIDTH_PX);
        let bottom = top + px(theme::HOVERCARD_SAFE_HEIGHT_PX);
        let side = |a: Point<Pixels>, b: Point<Pixels>| {
            let (ax, ay) = (f32::from(a.x), f32::from(a.y));
            (f32::from(b.x) - ax) * (f32::from(pointer.y) - ay)
                - (f32::from(b.y) - ay) * (f32::from(pointer.x) - ax)
        };
        let corners = [point(right, top), point(left, bottom)];
        let signs = [side(apex, corners[0]), side(corners[0], corners[1]), side(corners[1], apex)];
        signs.iter().all(|sign| *sign >= 0.0) || signs.iter().all(|sign| *sign <= 0.0)
    }

    pub fn confirms(&self, timer: CardTimer) -> bool {
        timer.epoch == self.epoch
    }

    pub fn settle(&mut self, timer: CardTimer, sha: String) {
        if timer.epoch != self.epoch {
            return;
        }
        self.copied = false;
        self.pinned = false;
        self.anchor = self.pointer;
        self.open = timer.show.then_some(sha);
    }

    pub fn open_pinned(&mut self, sha: String) {
        self.epoch += 1;
        self.copied = false;
        self.anchor = self.pointer;
        self.open = Some(sha);
        self.pinned = true;
    }

    pub fn close(&mut self) {
        self.open = None;
        self.pinned = false;
        self.copied = false;
    }

    pub fn dismiss(&mut self) -> bool {
        let was_open = self.open.take().is_some();
        self.hovering = None;
        self.epoch += 1;
        self.pinned = false;
        self.copied = false;
        was_open
    }
}
