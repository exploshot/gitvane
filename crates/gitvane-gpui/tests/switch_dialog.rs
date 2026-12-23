use std::fs;
use std::path::Path;

use gitvane_gpui::element_ids::{
    SWITCH_DIALOG_NOTICE_ID, SWITCH_DIALOG_SELECTOR, SWITCH_DIALOG_STASH_SWITCH_ID,
    SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID,
};
use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, TestAppContext,
    VisualTestContext,
};
use tokio::runtime::Runtime;

use crate::git_fixture::git;
use crate::repository_mount::{commit_files, init_repository, mount, wait_until};
use crate::{click_support, support};

const FEATURE_ITEM_SELECTOR: &str = "branch-switcher-item-1";
const SHARED_FILE: &str = "shared.txt";
const NEW_FILE: &str = "new.txt";

fn current_branch(repository: &Path) -> String {
    git(repository, &["symbolic-ref", "--short", "HEAD"])
}

fn present(window: &mut VisualTestContext, selector: &str) -> bool {
    support::bounds(window, selector.to_owned()).is_some()
}

fn switch_to_feature(window: &mut VisualTestContext) {
    click_support::click(window, gitvane_gpui::element_ids::BRANCH_SWITCHER_ID.to_owned());
    wait_until(window, "feature branch entry never appeared", |window| {
        present(window, FEATURE_ITEM_SELECTOR)
    });
    click_support::click(window, FEATURE_ITEM_SELECTOR.to_owned());
}

#[test]
fn a_plain_switch_retries_a_stale_view_without_asking_to_stash() {
    let root = tempfile::tempdir().expect("root");
    let repository = init_repository(root.path());
    commit_files(
        &repository,
        &[
            (SHARED_FILE.to_owned(), "base\n".to_owned()),
            (NEW_FILE.to_owned(), "base\n".to_owned()),
        ],
        "base",
    );
    git(&repository, &["checkout", "--quiet", "-b", "feature"]);
    commit_files(
        &repository,
        &[(SHARED_FILE.to_owned(), "feature\n".to_owned())],
        "feature change",
    );
    git(&repository, &["checkout", "--quiet", "main"]);
    fs::write(repository.join(NEW_FILE), "local\n").expect("local edit");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = mount(&mut cx, &tokio, root.path());
    click_support::click(window, gitvane_gpui::element_ids::BRANCH_SWITCHER_ID.to_owned());
    wait_until(window, "feature branch entry never appeared", |window| {
        present(window, FEATURE_ITEM_SELECTOR)
    });
    let position = support::bounds(window, FEATURE_ITEM_SELECTOR.to_owned())
        .expect("feature branch entry")
        .center();
    let loaded_head = git(&repository, &["rev-parse", "HEAD"]);
    window.update(|window, cx| {
        git(&repository, &["commit", "--quiet", "--allow-empty", "-m", "head moved"]);
        assert_ne!(git(&repository, &["rev-parse", "HEAD"]), loaded_head);
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 1,
            }),
            cx,
        );
    });
    wait_until(window, "plain switch did not retry the stale view", |_| {
        current_branch(&repository) == "feature"
    });
    assert!(!present(window, SWITCH_DIALOG_SELECTOR));
    assert_eq!(fs::read_to_string(repository.join(NEW_FILE)).expect("local file"), "local\n");
    assert_eq!(git(&repository, &["diff", "--name-only"]), NEW_FILE);
    assert_eq!(git(&repository, &["stash", "list"]), "");
}

