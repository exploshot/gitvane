use std::sync::Arc;

use gpui::{App, AppContext, Bounds, Context, DisplayId, Entity, Pixels, Window, WindowBounds};
use gpui::{point, px, size};
use store::{SavedWindowBounds, SqlStore, WindowMode, WindowRect};

use crate::copy::{WINDOW_BOUNDS_SAVE_FAILED, WINDOW_TITLE};
use crate::window_placement::{DisplayArea, resolve_placement};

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
    let primary = display_area(cx.primary_display()?.as_ref());
    let displays = cx.displays();
    let areas: Vec<DisplayArea> = displays.iter().map(|d| display_area(d.as_ref())).collect();
    let resolved = resolve_placement(saved, &areas, &primary)?;
    let rect = to_bounds(resolved.rect);
    let bounds = match resolved.mode {
        WindowMode::Windowed => WindowBounds::Windowed(rect),
        WindowMode::Maximized => WindowBounds::Maximized(rect),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(rect),
    };
    let display_id = areas
        .iter()
        .zip(&displays)
        .find(|(area, _)| area.id.is_some() && area.id == resolved.display_id)
        .map(|(_, display)| display.id());
    Some(LaunchPlacement { bounds, display_id })
}

pub fn capture(window: &Window, cx: &App) -> SavedWindowBounds {
    let (mode, bounds) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) if window.is_maximized() => (WindowMode::Maximized, bounds),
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

struct LatestBounds(Option<SavedWindowBounds>);

pub fn attach(store: Arc<SqlStore>, window: &mut Window, cx: &mut App) {
    let latest: Entity<LatestBounds> = cx.new(|cx: &mut Context<LatestBounds>| {
        cx.observe_window_bounds(window, |latest, window, cx| {
            latest.0 = Some(capture(window, cx));
        })
        .detach();
        LatestBounds(None)
    });
    cx.on_app_quit(move |cx| {
        let pending = latest.update(cx, |latest, _| latest.0.take());
        let store = Arc::clone(&store);
        let write = cx.background_executor().spawn(async move {
            match pending {
                Some(bounds) => store::put_window_bounds(&store, &bounds),
                None => Ok(()),
            }
        });
        async move {
            if let Err(error) = write.await {
                eprintln!("{WINDOW_TITLE}: {WINDOW_BOUNDS_SAVE_FAILED}: {error}");
            }
        }
    })
    .detach();
}
