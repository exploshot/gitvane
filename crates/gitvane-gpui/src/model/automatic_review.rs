use crate::model::ManagementConfirmation;
use std::collections::HashSet;
use std::sync::Arc;

use gitvane_core::automatic_reviews::AutomaticReviews;
use gpui::{App, Entity, Global};
use shared_errors::Result;
use shared_types::account_registry::AccountId;
use shared_types::agent_tooling::ModelField;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewState, FindingConcern, FindingState, MAX_DAILY_REVIEWS,
    REVIEW_RUNS, ReviewFinding, ReviewSkip, ReviewStrictness, StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::{DiffSide, RepositoryAgentChoice};
use tokio::sync::Mutex;

use crate::copy;
use crate::model::{AgentSuggestionRow, RunAccount};

const MIN_DAILY_REVIEWS: u16 = 1;

#[derive(Debug, Default)]
pub struct ReviewFeed {
    reported: HashSet<String>,
}

impl ReviewFeed {
    pub fn first_report(&mut self, key: String) -> bool {
        self.reported.insert(key)
    }
}

pub struct SharedReviewFeed {
    pub feed: Entity<ReviewFeed>,
    pub reviews: Arc<Mutex<AutomaticReviews>>,
}

impl Global for SharedReviewFeed {}

pub fn announce_review_change(cx: &mut App) {
    if let Some(shared) = cx.try_global::<SharedReviewFeed>() {
        let feed = shared.feed.clone();
        feed.update(cx, |_, cx| cx.notify());
    }
}

pub struct NoticeScope<'a> {
    pub account: &'a str,
    pub repository: &'a str,
    pub number: u64,
    pub head_oid: &'a str,
    pub day: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReviewNotice {
    pub key: String,
    pub summary: &'static str,
    pub detail: String,
}

pub fn review_notice(state: &AutomaticReviewState, at: &NoticeScope) -> Option<ReviewNotice> {
    let repository = format!("{}/{}", at.account, at.repository);
    let (key, summary, detail) = match state {
        AutomaticReviewState::Failed { code } => (
            format!("failed/{repository}/{}/{}", at.number, at.head_oid),
            copy::AUTOMATIC_REVIEW_FAILED,
            code.clone(),
        ),
        AutomaticReviewState::Skipped(skip) => {
            let key = match skip {
                ReviewSkip::DailyLimitReached => format!("limit/{repository}/{}", at.day),
                ReviewSkip::NoAccount
                | ReviewSkip::IsolationUnavailable
                | ReviewSkip::AgentNeedsIsolation
                | ReviewSkip::AntigravityNeedsPerson => format!("{skip:?}/{repository}"),
                ReviewSkip::NoAgentChoice
                | ReviewSkip::AgentsNotAllowed
                | ReviewSkip::ForkNeedsIsolation
                | ReviewSkip::PullRequestClosed
                | ReviewSkip::ChangeTooLarge
                | ReviewSkip::HeadMoved
                | ReviewSkip::WaitedTooLong => return None,
            };
            (key, copy::AUTOMATIC_REVIEW_UNAVAILABLE, copy::review_skip_line(*skip).to_owned())
        }
        AutomaticReviewState::Running { .. } | AutomaticReviewState::Ready => return None,
    };
    let detail = format!("{} #{}: {detail}", at.repository, at.number);
    Some(ReviewNotice { key, summary: summary.as_str(), detail })
}

const fn concern_rank(concern: FindingConcern) -> u8 {
    match concern {
        FindingConcern::Bug => 0,
        FindingConcern::Design => 1,
        FindingConcern::Style => 2,
    }
}

pub fn review_cost_line(settings: &AutomaticReviewSettings, accounts: &[RunAccount]) -> String {
    let runs = u32::from(settings.daily_limit) * u32::from(REVIEW_RUNS);
    let chosen = accounts.iter().filter(|account| {
        settings.account.as_ref().map_or(account.automatic, |id| *id == account.id)
    });
    copy::review_cost_line(runs, &copy::account_run_limits(chosen))
}

