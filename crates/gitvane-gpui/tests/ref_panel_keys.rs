use std::path::Path;

use gitvane_gpui::element_ids::{
    DEPENDENCIES_COMPARE_SWITCH_ID, DEPENDENCIES_DELTA_SUMMARY_SELECTOR,
    DEPENDENCIES_REF_BASE_SELECTOR, choice_id,
};
use gitvane_gpui::model::RepositorySubview;
use gpui::{Modifiers, TestAppContext, point, px};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::git_fixture::git;
use crate::support;
use crate::watch_refresh::{Mounted, mount};

const MAIN_BRANCH: &str = "main";
const OTHER_BRANCH: &str = "aaa";
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";
const OTHER_BRANCH_CHOICE: usize = 1;
const TRIGGER_INSET: f32 = 6.0;

fn commit_manifest(repository: &Path, dependency: &str) {
    let manifest = format!(
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dependency} = \"1\"\n"
    );
    let lockfile = format!(
        "version = 3\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\ndependencies = [\"{dependency}\"]\n\n[[package]]\nname = \"{dependency}\"\nversion = \"1.0.0\"\nsource = \"{CRATES_IO}\"\n"
    );
    std::fs::write(repository.join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(repository.join("Cargo.lock"), lockfile).expect("lockfile");
    git(repository, &["add", "Cargo.toml", "Cargo.lock"]);
    git(repository, &["commit", "--quiet", "-m", dependency]);
}

fn open_base_panel(mounted: &mut Mounted<'_>) {
    let choice = choice_id(DEPENDENCIES_REF_BASE_SELECTOR, OTHER_BRANCH_CHOICE).to_string();
    let row = support::bounds(mounted.cx, DEPENDENCIES_REF_BASE_SELECTOR.to_owned())
        .expect("base ref row");
    let trigger = point(row.left() + px(TRIGGER_INSET), row.bottom() - px(TRIGGER_INSET));
    mounted.cx.simulate_click(trigger, Modifiers::none());
    mounted.wait_until(move |mounted| mounted.present(choice.clone()), "no ref panel");
}

#[test]
fn the_ref_panel_survives_an_inactive_window_and_closes_with_its_view() {
    let root = tempfile::tempdir().expect("directory");
    let repository = root.path().join("repository");
    git(root.path(), &["init", "--quiet", "--initial-branch", MAIN_BRANCH, "repository"]);
    git(&repository, &["config", "user.name", "Ada"]);
    git(&repository, &["config", "user.email", "ada@example.com"]);
    commit_manifest(&repository, "serde");
    git(&repository, &["branch", OTHER_BRANCH]);
    commit_manifest(&repository, "anyhow");
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio, &root.path().join("state"), &repository);
    mounted.cx.update(|window, _| window.activate_window());
    let view = mounted.repository();
    view.update(mounted.cx, |view, cx| view.show_subview(RepositorySubview::Dependencies, cx));
    mounted.wait_until(
        |mounted| mounted.present(DEPENDENCIES_COMPARE_SWITCH_ID.to_owned()),
        "no compare switch",
    );
    click_support::click(mounted.cx, DEPENDENCIES_COMPARE_SWITCH_ID.to_owned());
    mounted.wait_until(
        |mounted| mounted.present(DEPENDENCIES_REF_BASE_SELECTOR.to_owned()),
        "no base ref",
    );

    open_base_panel(&mut mounted);
    mounted.cx.simulate_keystrokes("down enter");
    mounted.wait_until(
        |mounted| mounted.present(DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned()),
        "the highlighted ref was not picked",
    );

    mounted.cx.simulate_keystrokes("down");
    let choice = choice_id(DEPENDENCIES_REF_BASE_SELECTOR, OTHER_BRANCH_CHOICE).to_string();
    let listed = choice.clone();
    mounted.wait_until(
        move |mounted| mounted.present(listed.clone()),
        "the focus did not return to the trigger",
    );
    mounted.cx.deactivate_window();
    mounted.redraw();
    mounted.cx.update(|window, _| window.activate_window());
    mounted.redraw();
    assert!(mounted.present(choice.clone()), "losing the window focus closed the ref panel");
    click_support::click(mounted.cx, choice.clone());
    mounted.redraw();
    assert!(!mounted.present(choice.clone()), "the clicked ref was not picked");
    mounted.wait_until(
        |mounted| mounted.present(DEPENDENCIES_DELTA_SUMMARY_SELECTOR.to_owned()),
        "no comparison after the clicked ref",
    );
    open_base_panel(&mut mounted);
    view.update(mounted.cx, |view, cx| view.show_subview(RepositorySubview::History, cx));
    mounted.redraw();
    view.update(mounted.cx, |view, cx| view.show_subview(RepositorySubview::Dependencies, cx));
    mounted.wait_until(
        |mounted| mounted.present(DEPENDENCIES_REF_BASE_SELECTOR.to_owned()),
        "no base ref after the return",
    );
    assert!(!mounted.present(choice), "the ref panel stayed open after the focus left");
}
