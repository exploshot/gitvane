use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString};

use crate::atoms::{BadgeTone, ChipSize, meta_text, outline_badge, outline_chip, tinted_badge};
use crate::copy;
use crate::element_ids::DEPENDENCY_STATUS_NOTE_CHIP_SELECTOR;
use crate::model::{DependencyStatus, SeverityBand, StatusNote, severity_style};
use crate::theme;

pub fn severity_badge(band: Option<SeverityBand>, count: Option<usize>) -> Option<Div> {
    severity_style(band).map(|(label, tone)| match count {
        Some(count) => tinted_badge(copy::dependency_severity_count(label, count), tone),
        None => tinted_badge(label, tone),
    })
}

pub fn update_badge(label: impl Into<SharedString>, tone: BadgeTone, major: bool) -> Div {
    let fill = if major { theme::DEPENDENCY_MAJOR_FILL_PERCENT } else { 0 };
    outline_badge(label, tone, fill)
}

pub fn dependency_status_pills(
    status: DependencyStatus,
    note: &StatusNote,
    update: Option<(&'static str, BadgeTone, bool)>,
) -> Div {
    let (label, marker) = match note {
        StatusNote::Inline(days) => {
            (copy::dependency_status_with_days(status.label.as_str(), days), None)
        }
        StatusNote::Marker(text, tone) => (status.label.to_owned(), Some((text, *tone))),
        StatusNote::None => (status.label.to_owned(), None),
    };
    let pill = if status.tone == BadgeTone::Neutral {
        meta_text(label).into_any_element()
    } else {
        tinted_badge(label, status.tone).into_any_element()
    };
    let update = update
        .map(|(kind, tone, major)| update_badge(copy::dependency_update_pill(kind), tone, major));
    layout::inline(layout::NORMAL)
        .child(pill)
        .children(marker.map(|(text, tone)| {
            outline_chip(SharedString::from(text.clone()), tone, ChipSize::Compact)
                .flex_shrink_1()
                .min_w_0()
                .debug_selector(|| DEPENDENCY_STATUS_NOTE_CHIP_SELECTOR.to_owned())
        }))
        .children(update)
}
