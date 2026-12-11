use gitvane_gpui::element_ids::{
    DEPENDENCIES_PANEL_SELECTOR, INSIGHTS_PANEL_SELECTOR, ISSUES_PANEL_SELECTOR,
    REPO_PR_PANEL_SELECTOR, STACK_PANEL_SELECTOR,
};
use gitvane_gpui::model::RepositorySubview;

const SUBVIEWS: [(RepositorySubview, &str); 5] = [
    (RepositorySubview::PullRequests, REPO_PR_PANEL_SELECTOR),
    (RepositorySubview::Stacks, STACK_PANEL_SELECTOR),
    (RepositorySubview::Issues, ISSUES_PANEL_SELECTOR),
    (RepositorySubview::Insights, INSIGHTS_PANEL_SELECTOR),
    (RepositorySubview::Dependencies, DEPENDENCIES_PANEL_SELECTOR),
];

pub fn declared_variants(name: &str) -> usize {
    let source = include_str!("../../src/model/repository.rs");
    let header = format!("pub enum {name} {{");
    let body = source.split(&header).nth(1).expect("enum declaration");
    let body = body.split('}').next().expect("enum body");
    body.lines().map(str::trim).filter(|line| line.ends_with(',') && !line.starts_with('#')).count()
}

pub fn subviews() -> [(RepositorySubview, &'static str); 5] {
    assert_eq!(SUBVIEWS.len() + 1, declared_variants("RepositorySubview"));
    assert_eq!(RepositorySubview::default(), RepositorySubview::History);
    SUBVIEWS
}
