use std::sync::Arc;

use gitvane_gpui::model::{Listing, RepositoryData};
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::{SubmoduleListing, SubtreeListing};
use store::SqlStore;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

pub fn open_session(tokio: &Runtime, store: Arc<SqlStore>) -> Arc<DashboardSession> {
    let session = tokio.block_on(async {
        DashboardSession::open(
            store,
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
    });
    Arc::new(session.expect("session"))
}

pub fn install_shortcuts(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let registry = ShortcutRegistry::defaults(Platform::current());
        registry.bind(cx).expect("bind defaults");
        cx.set_global(registry);
    });
}

pub fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

pub fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    draw(cx);
}

pub fn bounds(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    let leaked: &'static str = Box::leak(selector.into_boxed_str());
    cx.debug_bounds(leaked)
}

pub fn branch(name: &str, is_head: bool, oid: &str) -> shared_types::BranchRef {
    shared_types::BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/heads/{name}"),
        kind: shared_types::RefKind::LocalBranch,
        remote_name: None,
        target_sha: oid.to_owned(),
        is_head,
        upstream: None,
        upstream_gone: None,
        ahead: 0,
        behind: 0,
    }
}

pub fn repository_data(branches: Vec<shared_types::BranchRef>) -> RepositoryData {
    RepositoryData {
        trunk: Listing::Listed("main".to_owned()),
        common_directory: Some(std::path::PathBuf::from("/repo/.git")),
        branches,
        tags: Listing::Listed(Vec::new()),
        remotes: Vec::new(),
        fetch_status: Listing::Listed(Default::default()),
        stashes: Vec::new(),
        worktrees: Listing::Listed(Vec::new()),
        submodules: Listing::Listed(SubmoduleListing {
            entries: Vec::new(),
            truncation: None,
            issues: Vec::new(),
            address_base: None,
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: Vec::new(),
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
        open_sequence: None,
        waiting_step: Listing::Listed(None),
        bisect_states: Vec::new(),
    }
}