pub struct NoteGroups<'a> {
    pub open: Vec<&'a ReviewFinding>,
    pub solved: Vec<&'a ReviewFinding>,
}

pub fn note_groups(findings: &[ReviewFinding]) -> NoteGroups<'_> {
    let in_state = |state| {
        let mut notes: Vec<&ReviewFinding> =
            findings.iter().filter(|finding| finding.state == state).collect();
        notes.sort_by_key(|note| {
            (concern_rank(note.concern), note.file_path.as_str().to_owned(), note.line)
        });
        notes
    };
    NoteGroups { open: in_state(FindingState::Open), solved: in_state(FindingState::Solved) }
}

pub fn note_status(
    review: Option<&StoredAutomaticReview>,
    shown_head: Option<&str>,
) -> Vec<String> {
    let Some(review) = review else {
        return vec![copy::NOTES_NONE_YET.to_owned()];
    };
    let older = shown_head
        .filter(|head| *head != review.head_oid)
        .map(|_| copy::notes_older_commit(&review.head_oid));
    let state = match &review.state {
        AutomaticReviewState::Running { pass, .. } => Some(copy::notes_preparing(*pass)),
        AutomaticReviewState::Ready => {
            note_groups(&review.findings).open.is_empty().then_some(copy::NOTES_NONE_FOUND.as_str())
        }
        AutomaticReviewState::Skipped(skip) => Some(copy::review_skip_line(*skip)),
        AutomaticReviewState::Failed { .. } => Some(copy::NOTES_FAILED.as_str()),
    };
    let unseen =
        (!review.without_diff.is_empty()).then(|| copy::notes_without_diff(&review.without_diff));
    older.into_iter().chain(state.map(str::to_owned)).chain(unseen).collect()
}

