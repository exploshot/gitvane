use gitvane_gpui::element_ids::{
    DEPENDENCY_BANNER_SELECTOR, REPOSITORY_CENTRE_SELECTOR, REPOSITORY_SUBVIEW_ID,
};
use gitvane_gpui::model::RepositorySubview;
use gpui::TestAppContext;
use tokio::runtime::Runtime;

mod repository_mount;
mod support;

const NON_HISTORY_SUBVIEWS: [RepositorySubview; 4] = [
    RepositorySubview::PullRequests,
    RepositorySubview::Stacks,
    RepositorySubview::Issues,
    RepositorySubview::Insights,
];

#[test]
fn the_dependency_strip_lives_in_the_history_diff_and_in_no_other_subview() {
    let root = tempfile::tempdir().expect("directory");
    repository_mount::manifest_fixture(root.path());
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (window, view) = repository_mount::mount(&mut cx, &tokio, root.path());

    let reference = view
        .read_with(&*window, |view, _| view.palette_refs().into_iter().next())
        .expect("a reference");
    view.update(window, |view, cx| view.select(&reference.id, cx));
    repository_mount::wait_until(window, "the dependency strip never appeared", |window| {
        support::bounds(window, DEPENDENCY_BANNER_SELECTOR.to_owned()).is_some()
    });
    let banner = support::bounds(window, DEPENDENCY_BANNER_SELECTOR.to_owned()).expect("banner");
    let centre = support::bounds(window, REPOSITORY_CENTRE_SELECTOR.to_owned()).expect("centre");
    assert!(banner.top() > centre.top(), "the strip sits above the history diff pane");
    assert!(banner.bottom() <= centre.bottom());

    let mut inspected = 0;
    for subview in NON_HISTORY_SUBVIEWS {
        view.update(window, |view, cx| view.show_subview(subview, cx));
        repository_mount::wait_until(window, "the subview never mounted", |window| {
            support::bounds(window, REPOSITORY_SUBVIEW_ID.to_owned()).is_some()
        });
        assert!(
            support::bounds(window, DEPENDENCY_BANNER_SELECTOR.to_owned()).is_none(),
            "{subview:?} shows the dependency strip"
        );
        inspected += 1;
    }
    assert_eq!(inspected, NON_HISTORY_SUBVIEWS.len());
}
