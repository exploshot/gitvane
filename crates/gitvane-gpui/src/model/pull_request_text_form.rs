use std::collections::BTreeMap;

use gitvane_core::pull_request_text::{PullRequestText, TextWrite};
use shared_errors::{Error, Result};
use shared_types::provider::ProviderRepository;

use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullRequestTextAction {
    Title(String),
    Body(String),
    TogglePreview,
    Save,
    TakeServerText,
    Cancel,
    Escape,
}

#[derive(Debug, Clone)]
pub struct TextTarget {
    pub repository: ProviderRepository,
    pub number: u64,
}

impl TextTarget {
    fn key(&self) -> (String, u64) {
        (self.repository.remote_id.clone(), self.number)
    }
}

#[derive(Debug, Clone)]
struct Editing {
    target: TextTarget,
    seen: PullRequestText,
    typed: PullRequestText,
    changed: Option<PullRequestText>,
}

impl Editing {
    fn holds_text(&self) -> bool {
        self.typed != self.seen
    }
}

#[derive(Debug, Default)]
pub struct PullRequestTextForm {
    open: bool,
    busy: bool,
    preview: bool,
    editing: Option<Editing>,
    awaiting: Option<TextTarget>,
    kept: BTreeMap<(String, u64), Editing>,
}

impl PullRequestTextForm {
    pub fn shown(&self) -> Option<(&str, &str)> {
        self.editing
            .as_ref()
            .filter(|_| self.open)
            .map(|editing| (editing.typed.title.as_str(), editing.typed.body.as_str()))
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn preview(&self) -> bool {
        self.preview
    }

    pub fn changed_on_server(&self) -> bool {
        self.editing.as_ref().is_some_and(|editing| editing.changed.is_some())
    }

    pub fn holds_text(&self) -> bool {
        self.editing.iter().chain(self.kept.values()).any(Editing::holds_text)
    }

    pub fn typed_texts(&self) -> impl Iterator<Item = &str> {
        let editing = self.editing.iter().chain(self.kept.values());
        editing.flat_map(|editing| [editing.typed.title.as_str(), editing.typed.body.as_str()])
    }

    pub fn reopen(&mut self, target: &TextTarget) -> bool {
        if self.busy {
            return true;
        }
        let held =
            self.editing.as_ref().is_some_and(|editing| editing.target.key() == target.key());
        if !held {
            if let Some(editing) = self.editing.take().filter(Editing::holds_text) {
                self.kept.insert(editing.target.key(), editing);
            }
            self.editing = self.kept.remove(&target.key());
        }
        let kept = self.editing.as_ref().is_some_and(Editing::holds_text);
        self.open = kept;
        self.awaiting = (!kept).then(|| target.clone());
        kept
    }

    pub fn receive(&mut self, target: TextTarget, text: PullRequestText) {
        if self.awaiting.take_if(|awaiting| awaiting.key() == target.key()).is_none() {
            return;
        }
        self.open = true;
        self.preview = false;
        self.editing = Some(Editing { target, seen: text.clone(), typed: text, changed: None });
    }

    pub fn discard(&mut self) {
        *self = Self::default();
    }

    pub fn apply(&mut self, action: &PullRequestTextAction) {
        match action {
            PullRequestTextAction::Title(title) => {
                if let Some(editing) = &mut self.editing {
                    editing.typed.title.clone_from(title);
                }
            }
            PullRequestTextAction::Body(body) => {
                if let Some(editing) = &mut self.editing {
                    editing.typed.body.clone_from(body);
                }
            }
            PullRequestTextAction::TogglePreview => self.preview = !self.preview,
            PullRequestTextAction::TakeServerText => {
                if let Some(editing) = &mut self.editing
                    && let Some(server) = editing.changed.take()
                {
                    editing.seen = server.clone();
                    editing.typed = server;
                }
            }
            PullRequestTextAction::Escape => self.open = self.busy,
            PullRequestTextAction::Cancel if !self.busy => self.close(),
            PullRequestTextAction::Cancel | PullRequestTextAction::Save => {}
        }
    }

    pub fn begin_save(&mut self) -> Result<Option<(TextTarget, PullRequestText, PullRequestText)>> {
        if self.busy {
            return Ok(None);
        }
        let Some(editing) = &mut self.editing else {
            return Ok(None);
        };
        if editing.typed.title.trim().is_empty() {
            return Err(Error::Validation { reason: copy::NEW_PR_TITLE_MISSING.to_owned() });
        }
        if let Some(server) = editing.changed.take() {
            editing.seen = server;
        }
        self.busy = true;
        let typed = PullRequestText {
            title: editing.typed.title.trim().to_owned(),
            body: editing.typed.body.clone(),
        };
        Ok(Some((editing.target.clone(), editing.seen.clone(), typed)))
    }

    pub fn finish_save(&mut self, written: Option<TextWrite>) {
        self.busy = false;
        match written {
            Some(TextWrite::Saved) => self.close(),
            Some(TextWrite::Changed(server)) => {
                if let Some(editing) = &mut self.editing {
                    editing.changed = Some(server);
                    self.open = true;
                }
            }
            Some(TextWrite::Unsure) | None => {}
        }
    }

    fn close(&mut self) {
        let kept = std::mem::take(&mut self.kept);
        *self = Self { kept, ..Self::default() };
    }
}
