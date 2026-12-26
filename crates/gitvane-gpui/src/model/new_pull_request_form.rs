use std::collections::BTreeMap;

use gitvane_core::new_pull_request::{
    HeadState, PullRequestOffer, PullRequestRequests, PullRequestSubmission, PullRequestTemplate,
};
use gitvane_core::provider_adapter::NewPullRequest;
use shared_errors::{Error, Result};
use shared_types::provider::{ProviderRepository, ProviderReviewerCandidate};

use crate::copy;
use crate::model::REVIEWER_QUERY_MIN_CHARS;

const LABEL_SUGGESTION_LIMIT: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewPullRequestAction {
    Title(String),
    Body(String),
    SetBaseMenu(bool),
    Base(String),
    SetTargetMenu(bool),
    Target(String),
    SetTemplateMenu(bool),
    Template(Option<String>),
    ToggleDraft,
    TogglePreview,
    EditReviewer(String),
    PickReviewer(String),
    AddReviewer,
    RemoveReviewer(String),
    DismissReviewers,
    EditLabel(String),
    PickLabel(String),
    AddLabel,
    RemoveLabel(String),
    DismissLabels,
    Push,
    Create,
    OpenExisting,
    Cancel,
    Escape,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Typed {
    title: Option<String>,
    body: Option<String>,
    reviewers: Vec<String>,
    labels: Vec<String>,
    draft: bool,
    preview: bool,
    template: Option<String>,
}

impl Typed {
    fn holds_text(&self) -> bool {
        self.title.is_some()
            || self.body.is_some()
            || !self.reviewers.is_empty()
            || !self.labels.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct NewPullRequestForm {
    open: bool,
    busy: bool,
    creating: bool,
    offer: Option<PullRequestOffer>,
    typed: Typed,
    kept: BTreeMap<(Vec<String>, String), Typed>,
    already_open: Option<(u64, String)>,
    base_menu: bool,
    target_menu: bool,
    template_menu: bool,
    reviewer_draft: String,
    reviewer_found: Vec<ProviderReviewerCandidate>,
    reviewer_unmatched: bool,
    label_draft: String,
}

impl NewPullRequestForm {
    pub fn shown(&self) -> Option<&PullRequestOffer> {
        self.offer.as_ref().filter(|_| self.open)
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn creating(&self) -> bool {
        self.creating
    }

    pub fn title(&self) -> &str {
        match (&self.typed.title, &self.offer) {
            (Some(typed), _) => typed,
            (None, Some(offer)) => &offer.title,
            (None, None) => "",
        }
    }

    pub fn body(&self) -> &str {
        match &self.typed.body {
            Some(typed) => typed,
            None => self.prefilled_body(),
        }
    }

    fn prefilled_body(&self) -> &str {
        let Some(offer) = &self.offer else {
            return "";
        };
        match self.picked_template() {
            Some(found) => &found.body,
            None => &offer.body,
        }
    }

    fn picked_template(&self) -> Option<&PullRequestTemplate> {
        let name = self.typed.template.as_ref()?;
        self.offer.as_ref()?.templates.iter().find(|found| &found.name == name)
    }

    pub fn template(&self) -> Option<&String> {
        self.picked_template().map(|found| &found.name)
    }

    pub fn template_menu(&self) -> bool {
        self.template_menu
    }

    pub fn typed_body(&self) -> bool {
        self.typed.body.is_some()
    }

    pub fn draft(&self) -> bool {
        self.typed.draft
    }

    pub fn preview(&self) -> bool {
        self.typed.preview
    }

    pub fn base_menu(&self) -> bool {
        self.base_menu
    }

    pub fn target_menu(&self) -> bool {
        self.target_menu
    }

    pub fn already_open(&self) -> Option<(u64, &str)> {
        self.already_open.as_ref().map(|(number, web_url)| (*number, web_url.as_str()))
    }

    pub fn reviewers(&self) -> &[String] {
        &self.typed.reviewers
    }

    pub fn reviewer_draft(&self) -> &str {
        &self.reviewer_draft
    }

    pub fn reviewer_suggestions(&self) -> impl Iterator<Item = &ProviderReviewerCandidate> {
        self.reviewer_found
            .iter()
            .filter(|candidate| !self.typed.reviewers.contains(&candidate.login))
    }

    pub fn reviewer_unmatched(&self) -> bool {
        self.reviewer_unmatched
    }

    pub fn labels(&self) -> &[String] {
        &self.typed.labels
    }

    pub fn label_draft(&self) -> &str {
        &self.label_draft
    }

    pub fn label_suggestions(&self) -> impl Iterator<Item = &String> {
        let wanted = self.label_draft.trim().to_lowercase();
        self.offer
            .iter()
            .flat_map(|offer| offer.labels.iter().flatten())
            .filter(move |label| !wanted.is_empty() && label.to_lowercase().contains(&wanted))
            .filter(|label| !self.typed.labels.contains(label))
            .take(LABEL_SUGGESTION_LIMIT)
    }

    pub fn requests(&self) -> PullRequestRequests {
        match &self.offer {
            Some(offer) if offer.repository.can_write => PullRequestRequests {
                reviewers: self.typed.reviewers.clone(),
                labels: self.typed.labels.clone(),
            },
            _ => PullRequestRequests::default(),
        }
    }

    pub fn holds_text(&self) -> bool {
        self.typed.holds_text() || self.kept.values().any(Typed::holds_text)
    }

    pub fn can_create(&self) -> bool {
        !self.busy
            && self.already_open.is_none()
            && self.offer.as_ref().is_some_and(|offer| offer.head_state == HeadState::Published)
    }

    pub fn begin_load(&mut self) -> bool {
        !std::mem::replace(&mut self.busy, true)
    }

    pub fn receive(&mut self, offer: PullRequestOffer) {
        let target = target(&offer);
        match &self.offer {
            Some(held) if self::target(held) == target => {
                if held.repository.remote_id != offer.repository.remote_id {
                    self.reviewer_found.clear();
                }
            }
            held => {
                let typed = std::mem::take(&mut self.typed);
                if let Some(held) = held
                    && typed != Typed::default()
                {
                    self.kept.insert(self::target(held), typed);
                }
                if let Some(kept) = self.kept.remove(&target) {
                    self.typed = kept;
                }
                self.reviewer_draft.clear();
                self.reviewer_found.clear();
                self.reviewer_unmatched = false;
                self.label_draft.clear();
            }
        }
        self.offer = Some(offer);
        self.open = true;
        self.busy = false;
        self.base_menu = false;
        self.target_menu = false;
        self.template_menu = false;
        self.already_open = None;
    }

    pub fn apply(&mut self, action: &NewPullRequestAction) {
        use NewPullRequestAction as Action;
        match action {
            Action::Title(title) if title != self.title() => {
                let prefilled = self.offer.as_ref().is_some_and(|offer| offer.title == *title);
                self.typed.title = (!prefilled).then(|| title.clone());
            }
            Action::Body(body) if body != self.body() => {
                let prefilled = self.prefilled_body() == body;
                self.typed.body = (!prefilled).then(|| body.clone());
            }
            Action::SetBaseMenu(open) => self.base_menu = *open,
            Action::SetTargetMenu(open) => self.target_menu = *open,
            Action::SetTemplateMenu(open) => self.template_menu = *open,
            Action::Template(name) => {
                self.typed.template.clone_from(name);
                self.template_menu = false;
            }
            Action::OpenExisting => self.open = false,
            Action::ToggleDraft => self.typed.draft = !self.typed.draft,
            Action::TogglePreview => self.typed.preview = !self.typed.preview,
            Action::EditReviewer(draft) => {
                self.reviewer_draft.clone_from(draft);
                self.reviewer_found.clear();
                self.reviewer_unmatched = false;
            }
            Action::PickReviewer(login) => self.choose_reviewer(login.clone()),
            Action::AddReviewer => {
                let first = self.reviewer_suggestions().next().map(|found| found.login.clone());
                if let Some(login) = first {
                    self.choose_reviewer(login);
                }
            }
            Action::RemoveReviewer(login) => self.typed.reviewers.retain(|held| held != login),
            Action::DismissReviewers => self.reviewer_found.clear(),
            Action::EditLabel(draft) => self.label_draft.clone_from(draft),
            Action::PickLabel(label) => self.choose_label(label.clone()),
            Action::AddLabel => {
                let first = self.label_suggestions().next().cloned();
                if let Some(label) = first {
                    self.choose_label(label);
                }
            }
            Action::RemoveLabel(label) => self.typed.labels.retain(|held| held != label),
            Action::DismissLabels => self.label_draft.clear(),
            Action::Escape if self.base_menu || self.target_menu || self.template_menu => {
                self.base_menu = false;
                self.target_menu = false;
                self.template_menu = false;
            }
            Action::Cancel | Action::Escape | Action::Push => self.open = self.busy,
            Action::Title(_)
            | Action::Body(_)
            | Action::Base(_)
            | Action::Target(_)
            | Action::Create => {}
        }
    }

    pub fn reviewer_query(&self) -> Option<(ProviderRepository, String)> {
        let query = self.reviewer_draft.trim();
        let offer = self.offer.as_ref()?;
        (query.chars().count() >= REVIEWER_QUERY_MIN_CHARS)
            .then(|| (offer.repository.clone(), query.to_owned()))
    }

    pub fn found_reviewers(&mut self, query: &str, found: Vec<ProviderReviewerCandidate>) {
        if self.reviewer_draft.trim() == query {
            self.reviewer_unmatched = found.is_empty();
            self.reviewer_found = found;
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
        self.creating = false;
    }

    pub fn discard(&mut self) {
        *self = Self::default();
    }

    pub fn begin_create(&mut self) -> Result<Option<(ProviderRepository, NewPullRequest)>> {
        if !self.can_create() {
            return Ok(None);
        }
        let title = self.title().trim().to_owned();
        if title.is_empty() {
            return Err(Error::Validation { reason: copy::NEW_PR_TITLE_MISSING.to_owned() });
        }
        let body = self.body().to_owned();
        let draft = self.typed.draft;
        Ok(self.begin_work().map(|offer| {
            self.creating = true;
            let new = NewPullRequest {
                source: offer.head_branch,
                fork: offer.fork,
                target: offer.base_branch,
                title,
                body,
                draft,
            };
            (offer.repository, new)
        }))
    }

    pub fn settle(&mut self, submission: &PullRequestSubmission) {
        self.finish_work();
        match submission {
            PullRequestSubmission::Opened(_) => self.close(),
            PullRequestSubmission::AlreadyOpen { number, web_url } => {
                self.already_open = Some((*number, web_url.clone()));
            }
            PullRequestSubmission::Unsure => {}
        }
    }

    fn choose_reviewer(&mut self, login: String) {
        self.typed.reviewers.push(login);
        self.reviewer_draft.clear();
        self.reviewer_found.clear();
        self.reviewer_unmatched = false;
    }

    fn choose_label(&mut self, label: String) {
        self.typed.labels.push(label);
        self.label_draft.clear();
    }

    fn close(&mut self) {
        let kept = std::mem::take(&mut self.kept);
        *self = Self { kept, ..Self::default() };
    }
}

fn target(offer: &PullRequestOffer) -> (Vec<String>, String) {
    (offer.targets.clone(), offer.head_branch.clone())
}
