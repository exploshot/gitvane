use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shared_types::agent_bus::BusReviewBridge;
use shared_types::provider::{
    ProviderCommentKind, ProviderMinimizeClassifier, ProviderReaction, ProviderReviewAction,
    ProviderThreadAnchor,
};

use crate::copy;
use crate::model::review_actions::MAX_REVIEW_BODY_BYTES;
use crate::model::{DraftComposer, ReviewThread, ReviewThreadState};

pub const REACTIONS: [ProviderReaction; 8] = [
    ProviderReaction::ThumbsUp,
    ProviderReaction::ThumbsDown,
    ProviderReaction::Laugh,
    ProviderReaction::Confused,
    ProviderReaction::Heart,
    ProviderReaction::Hooray,
    ProviderReaction::Rocket,
    ProviderReaction::Eyes,
];

pub const MINIMIZE_CLASSIFIERS: [ProviderMinimizeClassifier; 7] = [
    ProviderMinimizeClassifier::Abuse,
    ProviderMinimizeClassifier::Duplicate,
    ProviderMinimizeClassifier::LowQuality,
    ProviderMinimizeClassifier::OffTopic,
    ProviderMinimizeClassifier::Outdated,
    ProviderMinimizeClassifier::Resolved,
    ProviderMinimizeClassifier::Spam,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThreadFilter {
    Open,
    Outdated,
    Resolved,
    Mine,
    Bots,
}

impl ThreadFilter {
    pub const ORDERED: [Self; 5] =
        [Self::Open, Self::Outdated, Self::Resolved, Self::Mine, Self::Bots];

    fn reads_state(self) -> bool {
        matches!(self, Self::Open | Self::Outdated | Self::Resolved)
    }

    fn keeps(self, thread: &ReviewThread, viewer: Option<&str>) -> bool {
        match self {
            Self::Open => thread.state == ReviewThreadState::Unresolved,
            Self::Outdated => thread.outdated,
            Self::Resolved => thread.state == ReviewThreadState::Resolved,
            Self::Mine => {
                thread.comments.first().is_some_and(|comment| match comment.permissions {
                    Some(permissions) => permissions.did_author,
                    None => viewer.is_some_and(|login| login.eq_ignore_ascii_case(&comment.author)),
                })
            }
            Self::Bots => thread.started_by_bot(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadListIntent {
    Filter(ThreadFilter),
    ClearFilters,
    SetOpen(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentRef {
    pub thread: usize,
    pub comment: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentPromptKind {
    Delete,
    Minimize,
    React,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentPrompt {
    pub comment: usize,
    pub kind: CommentPromptKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadDisplay {
    pub agent_threads: BTreeMap<String, BusReviewBridge>,
    pub expanded: BTreeSet<usize>,
    pub prompt: Option<CommentPrompt>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadUi {
    agent_threads: BTreeMap<String, BusReviewBridge>,
    flipped: BTreeSet<usize>,
    expanded: BTreeSet<(usize, usize)>,
    prompt: Option<(usize, CommentPrompt)>,
    filters: BTreeSet<ThreadFilter>,
    viewer: Option<String>,
}

impl ThreadDisplay {
    pub fn prompt_for(&self, comment: usize) -> Option<CommentPromptKind> {
        self.prompt.filter(|prompt| prompt.comment == comment).map(|prompt| prompt.kind)
    }
}

pub struct StateGroup<'a> {
    pub state: ReviewThreadState,
    pub members: Vec<(usize, &'a ReviewThread)>,
}

pub fn grouped_threads<'a>(
    threads: &'a [Arc<ReviewThread>],
    ui: &'a ThreadUi,
) -> impl Iterator<Item = StateGroup<'a>> {
    ReviewThreadState::ORDERED.into_iter().filter_map(move |state| {
        let members: Vec<(usize, &ReviewThread)> = threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| thread.state == state && ui.shows(thread))
            .map(|(index, thread)| (index, thread.as_ref()))
            .collect();
        (!members.is_empty()).then_some(StateGroup { state, members })
    })
}

fn toggle<T: Ord>(set: &mut BTreeSet<T>, key: T) {
    if !set.remove(&key) {
        set.insert(key);
    }
}

fn opens_by_default(thread: &ReviewThread) -> bool {
    match thread.state {
        ReviewThreadState::Resolved => false,
        ReviewThreadState::Conversation => !thread.started_by_bot(),
        ReviewThreadState::Unresolved | ReviewThreadState::Outdated => true,
    }
}

pub fn thread_slot(
    threads: &[Arc<ReviewThread>],
    ui: &ThreadUi,
    index: usize,
    has_pending_review: bool,
) -> Option<usize> {
    let mut slot = usize::from(has_pending_review);
    for group in grouped_threads(threads, ui) {
        if let Some(position) = group.members.iter().position(|(member, _)| *member == index) {
            return Some(slot + 1 + position);
        }
        slot += 1 + group.members.len();
    }
    None
}

impl ThreadUi {
    pub fn carried_over(&self, previous: &[Arc<ReviewThread>], next: &[Arc<ReviewThread>]) -> Self {
        let thread_at = |index: usize| {
            let thread = previous.get(index)?;
            next.iter().position(|candidate| candidate.same_thread(thread))
        };
        let comment_at = |index: usize, comment: usize| {
            let id = previous.get(index)?.comments.get(comment)?.node_id.as_ref()?;
            let thread = thread_at(index)?;
            let comments = &next.get(thread)?.comments;
            let comment = comments.iter().position(|known| known.node_id.as_ref() == Some(id))?;
            Some((thread, comment))
        };
        let flipped = self
            .flipped
            .iter()
            .filter_map(|index| {
                let carried = thread_at(*index)?;
                let open = self.is_open(previous.get(*index)?, *index);
                (open != opens_by_default(next.get(carried)?)).then_some(carried)
            })
            .collect();
        let expanded = self
            .expanded
            .iter()
            .filter_map(|(thread, comment)| comment_at(*thread, *comment))
            .collect();
        let prompt = self.prompt.and_then(|(thread, prompt)| {
            let (thread, comment) = comment_at(thread, prompt.comment)?;
            Some((thread, CommentPrompt { comment, ..prompt }))
        });
        Self {
            flipped,
            expanded,
            prompt,
            agent_threads: self.agent_threads.clone(),
            filters: self.filters.clone(),
            viewer: self.viewer.clone(),
        }
    }

    pub fn bridge_comment(&mut self, id: String, bridge: BusReviewBridge) {
        self.agent_threads.insert(id, bridge);
    }

    pub fn agent_thread(&self, id: &str) -> Option<&BusReviewBridge> {
        self.agent_threads.get(id)
    }

    pub fn is_open(&self, thread: &ReviewThread, id: usize) -> bool {
        opens_by_default(thread) != self.flipped.contains(&id)
    }

    pub fn filtered_by(&self, filter: ThreadFilter) -> bool {
        self.filters.contains(&filter)
    }

    pub fn set_viewer(&mut self, login: Option<String>) {
        self.viewer = login;
    }

    pub fn viewer_known(&self) -> bool {
        self.viewer.is_some()
    }

    pub fn matches(&self, filter: ThreadFilter, thread: &ReviewThread) -> bool {
        filter.keeps(thread, self.viewer.as_deref())
    }

    pub fn shows(&self, thread: &ReviewThread) -> bool {
        self.filters.iter().all(|filter| {
            self.matches(*filter, thread)
                || (filter.reads_state() && thread.state == ReviewThreadState::Conversation)
        })
    }

    pub fn apply(&mut self, intent: ThreadListIntent, threads: &[Arc<ReviewThread>]) {
        match intent {
            ThreadListIntent::Filter(filter) => toggle(&mut self.filters, filter),
            ThreadListIntent::ClearFilters => self.filters.clear(),
            ThreadListIntent::SetOpen(open) => {
                for (index, thread) in threads.iter().enumerate() {
                    if self.shows(thread) && self.is_open(thread, index) != open {
                        self.flip(index);
                    }
                }
            }
        }
    }

    pub fn flip(&mut self, thread: usize) {
        toggle(&mut self.flipped, thread);
    }

    pub fn toggle_expanded(&mut self, thread: usize, comment: usize) {
        toggle(&mut self.expanded, (thread, comment));
    }

    pub fn ask(&mut self, thread: usize, prompt: CommentPrompt) {
        self.prompt = Some((thread, prompt));
    }

    pub fn dismiss(&mut self) {
        self.prompt = None;
    }

    pub fn view(&self, thread: usize, review_thread: &ReviewThread) -> ThreadDisplay {
        ThreadDisplay {
            agent_threads: review_thread
                .comments
                .iter()
                .filter_map(|comment| {
                    let id = comment.node_id.as_ref()?;
                    Some((id.clone(), self.agent_threads.get(id)?.clone()))
                })
                .collect(),
            expanded: self
                .expanded
                .iter()
                .filter(|(owner, _)| *owner == thread)
                .map(|(_, comment)| *comment)
                .collect(),
            prompt: self.prompt.filter(|(owner, _)| *owner == thread).map(|(_, prompt)| prompt),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WriteKey {
    Thread(String),
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadWrite {
    Reply { thread_id: String, root_comment_id: String, body: String },
    Resolve { thread: usize },
    Edit { comment_id: String, kind: ProviderCommentKind, body: String },
    Delete(CommentRef),
    React(CommentRef, ProviderReaction),
    Minimize(CommentRef, ProviderMinimizeClassifier),
    NewThread { path: String, anchor: ProviderThreadAnchor, body: String },
    Conversation { body: String },
    SubmitPending(ProviderReviewAction),
    DeletePending,
    EditPending { body: String },
    DismissReview { review_id: String, message: String },
}

impl ThreadWrite {
    pub fn is_compose(&self) -> bool {
        matches!(
            self,
            Self::Reply { .. }
                | Self::Edit { .. }
                | Self::NewThread { .. }
                | Self::Conversation { .. }
                | Self::EditPending { .. }
                | Self::DismissReview { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadComposeKind {
    Reply { thread_id: String, root_comment_id: String },
    Edit { comment_id: String, kind: ProviderCommentKind },
    NewThread { path: String, anchor: ProviderThreadAnchor },
    Conversation,
    EditPending,
    DismissReview { review_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCompose {
    kind: ThreadComposeKind,
    opened: String,
    body: String,
    saving: bool,
}

#[derive(Debug, Default)]
pub struct HeldComposes(Vec<ThreadCompose>);

impl HeldComposes {
    pub fn keep(&mut self, compose: ThreadCompose) {
        if compose.unsaved() {
            self.0.retain(|held| held.kind != compose.kind);
            self.0.push(compose);
        }
    }

    pub fn resume(&mut self, kind: ThreadComposeKind, body: String) -> ThreadCompose {
        match self.0.iter().position(|held| held.kind == kind) {
            Some(index) => self.0.remove(index),
            None => ThreadCompose::new(kind, body),
        }
    }

    pub fn refill(&mut self, composer: Option<&mut DraftComposer>) {
        let Some(composer) = composer.filter(|composer| composer.body().is_empty()) else {
            return;
        };
        let kind = composer.thread_kind();
        if let Some(index) = self.0.iter().position(|held| held.kind == kind) {
            composer.set_body(self.0.remove(index).body);
        }
    }

    pub fn titles(&self) -> impl Iterator<Item = &'static str> {
        self.0.iter().map(ThreadCompose::title)
    }

    pub fn bodies(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(ThreadCompose::body)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl ThreadCompose {
    pub fn new(kind: ThreadComposeKind, body: String) -> Self {
        Self { kind, opened: body.clone(), body, saving: false }
    }

    pub fn unsaved(&self) -> bool {
        self.body != self.opened && !self.body.trim().is_empty()
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn set_body(&mut self, body: String) {
        if !self.saving {
            self.body = body;
        }
    }

    pub fn begin_saving(&mut self) {
        self.saving = true;
    }

    pub fn end_saving(&mut self) {
        self.saving = false;
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            ThreadComposeKind::Reply { .. } => copy::THREAD_REPLY_TITLE,
            ThreadComposeKind::Edit { .. } => copy::THREAD_EDIT_TITLE,
            ThreadComposeKind::NewThread { .. } => copy::THREAD_NEW_TITLE,
            ThreadComposeKind::Conversation => copy::THREAD_CONVERSATION_TITLE,
            ThreadComposeKind::EditPending => copy::THREAD_PENDING_EDIT_TITLE,
            ThreadComposeKind::DismissReview { .. } => copy::THREAD_DISMISS_TITLE,
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match self.kind {
            ThreadComposeKind::Reply { .. }
            | ThreadComposeKind::NewThread { .. }
            | ThreadComposeKind::Conversation => copy::THREAD_COMPOSE_SEND,
            ThreadComposeKind::Edit { .. } | ThreadComposeKind::EditPending => {
                copy::THREAD_COMPOSE_SAVE
            }
            ThreadComposeKind::DismissReview { .. } => copy::THREAD_DISMISS_CONFIRM,
        }
    }

    pub fn block(&self) -> Option<&'static str> {
        if self.body.len() > MAX_REVIEW_BODY_BYTES {
            Some(copy::THREAD_COMPOSE_TOO_LONG)
        } else if self.body.trim().is_empty() {
            Some(copy::REVIEW_DRAFT_BODY_REQUIRED)
        } else {
            None
        }
    }

    pub fn write(&self) -> ThreadWrite {
        let body = self.body.clone();
        match self.kind.clone() {
            ThreadComposeKind::Reply { thread_id, root_comment_id } => {
                ThreadWrite::Reply { thread_id, root_comment_id, body }
            }
            ThreadComposeKind::Edit { comment_id, kind } => {
                ThreadWrite::Edit { comment_id, kind, body }
            }
            ThreadComposeKind::NewThread { path, anchor } => {
                ThreadWrite::NewThread { path, anchor, body }
            }
            ThreadComposeKind::Conversation => ThreadWrite::Conversation { body },
            ThreadComposeKind::EditPending => ThreadWrite::EditPending { body },
            ThreadComposeKind::DismissReview { review_id } => {
                ThreadWrite::DismissReview { review_id, message: body }
            }
        }
    }
}
