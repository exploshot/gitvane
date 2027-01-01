use std::path::{Path, PathBuf};

use gitvane_gpui::element_ids::{
    BRANCH_SWITCHER_ID, STACK_TOGGLE_ID, toolbar_action_id, working_bulk_id,
};
use gitvane_gpui::model::{
    RepositoryKind, RepositoryShortcut, RepositorySubview, ToolbarAction, WorkingGroup, WriteAction,
};
use gpui::{TestAppContext, VisualTestContext};
use jj_lib::config::StackedConfig;
use jj_lib::ref_name::WorkspaceName;
use jj_lib::settings::UserSettings;
use jj_lib::workspace::Workspace;
use tokio::runtime::Runtime;

use crate::git_fixture::git;
use crate::{click_support, repository_mount, support};

const TRACKED: &str = "a.txt";

fn add_jujutsu(root: &Path) {
    workspace_runtime::jujutsu::keep_indexes_in(PathBuf::from(env!("CARGO_TARGET_TMPDIR")));
    let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None)
        .expect("settings");
    let store = root.join(".git");
    pollster::block_on(Workspace::init_external_git(
        &settings,
        root,
        WorkspaceName::DEFAULT,
        &store,
    ))
    .expect("jujutsu store");
}

#[gpui::test]
fn a_jujutsu_repository_takes_no_click_on_a_writing_entry(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("runtime");
    let directory = tempfile::tempdir().expect("directory");
    let root = repository_mount::init_repository(directory.path());
    repository_mount::commit_files(&root, &[(TRACKED.to_owned(), "one\n".to_owned())], "one");
    add_jujutsu(&root);
    std::fs::write(root.join(TRACKED), "two\n").expect("change");
    let (shell, window, messages) = repository_mount::mount_directory(
        cx,
        &tokio,
        directory.path(),
        repository_mount::REPOSITORY_DIRECTORY,
    );
    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("view");
    let stage_all = working_bulk_id(WorkingGroup::Unstaged.label()).to_string();
    repository_mount::wait_until(window, "the change is not listed", |window| {
        support::bounds(window, stage_all.clone()).is_some()
    });
    let kind = view.read_with(&*window, |view, _| view.kind());
    assert_eq!(kind, RepositoryKind::Jujutsu);

    let entries = [
        (WriteAction::Stage, stage_all),
        (WriteAction::Branch, toolbar_action_id(ToolbarAction::Branch.slug()).to_string()),
        (WriteAction::Branch, BRANCH_SWITCHER_ID.to_owned()),
        (WriteAction::Stack, STACK_TOGGLE_ID.to_owned()),
    ];
    assert!(entries.len() >= 4);
    for (action, entry) in entries {
        assert!(kind.refusal(action).is_some(), "{action:?}");
        click_support::click(window, entry.clone());
        window.run_until_parked();
        support::redraw(window);
        let subview = view.read_with(&*window, |view, _| view.subview());
        assert_eq!(subview, RepositorySubview::History, "{entry}");
        assert_eq!(git(&root, &["diff", "--cached", "--name-only"]), "", "{entry}");
    }
    let refusal = kind.refusal(WriteAction::Stage).expect("refusal");
    let refused = |window: &mut VisualTestContext| {
        messages.read_with(window, |messages, _| {
            messages.entries().iter().filter(|entry| &*entry.summary == refusal.as_str()).count()
        })
    };
    assert_eq!(refused(window), 0);

    view.update(window, |view, cx| view.shortcut(RepositoryShortcut::Stage, cx));
    window.run_until_parked();
    assert_eq!(refused(window), 1);
}
