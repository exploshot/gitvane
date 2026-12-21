use std::sync::Arc;

use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::shortcuts::{Platform, ShortcutRegistry};
use gpui::{AppContext, Bounds, Entity, Pixels, TestAppContext, VisualTestContext};
use shared_types::recent_repositories::RecentRepositoryProfile;
use store::SqlStore;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

pub struct Services {
    pub session: Arc<DashboardSession>,
    pub store: Arc<SqlStore>,
    _data: TempDir,
    pub tokio: Runtime,
}

pub fn services() -> Services {
    let tokio = Runtime::new().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(store::open_app_sql_store(data.path()).expect("store"));
    let session = tokio.block_on(async {
        DashboardSession::open(
            Arc::clone(&store),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
        )
    });
    Services { session: Arc::new(session.expect("session")), store, _data: data, tokio }
}

pub fn app() -> (TestAppContext, Entity<MessageCentre>) {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(|cx| {
        let registry = ShortcutRegistry::defaults(Platform::current());
        registry.bind(cx).expect("bind defaults");
        cx.set_global(registry);
    });
    let messages = cx.new(|_| MessageCentre::new());
    (cx, messages)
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
