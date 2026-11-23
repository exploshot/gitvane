use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{BadgeTone, meta_text, outline_chip, tinted_badge};
use crate::copy;
use crate::model::{DependencyInventoryRowView, SeverityBand, StatusNote, severity_style};

pub fn severity_badge(band: Option<SeverityBand>, count: Option<usize>) -> Option<Div> {
    severity_style(band).map(|(label, tone)| match count {
        Some(count) => tinted_badge(copy::dependency_severity_count(label, count), tone),
        None => tinted_badge(label, tone),
    })
}

pub fn dependency_status_pills(row: &DependencyInventoryRowView, with_update: bool) -> Div {
    let status = row.status;
    let (label, marker) = match &row.status_note {
        StatusNote::Inline(days) => (copy::dependency_status_with_days(status.label, days), None),
        StatusNote::Marker(text, tone) => (status.label.to_owned(), Some((text, *tone))),
        StatusNote::None => (status.label.to_owned(), None),
    };
    let pill = if status.tone == BadgeTone::Neutral {
        meta_text(label).into_any_element()
    } else {
        tinted_badge(label, status.tone).into_any_element()
    };
    let update = row
        .update
        .filter(|_| with_update)
        .map(|(kind, tone)| tinted_badge(copy::dependency_update_pill(kind), tone));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(pill)
        .children(marker.map(|(text, tone)| outline_chip(SharedString::from(text.clone()), tone)))
        .children(update)
}
