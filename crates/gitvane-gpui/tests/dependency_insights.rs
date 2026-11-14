use gitvane_core::dependency_local::{
    DEPENDENCY_SOURCE_FILES, DependencyDiffSummary, DependencyFileSummary, is_dependency_source,
    summarize_file,
};
use gitvane_gpui::copy;
use gitvane_gpui::model::DependencyInsightsModel;
use shared_types::{DEPENDENCY_ECOSYSTEMS, DEPENDENCY_INSIGHT_STATUSES, DependencyInsightStatus};

const HEAD: &str = "abc";
const PARENT: &str = "def";
const MANIFEST: &str = "Cargo.toml";
const FILES_PER_ECOSYSTEM: usize = 2;

fn scoped() -> DependencyInsightsModel {
    let mut model = DependencyInsightsModel::default();
    model.set_commit(HEAD, &[PARENT.to_owned()]);
    model
}

fn summary(status: Option<DependencyInsightStatus>) -> DependencyDiffSummary {
    DependencyDiffSummary {
        online: false,
        files: vec![DependencyFileSummary {
            path: MANIFEST.to_owned(),
            status,
            freshness: shared_types::AdvisoryFreshness::Fresh,
            dependencies: 3,
            advisories: 0,
        }],
        insights: Vec::new(),
    }
}

#[test]
fn only_manifests_and_lockfiles_start_a_load() {
    let mut model = scoped();
    let changed = vec!["src/main.rs".to_owned(), "web/package.json".to_owned()];
    let load = model.begin(&changed).expect("a manifest was changed");
    assert_eq!(load.paths, vec!["web/package.json".to_owned()]);
    assert_eq!(load.head, HEAD);
    assert_eq!(load.base.as_deref(), Some(PARENT));
    assert!(model.begin(&["src/main.rs".to_owned()]).is_none());
}

#[test]
fn every_source_file_name_is_recognised() {
    let mut recognised = 0;
    for name in DEPENDENCY_SOURCE_FILES {
        assert!(is_dependency_source(name), "{name}");
        assert!(is_dependency_source(&format!("nested/dir/{name}")), "{name}");
        recognised += 1;
    }
    assert_eq!(recognised, DEPENDENCY_ECOSYSTEMS.len() * FILES_PER_ECOSYSTEM);
    assert!(!is_dependency_source("README.md"));
}

#[test]
fn an_unscoped_model_never_loads() {
    let mut model = DependencyInsightsModel::default();
    assert!(model.begin(&[MANIFEST.to_owned()]).is_none());
    assert!(model.view(MANIFEST).is_none());
}

#[test]
fn a_stale_generation_is_discarded() {
    let mut model = scoped();
    let first = model.begin(&[MANIFEST.to_owned()]).expect("load");
    let second = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(!model.apply(first.generation, summary(None)));
    assert!(model.view(MANIFEST).is_none());
    assert!(model.apply(second.generation, summary(Some(DependencyInsightStatus::Clear))));
    assert!(model.view(MANIFEST).is_some());
}

#[test]
fn clearing_drops_the_banner() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(model.apply(load.generation, summary(None)));
    model.clear();
    assert!(model.view(MANIFEST).is_none());
    assert!(!model.apply(load.generation, summary(None)));
}

#[test]
fn a_failed_load_leaves_no_banner() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    assert!(model.fail(load.generation));
    assert!(model.view(MANIFEST).is_none());
}

#[test]
fn every_status_has_its_own_headline() {
    let statuses: Vec<Option<DependencyInsightStatus>> =
        DEPENDENCY_INSIGHT_STATUSES.into_iter().map(Some).chain([None]).collect();
    let mut expected = vec![
        copy::DEPENDENCY_STATUS_CLEAR,
        copy::DEPENDENCY_STATUS_VULNERABLE,
        copy::DEPENDENCY_STATUS_UNKNOWN,
        copy::DEPENDENCY_STATUS_UNSUPPORTED,
        copy::DEPENDENCY_STATUS_STALE,
        copy::DEPENDENCY_STATUS_OFFLINE,
        copy::DEPENDENCY_STATUS_FAILED,
        copy::DEPENDENCY_STATUS_ABSENT,
    ];
    expected.sort_unstable();
    let count = statuses.len();
    assert_eq!(count, expected.len());
    let mut headlines = Vec::new();
    for status in statuses {
        let mut model = scoped();
        let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
        assert!(model.apply(load.generation, summary(status)));
        let view = model.view(MANIFEST).expect("view");
        assert_eq!(view.online, copy::DEPENDENCY_ONLINE_OFF);
        assert_eq!(view.rows.len(), 1);
        headlines.push(view.rows[0].status.text);
    }
    assert_eq!(headlines.len(), count);
    headlines.sort_unstable();
    let mut distinct = headlines.clone();
    distinct.dedup();
    assert_eq!(distinct.len(), count);
    assert_eq!(headlines, expected);
}

#[test]
fn rescoping_to_another_commit_discards_a_pending_summary() {
    let mut model = scoped();
    let load = model.begin(&[MANIFEST.to_owned()]).expect("load");
    model.set_commit("other", &[PARENT.to_owned()]);
    assert!(!model.apply(load.generation, summary(None)));
    assert!(model.view(MANIFEST).is_none());
}

#[test]
fn summary_line_pluralises_and_flags_clear() {
    assert_eq!(copy::dependency_summary_line(1, 0, false), "1 dependency");
    assert_eq!(copy::dependency_summary_line(2, 1, false), "2 dependencies · 1 advisory");
    assert_eq!(copy::dependency_summary_line(2, 3, false), "2 dependencies · 3 advisories");
    assert_eq!(
        copy::dependency_summary_line(2, 0, true),
        format!("2 dependencies · {}", copy::DEPENDENCY_NO_ADVISORIES)
    );
}

#[test]
fn a_file_without_insights_summarises_empty() {
    let file = summarize_file(MANIFEST, &[]);
    assert_eq!(file.status, None);
    assert_eq!(file.dependencies, 0);
    assert_eq!(file.advisories, 0);
}
