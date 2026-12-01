use std::collections::BTreeSet;

use shared_types::provider::{ProviderMinimizeClassifier, ProviderReaction};

use crate::copy;
use crate::model::{ReviewThread, ReviewThreadState};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentRef {
    pub thread: usize,
    pub comment: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentPromptKind {
    Delete,
    Minimize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommentPrompt {
    pub comment: usize,
    pub kind: CommentPromptKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadDisplay {
    pub expanded: BTreeSet<usize>,
    pub prompt: Option<CommentPrompt>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadUi {
    flipped: BTreeSet<usize>,
    expanded: BTreeSet<(usize, usize)>,
    prompt: Option<(usize, CommentPrompt)>,
}

impl ThreadDisplay {
    pub fn prompt_for(&self, comment: usize) -> Option<CommentPromptKind> {
        self.prompt.filter(|prompt| prompt.comment == comment).map(|prompt| prompt.kind)
    }
}

impl ThreadUi {
    pub fn is_open(&self, thread: &ReviewThread, id: usize) -> bool {
        (thread.state != ReviewThreadState::Resolved) != self.flipped.contains(&id)
    }

    pub fn flip(&mut self, thread: usize) {
        if !self.flipped.remove(&thread) {
            self.flipped.insert(thread);
        }
    }

    pub fn toggle_expanded(&mut self, thread: usize, comment: usize) {
        if !self.expanded.remove(&(thread, comment)) {
            self.expanded.insert((thread, comment));
        }
    }

    pub fn ask(&mut self, thread: usize, prompt: CommentPrompt) {
        self.prompt = Some((thread, prompt));
    }

    pub fn dismiss(&mut self) {
        self.prompt = None;
    }

    pub fn view(&self, thread: usize) -> ThreadDisplay {
        ThreadDisplay {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadWrite {
    Reply { thread: usize, body: String },
    Resolve { thread: usize },
    Edit { at: CommentRef, body: String },
    Delete(CommentRef),
    React(CommentRef, ProviderReaction),
    Minimize(CommentRef, ProviderMinimizeClassifier),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadComposeKind {
    Reply(usize),
    Edit(CommentRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCompose {
    kind: ThreadComposeKind,
    body: String,
    saving: bool,
}

impl ThreadCompose {
    pub fn new(kind: ThreadComposeKind, body: String) -> Self {
        Self { kind, body, saving: false }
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
            ThreadComposeKind::Reply(_) => copy::THREAD_REPLY_TITLE,
            ThreadComposeKind::Edit(_) => copy::THREAD_EDIT_TITLE,
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match self.kind {
            ThreadComposeKind::Reply(_) => copy::THREAD_COMPOSE_SEND,
            ThreadComposeKind::Edit(_) => copy::THREAD_COMPOSE_SAVE,
        }
    }

    pub fn block(&self) -> Option<&'static str> {
        self.body.trim().is_empty().then_some(copy::THREAD_COMPOSE_BODY_REQUIRED)
    }

    pub fn write(&self) -> ThreadWrite {
        let body = self.body.clone();
        match self.kind {
            ThreadComposeKind::Reply(thread) => ThreadWrite::Reply { thread, body },
            ThreadComposeKind::Edit(at) => ThreadWrite::Edit { at, body },
        }
    }
}
