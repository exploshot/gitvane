use std::sync::Arc;

use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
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
