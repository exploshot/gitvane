use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, AsyncApp, Bounds, Context, DisplayId, Entity, Task, Window, WindowBounds,
    point, px, size,
};
use shared_errors::Error;
use store::{SavedWindowBounds, SqlStore, WindowMode, WindowRect, put_window_bounds};

use crate::copy::WINDOW_BOUNDS_SAVE_FAILED;
use crate::messages::MessageCentre;

pub const SETTLE: Duration = Duration::from_millis(400);
pub const FIRST_LAUNCH_FRACTION: f32 = 0.85;
const CENTRE_MARGIN_FACTOR: f32 = 0.5;

type Placement = (WindowBounds, Option<DisplayId>);

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayArea {
    pub id: Option<String>,
    pub visible: WindowRect,
}

pub fn resolve_placement(
    saved: Option<&SavedWindowBounds>,
    displays: &[DisplayArea],
    primary: &DisplayArea,
) -> Option<SavedWindowBounds> {
    let usable = |display: &&DisplayArea| display.visible.is_usable();
    let primary = Some(primary).filter(usable);
    let Some(saved) = saved else { return primary.map(first_launch) };
    let on_saved = |display: &&DisplayArea| display.id.is_some() && display.id == saved.display_id;
    let display = displays.iter().filter(usable).find(on_saved).or(primary)?;
    let (area, rect) = (&display.visible, &saved.rect);
    let (width, height) = (rect.width.min(area.width), rect.height.min(area.height));
    let x = rect.x.clamp(area.x, area.x + (area.width - width));
    let y = rect.y.clamp(area.y, area.y + (area.height - height));
    let rect = WindowRect { x, y, width, height };
    Some(SavedWindowBounds { rect, mode: saved.mode, display_id: display.id.clone() })
}

fn first_launch(primary: &DisplayArea) -> SavedWindowBounds {
    let area = &primary.visible;
    let (width, height) = (area.width * FIRST_LAUNCH_FRACTION, area.height * FIRST_LAUNCH_FRACTION);
    let x = area.x + (area.width - width) * CENTRE_MARGIN_FACTOR;
    let y = area.y + (area.height - height) * CENTRE_MARGIN_FACTOR;
    let rect = WindowRect { x, y, width, height };
    SavedWindowBounds { rect, mode: WindowMode::Maximized, display_id: primary.id.clone() }
}

fn to_saved(bounds: WindowBounds, display_id: Option<String>) -> SavedWindowBounds {
    let (mode, Bounds { origin, size: extent }) = match bounds {
        WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
        WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
        WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
    };
    let (x, y) = (origin.x.as_f32(), origin.y.as_f32());
    let rect = WindowRect { x, y, width: extent.width.as_f32(), height: extent.height.as_f32() };
    SavedWindowBounds { rect, mode, display_id }
}

fn to_window_bounds(saved: &SavedWindowBounds) -> WindowBounds {
    let rect = saved.rect;
    let bounds = Bounds::new(point(px(rect.x), px(rect.y)), size(px(rect.width), px(rect.height)));
    match saved.mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}

fn display_area(display: &dyn gpui::PlatformDisplay) -> DisplayArea {
    let id = display.uuid().ok().map(|uuid| uuid.to_string());
    let visible = to_saved(WindowBounds::Windowed(display.visible_bounds()), None).rect;
    DisplayArea { id, visible }
}

pub fn launch_placement(saved: Option<&SavedWindowBounds>, cx: &App) -> Option<Placement> {
    let primary = display_area(cx.primary_display()?.as_ref());
    let displays = cx.displays();
    let areas: Vec<DisplayArea> = displays.iter().map(|d| display_area(d.as_ref())).collect();
    let resolved = resolve_placement(saved, &areas, &primary)?;
    let id = resolved.display_id.as_ref();
    let display =
        displays.iter().find(|d| id.is_some() && display_area(d.as_ref()).id.as_ref() == id);
    Some((to_window_bounds(&resolved), display.map(|display| display.id())))
}

pub fn capture(window: &Window, cx: &App) -> SavedWindowBounds {
    let display_id = window.display(cx).and_then(|display| display_area(display.as_ref()).id);
    let bounds = match window.window_bounds() {
        WindowBounds::Windowed(bounds) if window.is_maximized() => WindowBounds::Maximized(bounds),
        bounds => bounds,
    };
    to_saved(bounds, display_id)
}

pub struct WindowBoundsSaver {
    store: Arc<SqlStore>,
    messages: Entity<MessageCentre>,
    unwritten: Option<SavedWindowBounds>,
    settle: Option<Task<()>>,
}

impl WindowBoundsSaver {
    pub fn new(store: Arc<SqlStore>, messages: Entity<MessageCentre>) -> Self {
        Self { store, messages, unwritten: None, settle: None }
    }

    pub fn record(&mut self, bounds: SavedWindowBounds, cx: &mut Context<Self>) {
        self.unwritten = Some(bounds);
        let saver = cx.entity();
        self.settle = Some(cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor().timer(SETTLE).await;
            let write = saver.update(cx, |saver, cx| saver.write_unwritten(cx));
            if let Err(failed) = write.await {
                let (bounds, error) = *failed;
                saver.update(cx, |saver, cx| saver.save_failed(bounds, error, cx));
            }
        }));
    }

    fn save_failed(&mut self, bounds: SavedWindowBounds, error: Error, cx: &mut Context<Self>) {
        self.unwritten = self.unwritten.take().or(Some(bounds));
        let detail = Some(error.to_string());
        self.messages.update(cx, |centre, cx| centre.push(WINDOW_BOUNDS_SAVE_FAILED, detail, cx));
    }

    pub fn write_unwritten(
        &mut self,
        cx: &App,
    ) -> Task<Result<(), Box<(SavedWindowBounds, Error)>>> {
        let store = Arc::clone(&self.store);
        let unwritten = self.unwritten.take();
        cx.background_executor().spawn(async move {
            let write = unwritten.map(|bounds| {
                put_window_bounds(&store, &bounds).map_err(|error| Box::new((bounds, error)))
            });
            write.transpose().map(drop)
        })
    }

    pub fn attach(self, window: &mut Window, cx: &mut App) {
        let saver = cx.new(|cx: &mut Context<Self>| {
            cx.observe_window_bounds(window, |this, window, cx| {
                this.record(capture(window, cx), cx)
            })
            .detach();
            self
        });
        cx.on_app_quit(move |cx| {
            let write = saver.update(cx, |saver, cx| saver.write_unwritten(cx));
            async move {
                if let Err(failed) = write.await {
                    let error = failed.1;
                    // see NGG-2331
                    tracing::warn!(%error, "{WINDOW_BOUNDS_SAVE_FAILED}");
                }
            }
        })
        .detach();
    }
}