pub fn note_markers(
    review: &StoredAutomaticReview,
    shown_head: Option<&str>,
) -> Vec<AgentSuggestionRow> {
    if shown_head != Some(review.head_oid.as_str()) {
        return Vec::new();
    }
    note_groups(&review.findings)
        .open
        .into_iter()
        .map(|note| AgentSuggestionRow {
            id: note.id.clone(),
            file_path: note.file_path.as_str().to_owned(),
            line: note.line,
            old_side: note.side == DiffSide::Old,
            body: copy::note_hint(note.title.as_str(), note.failure_case.as_str()),
            replacement: None,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedReview {
    pub pull_request: ProviderPrIdentity,
    pub enabled: bool,
    pub review: Option<StoredAutomaticReview>,
}

impl LoadedReview {
    pub fn shown(&self) -> bool {
        self.enabled || self.review.is_some()
    }

    pub fn can_review_again(&self) -> bool {
        let ended = self.review.as_ref().is_some_and(|review| {
            matches!(
                review.state,
                AutomaticReviewState::Failed { .. } | AutomaticReviewState::Skipped(_)
            )
        });
        self.enabled && ended
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteAction {
    GoTo { path: String, side: DiffSide, line: u32 },
    NotUseful(String),
    ReviewAgain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewSettingsScope {
    Defaults,
    Repository { choice: Option<RepositoryAgentChoice> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSettingsLoad {
    pub scope: ReviewSettingsScope,
    pub own: Option<AutomaticReviewSettings>,
    pub default: AutomaticReviewSettings,
    pub accounts: Vec<RunAccount>,
}

impl ReviewSettingsLoad {
    pub fn effective(&self) -> &AutomaticReviewSettings {
        match &self.own {
            Some(own) => own,
            None => &self.default,
        }
    }

    pub fn editable(&self) -> bool {
        self.scope == ReviewSettingsScope::Defaults || self.own.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewSettingsAction {
    UseDefault(bool),
    PrepareRequested(bool),
    CheckOwn(bool),
    Strictness(ReviewStrictness),
    AccountMenu(bool),
    Account(Option<AccountId>),
    TypeModel(String),
    CommitModel,
    Limit { up: bool },
    ForgetMuted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewSettingsSave {
    Repository(Option<AutomaticReviewSettings>),
    Defaults(AutomaticReviewSettings),
    ForgetMuted,
}

#[derive(Debug, Default)]
pub struct ReviewSettingsForm {
    load: Option<ReviewSettingsLoad>,
    account_menu: bool,
    model_draft: Option<String>,
}

impl ReviewSettingsForm {
    pub fn set_load(&mut self, load: ReviewSettingsLoad) {
        *self = Self { load: Some(load), ..Self::default() };
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn load(&self) -> Option<&ReviewSettingsLoad> {
        self.load.as_ref()
    }

    pub fn account_menu(&self) -> bool {
        self.account_menu
    }

    pub fn own_check_question(&self) -> Option<ManagementConfirmation> {
        let load = self.load.as_ref()?;
        let cost = review_cost_line(load.effective(), &load.accounts);
        Some(ManagementConfirmation::check_own_reviews(cost))
    }

    pub fn model_text(&self) -> &str {
        match (&self.model_draft, self.load.as_ref().map(ReviewSettingsLoad::effective)) {
            (Some(draft), _) => draft,
            (None, Some(AutomaticReviewSettings { model: Some(model), .. })) => model.as_str(),
            (None, _) => "",
        }
    }

    pub fn apply(&mut self, action: ReviewSettingsAction) -> Result<Option<ReviewSettingsSave>> {
        let Some(load) = &mut self.load else {
            return Ok(None);
        };
        match action {
            ReviewSettingsAction::AccountMenu(open) => {
                self.account_menu = open;
                return Ok(None);
            }
            ReviewSettingsAction::TypeModel(text) => {
                self.model_draft = Some(text);
                return Ok(None);
            }
            ReviewSettingsAction::ForgetMuted => return Ok(Some(ReviewSettingsSave::ForgetMuted)),
            ReviewSettingsAction::UseDefault(use_default) => {
                load.own = (!use_default).then(|| load.default.clone());
                self.model_draft = None;
                return Ok(Some(ReviewSettingsSave::Repository(load.own.clone())));
            }
            _ if !load.editable() => return Ok(None),
            _ => {}
        }
        let mut settings = load.effective().clone();
        match action {
            ReviewSettingsAction::PrepareRequested(on) => settings.prepare_requested = on,
            ReviewSettingsAction::CheckOwn(on) => settings.check_own = on,
            ReviewSettingsAction::Strictness(strictness) => settings.strictness = strictness,
            ReviewSettingsAction::Account(account) => {
                settings.account = account;
                self.account_menu = false;
            }
            ReviewSettingsAction::Limit { up } => {
                let stepped = if up {
                    settings.daily_limit.saturating_add(1)
                } else {
                    settings.daily_limit.saturating_sub(1)
                };
                settings.daily_limit = stepped.clamp(MIN_DAILY_REVIEWS, MAX_DAILY_REVIEWS);
            }
            ReviewSettingsAction::CommitModel
            | ReviewSettingsAction::UseDefault(_)
            | ReviewSettingsAction::AccountMenu(_)
            | ReviewSettingsAction::TypeModel(_)
            | ReviewSettingsAction::ForgetMuted => {}
        }
        if let Some(draft) = &self.model_draft {
            let model = draft.trim();
            settings.model =
                (!model.is_empty()).then(|| ModelField::try_from(model.to_owned())).transpose()?;
        }
        self.model_draft = None;
        settings.validate()?;
        Ok(Some(match load.scope {
            ReviewSettingsScope::Defaults => {
                load.default = settings.clone();
                ReviewSettingsSave::Defaults(settings)
            }
            ReviewSettingsScope::Repository { .. } => {
                load.own = Some(settings.clone());
                ReviewSettingsSave::Repository(Some(settings))
            }
        }))
    }
}
