use std::collections::BTreeSet;

use gitvane_core::new_pull_request::{
    PullRequestOffer, PullRequestRequests, PullRequestSubmission,
};
use gitvane_core::provider_adapter::NewPullRequest;
use shared_errors::{Error, Result};
use shared_types::provider::ProviderRepository;

use crate::copy;

const NAME_SEPARATOR: char = ',';

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewPullRequestAction {
    Title(String),
    Body(String),
    SetBaseMenu(bool),
    Base(String),
    Reviewers(String),
    Labels(String),
    ToggleDraft,
    TogglePreview,
    Push,
    Create,
    Cancel,
    Escape,
}

#[derive(Debug, Default)]
pub struct NewPullRequestForm {
    open: bool,
    busy: bool,
    offer: Option<PullRequestOffer>,
    title: String,
    body: String,
    title_typed: bool,
    body_typed: bool,
    reviewers: String,
    labels: String,
    draft: bool,
    preview: bool,
    base_menu: bool,
    unsure: BTreeSet<(String, String)>,
}

impl NewPullRequestForm {
    pub fn shown(&self) -> Option<&PullRequestOffer> {
        self.offer.as_ref().filter(|_| self.open)
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    pub fn reviewers(&self) -> &str {
        &self.reviewers
    }

    pub fn labels(&self) -> &str {
        &self.labels
    }

    pub fn requests(&self) -> PullRequestRequests {
        PullRequestRequests { reviewers: names(&self.reviewers), labels: names(&self.labels) }
    }

    pub fn draft(&self) -> bool {
        self.draft
    }

    pub fn preview(&self) -> bool {
        self.preview
    }

    pub fn base_menu(&self) -> bool {
        self.base_menu
    }

    pub fn holds_text(&self) -> bool {
        self.title_typed || self.body_typed || !self.reviewers.is_empty() || !self.labels.is_empty()
    }

    pub fn unsure(&self) -> bool {
        self.offer.as_ref().is_some_and(|offer| self.unsure.contains(&target(offer)))
    }

    pub fn can_create(&self) -> bool {
        !self.busy && !self.unsure() && self.offer.as_ref().is_some_and(|offer| !offer.push_needed)
    }

    pub fn receive(&mut self, offer: PullRequestOffer) {
        let same = self.offer.as_ref().is_some_and(|held| target(held) == target(&offer));
        if !(same && self.title_typed) {
            self.title.clone_from(&offer.title);
            self.title_typed = false;
        }
        if !(same && self.body_typed) {
            self.body.clone_from(&offer.body);
            self.body_typed = false;
        }
        if !same {
            self.reviewers.clear();
            self.labels.clear();
        }
        self.offer = Some(offer);
        self.open = true;
        self.busy = false;
        self.base_menu = false;
    }

    pub fn apply(&mut self, action: &NewPullRequestAction) {
        match action {
            NewPullRequestAction::Title(title) => {
                self.title_typed |= *title != self.title;
                self.title.clone_from(title);
            }
            NewPullRequestAction::Body(body) => {
                self.body_typed |= *body != self.body;
                self.body.clone_from(body);
            }
            NewPullRequestAction::Reviewers(typed) => self.reviewers.clone_from(typed),
            NewPullRequestAction::Labels(typed) => self.labels.clone_from(typed),
            NewPullRequestAction::SetBaseMenu(open) => self.base_menu = *open,
            NewPullRequestAction::ToggleDraft => self.draft = !self.draft,
            NewPullRequestAction::TogglePreview => self.preview = !self.preview,
            NewPullRequestAction::Escape if self.base_menu => self.base_menu = false,
            NewPullRequestAction::Escape => self.open = self.busy,
            NewPullRequestAction::Cancel if !self.busy => self.close(),
            NewPullRequestAction::Cancel
            | NewPullRequestAction::Base(_)
            | NewPullRequestAction::Push
            | NewPullRequestAction::Create => {}
        }
    }

    pub fn begin_work(&mut self) -> Option<PullRequestOffer> {
        if self.busy {
            return None;
        }
        let offer = self.offer.clone()?;
        self.busy = true;
        Some(offer)
    }

    pub fn finish_work(&mut self) {
        self.busy = false;
    }

    pub fn begin_create(&mut self) -> Result<Option<(ProviderRepository, NewPullRequest)>> {
        if !self.can_create() {
            return Ok(None);
        }
        let title = self.title.trim().to_owned();
        if title.is_empty() {
            return Err(Error::Validation { reason: copy::NEW_PR_TITLE_MISSING.to_owned() });
        }
        let body = self.body.clone();
        let draft = self.draft;
        Ok(self.begin_work().map(|offer| {
            let new = NewPullRequest {
                source: offer.head_branch,
                target: offer.base_branch,
                title,
                body,
                draft,
            };
            (offer.repository, new)
        }))
    }

    pub fn settle(&mut self, submission: PullRequestSubmission) {
        self.busy = false;
        match submission {
            PullRequestSubmission::Opened(_) => self.close(),
            PullRequestSubmission::Unsure => {
                self.unsure.extend(self.offer.as_ref().map(target));
            }
        }
    }

    fn close(&mut self) {
        let unsure = std::mem::take(&mut self.unsure);
        *self = Self { unsure, ..Self::default() };
    }
}

fn names(typed: &str) -> Vec<String> {
    typed
        .split(NAME_SEPARATOR)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn target(offer: &PullRequestOffer) -> (String, String) {
    (offer.repository.remote_id.clone(), offer.head_branch.clone())
}
