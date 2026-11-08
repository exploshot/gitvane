use store::{SavedWindowBounds, WindowMode, WindowRect};

pub const FIRST_LAUNCH_VISIBLE_FRACTION: f32 = 0.85;
const CENTRE_MARGIN_FACTOR: f32 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayArea {
    pub id: Option<String>,
    pub visible: WindowRect,
}

enum SavedDisplay<'a> {
    Present(&'a DisplayArea),
    Missing,
}

fn is_usable(rect: &WindowRect) -> bool {
    [rect.x, rect.y, rect.width, rect.height].iter().all(|value| value.is_finite())
        && rect.width > 0.0
        && rect.height > 0.0
}

fn clamped_into(rect: &WindowRect, area: &WindowRect) -> WindowRect {
    let width = rect.width.min(area.width);
    let height = rect.height.min(area.height);
    WindowRect {
        x: rect.x.clamp(area.x, area.x + (area.width - width)),
        y: rect.y.clamp(area.y, area.y + (area.height - height)),
        width,
        height,
    }
}

fn find_saved_display<'a>(
    saved: &SavedWindowBounds,
    displays: &'a [DisplayArea],
) -> SavedDisplay<'a> {
    match displays.iter().find(|display| display.id.is_some() && display.id == saved.display_id) {
        Some(display) => SavedDisplay::Present(display),
        None => SavedDisplay::Missing,
    }
}

pub fn resolve_placement(
    saved: Option<&SavedWindowBounds>,
    displays: &[DisplayArea],
    primary: &DisplayArea,
) -> Option<SavedWindowBounds> {
    if !is_usable(&primary.visible) {
        return None;
    }
    let usable: Vec<DisplayArea> =
        displays.iter().filter(|display| is_usable(&display.visible)).cloned().collect();
    match saved.filter(|saved| is_usable(&saved.rect)) {
        Some(saved) => {
            let display = match find_saved_display(saved, &usable) {
                SavedDisplay::Present(display) => display,
                SavedDisplay::Missing => primary,
            };
            Some(SavedWindowBounds {
                rect: clamped_into(&saved.rect, &display.visible),
                mode: saved.mode,
                display_id: display.id.clone(),
            })
        }
        None => Some(first_launch(primary)),
    }
}

fn first_launch(primary: &DisplayArea) -> SavedWindowBounds {
    let visible = &primary.visible;
    let width = visible.width * FIRST_LAUNCH_VISIBLE_FRACTION;
    let height = visible.height * FIRST_LAUNCH_VISIBLE_FRACTION;
    SavedWindowBounds {
        rect: WindowRect {
            x: visible.x + (visible.width - width) * CENTRE_MARGIN_FACTOR,
            y: visible.y + (visible.height - height) * CENTRE_MARGIN_FACTOR,
            width,
            height,
        },
        mode: WindowMode::Maximized,
        display_id: primary.id.clone(),
    }
}
