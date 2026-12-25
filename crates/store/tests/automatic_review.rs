use std::fs;
use std::path::{Path, PathBuf};

use shared_types::RepositoryIdentity;
use shared_types::agent_runtime::AgentRunId;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewState, ReviewPass, ReviewSkip, ReviewTrigger,
    StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{
    ReviewBudget, ReviewRepository, SqlStore, durable_engine_path, get_automatic_review,
    get_default_review_settings, get_review_repository, list_automatic_reviews, open_app_sql_store,
    put_default_review_settings, put_repository_review_settings, start_automatic_review,
};

const FIRST_HEAD: &str = "1111111111111111111111111111111111111111";
const SECOND_HEAD: &str = "2222222222222222222222222222222222222222";
const BASE: &str = "3333333333333333333333333333333333333333";
const TODAY: &str = "2026-12-25";
const TOMORROW: &str = "2026-12-26";
const LIMIT: u16 = 1;

struct LocalClone {
    directory: String,
    path: PathBuf,
    identity: RepositoryIdentity,
}

impl LocalClone {
    fn new(root: &Path) -> Self {
        let path = root.join("repo");
        fs::create_dir_all(&path).expect("repository");
        let identity = RepositoryIdentity::from_directory(&path).expect("identity");
        Self { directory: path.to_str().expect("path").to_owned(), path, identity }
    }

    fn repository(&self) -> ReviewRepository<'_> {
        ReviewRepository { directory: &self.directory, identity: &self.identity }
    }

    fn start(
        &self,
        store: &SqlStore,
        number: u64,
        head: &str,
        day: &str,
    ) -> Option<AutomaticReviewState> {
        let budget = ReviewBudget { day, daily_limit: LIMIT };
        start_automatic_review(store, self.repository(), budget, &self.review(number, head))
            .expect("start")
            .record
            .map(|record| record.state)
    }

    fn review(&self, number: u64, head: &str) -> StoredAutomaticReview {
        StoredAutomaticReview {
            directory_identity: self.identity.as_str().to_owned(),
            pull_request: pull_request(number),
            number,
            trigger: ReviewTrigger::ReviewRequested,
            base_oid: BASE.to_owned(),
            head_oid: head.to_owned(),
            reviewed_head: None,
            state: AutomaticReviewState::Running {
                pass: ReviewPass::Find,
                run_id: AgentRunId::generate().expect("run id"),
                candidates: Vec::new(),
            },
            without_diff: Vec::new(),
            findings: Vec::new(),
            updated_at_ms: 1,
        }
    }
}

fn pull_request(number: u64) -> ProviderPrIdentity {
    ProviderPrIdentity {
        provider_account_id: "account".to_owned(),
        repository_remote_id: "repository".to_owned(),
        remote_pull_request_id: number.to_string(),
    }
}

fn is_running(state: Option<AutomaticReviewState>) -> bool {
    matches!(state, Some(AutomaticReviewState::Running { .. }))
}

fn enabled() -> AutomaticReviewSettings {
    AutomaticReviewSettings { prepare_requested: true, ..AutomaticReviewSettings::off() }
}

#[test]
fn one_head_starts_once_and_counts_once() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let clone = LocalClone::new(scratch.path());

    assert!(is_running(clone.start(&store, 1, FIRST_HEAD, TODAY)));
    assert_eq!(clone.start(&store, 1, FIRST_HEAD, TODAY), None);
    let row = get_review_repository(&store, clone.repository()).expect("row");
    assert_eq!(row.started_that_day, 1);
}

#[test]
fn a_newer_head_names_the_run_it_replaces() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let clone = LocalClone::new(scratch.path());
    let first = clone.review(1, FIRST_HEAD);
    let budget = ReviewBudget { day: TODAY, daily_limit: LIMIT + 1 };
    start_automatic_review(&store, clone.repository(), budget, &first).expect("first");
    let second = clone.review(1, SECOND_HEAD);
    let started =
        start_automatic_review(&store, clone.repository(), budget, &second).expect("second");
    let AutomaticReviewState::Running { run_id, .. } = first.state else {
        panic!("the first review does not run");
    };
    assert_eq!(started.superseded, Some(run_id));
    assert_eq!(started.record, Some(second));
}

#[test]
fn the_daily_limit_stops_starts_until_the_next_day() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let clone = LocalClone::new(scratch.path());

    assert!(is_running(clone.start(&store, 1, FIRST_HEAD, TODAY)));
    assert_eq!(
        clone.start(&store, 2, FIRST_HEAD, TODAY),
        Some(AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached))
    );
    assert_eq!(clone.start(&store, 2, FIRST_HEAD, TODAY), None);
    assert!(is_running(clone.start(&store, 2, FIRST_HEAD, TOMORROW)));
}

#[test]
fn a_replaced_repository_has_no_settings_and_no_reviews() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let clone = LocalClone::new(scratch.path());
    put_repository_review_settings(&store, clone.repository(), Some(&enabled())).expect("settings");
    clone.start(&store, 1, FIRST_HEAD, TODAY);

    fs::rename(&clone.path, scratch.path().join("moved")).expect("move away");
    let replaced = LocalClone::new(scratch.path());
    assert_ne!(replaced.identity, clone.identity);
    let row = get_review_repository(&store, replaced.repository()).expect("row");
    assert_eq!((row.settings, row.started_that_day), (None, 0));
    let review = get_automatic_review(&store, replaced.repository(), &pull_request(1));
    assert_eq!(review.expect("review"), None);
}

#[test]
fn an_import_drops_settings_and_reviews() {
    let source = tempfile::tempdir().expect("source");
    let clone = LocalClone::new(source.path());
    {
        let store = open_app_sql_store(source.path()).expect("store");
        put_default_review_settings(&store, &enabled()).expect("defaults");
        put_repository_review_settings(&store, clone.repository(), Some(&enabled()))
            .expect("settings");
        clone.start(&store, 1, FIRST_HEAD, TODAY);
        assert_eq!(list_automatic_reviews(&store).expect("reviews").len(), 1);
    }
    let export = source.path().join("export.gvstore");
    let engine = Engine::open(&durable_engine_path(source.path()), DEFAULT_COMMIT_LIMITS)
        .expect("source engine");
    engine.export(&export).expect("export");
    engine.close().expect("close");
    let destination = tempfile::tempdir().expect("destination");
    Engine::import(&export, &durable_engine_path(destination.path())).expect("import");

    let store = open_app_sql_store(destination.path()).expect("destination store");
    assert_eq!(get_default_review_settings(&store).expect("defaults"), None);
    let row = get_review_repository(&store, clone.repository()).expect("row");
    assert_eq!((row.settings, row.started_that_day), (None, 0));
    assert!(list_automatic_reviews(&store).expect("reviews").is_empty());
}

#[test]
fn a_clock_that_goes_back_does_not_open_the_daily_limit() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let clone = LocalClone::new(scratch.path());

    assert!(is_running(clone.start(&store, 1, FIRST_HEAD, TOMORROW)));
    assert_eq!(
        clone.start(&store, 2, FIRST_HEAD, TODAY),
        Some(AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached))
    );
    let row = get_review_repository(&store, clone.repository()).expect("row");
    assert_eq!((row.counted_day.as_str(), row.started_that_day), (TOMORROW, 1));
}
