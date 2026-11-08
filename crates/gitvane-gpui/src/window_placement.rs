use shared_types::window_bounds::{SavedWindowBounds, WindowMode, WindowRect};

pub const FIRST_LAUNCH_VISIBLE_FRACTION: f32 = 0.85;
const HALF: f32 = 2.0;

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayArea {
    pub id: Option<String>,
    pub visible: WindowRect,
}

impl WindowRect {
    fn is_usable(&self) -> bool {
        [self.x, self.y, self.width, self.height].iter().all(|value| value.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }

    fn clamped_into(&self, area: &WindowRect) -> WindowRect {
        let width = self.width.min(area.width);
        let height = self.height.min(area.height);
        WindowRect {
            x: self.x.clamp(area.x, area.x + (area.width - width)),
            y: self.y.clamp(area.y, area.y + (area.height - height)),
            width,
            height,
        }
    }
}

pub fn resolve_placement(
    saved: Option<&SavedWindowBounds>,
    displays: &[DisplayArea],
    primary: &DisplayArea,
) -> SavedWindowBounds {
    match saved.filter(|saved| saved.rect.is_usable()) {
        Some(saved) => restored(saved, displays, primary),
        None => first_launch(primary),
    }
}

fn restored(
    saved: &SavedWindowBounds,
    displays: &[DisplayArea],
    primary: &DisplayArea,
) -> SavedWindowBounds {
    let display = displays
        .iter()
        .find(|display| display.id.is_some() && display.id == saved.display_id)
        .map_or(primary, |display| display);
    SavedWindowBounds {
        rect: saved.rect.clamped_into(&display.visible),
        mode: saved.mode,
        display_id: display.id.clone(),
    }
}

fn first_launch(primary: &DisplayArea) -> SavedWindowBounds {
    let visible = &primary.visible;
    let width = visible.width * FIRST_LAUNCH_VISIBLE_FRACTION;
    let height = visible.height * FIRST_LAUNCH_VISIBLE_FRACTION;
    SavedWindowBounds {
        rect: WindowRect {
            x: visible.x + (visible.width - width) / HALF,
            y: visible.y + (visible.height - height) / HALF,
            width,
            height,
        },
        mode: WindowMode::Maximized,
        display_id: primary.id.clone(),
    }
}
