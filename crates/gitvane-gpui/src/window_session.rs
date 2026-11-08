use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, DisplayId, Entity, Pixels, Task, WeakEntity,
    Window, WindowBounds, point, px, size,
};
use shared_types::window_bounds::{SavedWindowBounds, WindowMode, WindowRect};
use store::SqlStore;

use crate::copy::WINDOW_BOUNDS_SAVE_FAILED;
use crate::messages::MessageCentre;
use crate::window_placement::{DisplayArea, resolve_placement};

const SETTLE: Duration = Duration::from_millis(400);

pub struct LaunchPlacement {
    pub bounds: WindowBounds,
    pub display_id: Option<DisplayId>,
}

fn to_rect(bounds: Bounds<Pixels>) -> WindowRect {
    WindowRect {
        x: bounds.origin.x.as_f32(),
        y: bounds.origin.y.as_f32(),
        width: bounds.size.width.as_f32(),
        height: bounds.size.height.as_f32(),
    }
}

fn to_bounds(rect: WindowRect) -> Bounds<Pixels> {
    Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height)))
}

fn display_area(display: &dyn gpui::PlatformDisplay) -> DisplayArea {
    DisplayArea {
        id: display.uuid().ok().map(|uuid| uuid.to_string()),
        visible: to_rect(display.visible_bounds()),
    }
}

pub fn launch_placement(saved: Option<&SavedWindowBounds>, cx: &App) -> Option<LaunchPlacement> {
    let primary = cx.primary_display()?;
    let displays = cx.displays();
    let areas: Vec<DisplayArea> = displays.iter().map(|d| display_area(d.as_ref())).collect();
    let resolved = resolve_placement(saved, &areas, &display_area(primary.as_ref()));
    let rect = to_bounds(resolved.rect);
    let bounds = match resolved.mode {
        WindowMode::Windowed => WindowBounds::Windowed(rect),
        WindowMode::Maximized => WindowBounds::Maximized(rect),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(rect),
    };
    let display_id = displays
        .iter()
        .find(|display| display_area(display.as_ref()).id == resolved.display_id)
        .map(|display| display.id());
    Some(LaunchPlacement { bounds, display_id })
}

pub fn capture(window: &Window, cx: &App) -> SavedWindowBounds {
    let (mode, bounds) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
        WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
        WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
    };
    SavedWindowBounds {
        rect: to_rect(bounds),
        mode,
        display_id: window.display(cx).and_then(|display| display_area(display.as_ref()).id),
    }
}

pub struct WindowBoundsSaver {
    store: Arc<SqlStore>,
    messages: Entity<MessageCentre>,
    pending: Option<Task<()>>,
}

impl WindowBoundsSaver {
    pub fn attach(
        store: Arc<SqlStore>,
        messages: Entity<MessageCentre>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let saver = cx.new(|cx: &mut Context<Self>| {
            cx.observe_window_bounds(window, |saver, window, cx| {
                saver.schedule(capture(window, cx), cx)
            })
            .detach();
            Self { store, messages, pending: None }
        });
        window.on_window_should_close(cx, move |window, cx| {
            let bounds = capture(window, cx);
            saver.update(cx, |saver, cx| saver.persist_now(&bounds, cx));
            true
        });
    }

    fn schedule(&mut self, bounds: SavedWindowBounds, cx: &mut Context<Self>) {
        let store = Arc::clone(&self.store);
        self.pending = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            cx.background_executor().timer(SETTLE).await;
            let saved = cx
                .background_executor()
                .spawn(async move { store::put_window_bounds(&store, &bounds) })
                .await;
            if let (Err(error), Some(saver)) = (saved, this.upgrade()) {
                saver.update(cx, |saver, cx| saver.report(error.to_string(), cx));
            }
        }));
    }

    fn persist_now(&mut self, bounds: &SavedWindowBounds, cx: &mut Context<Self>) {
        self.pending = None;
        if let Err(error) = store::put_window_bounds(&self.store, bounds) {
            self.report(error.to_string(), cx);
        }
    }

    fn report(&self, detail: String, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(WINDOW_BOUNDS_SAVE_FAILED, Some(detail), cx));
    }
}
