#[path = "../../engine/lore/tests/fixture/mod.rs"]
mod fixture;

use fixture::Fixture;
use gitvane_gpui::element_ids::{
    BRANCH_SWITCHER_ID, CI_OPEN_ID, HISTORY_ACTIONS_ID, ISSUES_BUTTON_ID, REPO_PR_OPEN_ID,
    VIEW_HISTORY_ID, command_run_id, commit_row_selector, toolbar_action_id,
};
use gitvane_gpui::model::{CommandKind, RepositoryKind, ToolbarAction};
use gpui::TestAppContext;
use tokio::runtime::Runtime;
use workspace_runtime::lore::LoreRepository;

use crate::{repository_mount, support};

const SUBFOLDER: &str = "nested";

#[gpui::test]
fn a_lore_repository_shows_history_and_names_the_missing_helper(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tokio = Runtime::new().expect("runtime");
    let mut fixture = Fixture::new();
    let revision = fixture.revision(1, [0; 32], &[("a.txt", b"one\n".as_slice())]);
    fixture.commit(&revision);
    let root = fixture.root().canonicalize().expect("root");
    let subfolder = root.join(SUBFOLDER);
    std::fs::create_dir(&subfolder).expect("subfolder");
    let state = tempfile::tempdir().expect("state");
    let (shell, window, messages) = repository_mount::mount_directory(
        cx,
        &tokio,
        state.path(),
        subfolder.to_str().expect("path"),
    );
    let view =
        shell.read_with(&*window, |shell, _| shell.repository_view().cloned()).expect("view");
    assert_eq!(view.read_with(&*window, |view, _| view.kind()), RepositoryKind::Lore);
    let head =
        LoreRepository::at(&root).expect("lore").commit("HEAD", &|| Ok(())).expect("head").sha;
    let history = commit_row_selector(&head);
    repository_mount::wait_until(window, "the history is not listed", |window| {
        support::bounds(window, history.clone()).is_some()
    });
    let refresh = toolbar_action_id(ToolbarAction::Refresh.slug()).to_string();
    let commit = toolbar_action_id(ToolbarAction::Commit.slug()).to_string();
    for shown in [VIEW_HISTORY_ID.to_owned(), refresh, commit] {
        assert!(support::bounds(window, shown.clone()).is_some(), "{shown}");
    }
    let hidden = [
        REPO_PR_OPEN_ID.to_owned(),
        ISSUES_BUTTON_ID.to_owned(),
        CI_OPEN_ID.to_owned(),
        BRANCH_SWITCHER_ID.to_owned(),
        HISTORY_ACTIONS_ID.to_owned(),
        toolbar_action_id(ToolbarAction::Branch.slug()).to_string(),
        command_run_id(CommandKind::Pull.slug()).to_string(),
        command_run_id(CommandKind::Push.slug()).to_string(),
    ];
    for entry in hidden {
        assert!(support::bounds(window, entry.clone()).is_none(), "{entry}");
    }
    repository_mount::wait_until(window, "the missing helper is not named", |window| {
        messages.read_with(window, |messages, _| !messages.entries().is_empty())
    });
    window.run_until_parked();
    let raised: Vec<_> = messages.read_with(window, |messages, _| {
        messages
            .entries()
            .iter()
            .map(|entry| (entry.summary.clone(), entry.detail.clone()))
            .collect()
    });
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert!(
        raised[0].1.as_ref().is_some_and(|detail| detail.contains("gitvane-lore")),
        "{raised:?}"
    );
}