#[test]
fn late_untracked_files_refresh_the_dialog_and_require_consent_before_switching() {
    let root = tempfile::tempdir().expect("root");
    let repository = init_repository(root.path());
    commit_files(&repository, &[(SHARED_FILE.to_owned(), "base\n".to_owned())], "base");
    git(&repository, &["checkout", "--quiet", "-b", "feature"]);
    commit_files(
        &repository,
        &[
            (SHARED_FILE.to_owned(), "feature\n".to_owned()),
            (NEW_FILE.to_owned(), "feature\n".to_owned()),
        ],
        "feature change",
    );
    git(&repository, &["checkout", "--quiet", "main"]);
    fs::write(repository.join(SHARED_FILE), "local\n").expect("local edit");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = mount(&mut cx, &tokio, root.path());
    switch_to_feature(window);
    wait_until(window, "switch dialog never opened", |window| {
        present(window, SWITCH_DIALOG_SELECTOR)
    });
    fs::write(repository.join(NEW_FILE), "late untracked\n").expect("late untracked file");
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    wait_until(window, "new untracked consent never appeared", |window| {
        present(window, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID)
    });
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    support::redraw(window);
    assert_eq!(current_branch(&repository), "main");
    click_support::click(window, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID.to_owned());
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    wait_until(window, "switch dialog never closed", |window| {
        !present(window, SWITCH_DIALOG_SELECTOR)
    });
    assert_eq!(current_branch(&repository), "feature");
    assert_eq!(fs::read_to_string(repository.join(SHARED_FILE)).expect("file"), "feature\n");
    let stashed = git(&repository, &["stash", "show", "--include-untracked", "--patch"]);
    assert!(stashed.contains("late untracked"));
    assert!(stashed.contains("local"));
}

#[test]
fn untracked_files_need_the_checkbox_before_stash_choices_work() {
    let root = tempfile::tempdir().expect("root");
    let repository = init_repository(root.path());
    commit_files(&repository, &[("base.txt".to_owned(), "base\n".to_owned())], "base");
    git(&repository, &["checkout", "--quiet", "-b", "feature"]);
    commit_files(&repository, &[(NEW_FILE.to_owned(), "feature\n".to_owned())], "add new file");
    git(&repository, &["checkout", "--quiet", "main"]);
    fs::write(repository.join(NEW_FILE), "untracked\n").expect("untracked file");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = mount(&mut cx, &tokio, root.path());
    switch_to_feature(window);
    wait_until(window, "switch dialog never opened", |window| {
        present(window, SWITCH_DIALOG_SELECTOR)
    });
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    support::redraw(window);
    assert!(present(window, SWITCH_DIALOG_SELECTOR));
    assert_eq!(current_branch(&repository), "main");
    click_support::click(window, SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID.to_owned());
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    wait_until(window, "switch dialog never closed", |window| {
        !present(window, SWITCH_DIALOG_SELECTOR)
    });
    assert_eq!(current_branch(&repository), "feature");
}

#[test]
fn head_moving_after_the_dialog_opens_refreshes_and_completes_on_retry() {
    let root = tempfile::tempdir().expect("root");
    let repository = init_repository(root.path());
    commit_files(&repository, &[(SHARED_FILE.to_owned(), "base\n".to_owned())], "base");
    git(&repository, &["checkout", "--quiet", "-b", "feature"]);
    commit_files(
        &repository,
        &[(SHARED_FILE.to_owned(), "feature\n".to_owned())],
        "feature change",
    );
    git(&repository, &["checkout", "--quiet", "main"]);
    fs::write(repository.join(SHARED_FILE), "local\n").expect("local edit");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_, _, window) = mount(&mut cx, &tokio, root.path());
    switch_to_feature(window);
    wait_until(window, "switch dialog never opened", |window| {
        present(window, SWITCH_DIALOG_SELECTOR)
    });
    git(&repository, &["commit", "--quiet", "--allow-empty", "-m", "head moved"]);
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    wait_until(window, "head moved notice never appeared", |window| {
        present(window, SWITCH_DIALOG_NOTICE_ID)
    });
    assert!(present(window, SWITCH_DIALOG_SELECTOR));
    assert_eq!(current_branch(&repository), "main");
    click_support::click(window, SWITCH_DIALOG_STASH_SWITCH_ID.to_owned());
    wait_until(window, "switch dialog never closed", |window| {
        !present(window, SWITCH_DIALOG_SELECTOR)
    });
    assert_eq!(current_branch(&repository), "feature");
    assert_eq!(fs::read_to_string(repository.join(SHARED_FILE)).expect("file"), "feature\n");
    assert!(!git(&repository, &["stash", "list"]).is_empty());
}
