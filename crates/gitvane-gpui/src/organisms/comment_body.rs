use gpui::prelude::*;
use gpui::{App, Div, ElementId, SharedString, Window, div};

use crate::atoms::written_markdown;
use crate::model::{BodySegment, body_segments};
use crate::molecules::suggestion_block;
use crate::organisms::diagram_block;
use crate::theme::ThemeStyle;
use gpui_base::v_flex;

pub fn comment_body(id: SharedString, segments: &[BodySegment]) -> Div {
    v_flex().gap_2().children(segments.iter().enumerate().map(|(index, segment)| {
        match segment {
            BodySegment::Markdown(text) => div()
                .type_primary()
                .child(written_markdown(ElementId::from((id.clone(), index)), text.clone()))
                .into_any_element(),
            BodySegment::Suggestion {
                original,
                suggested,
                original_emphases,
                suggested_emphases,
            } => suggestion_block(original, original_emphases, suggested, suggested_emphases)
                .into_any_element(),
            BodySegment::Diagram { source } => {
                diagram_block(ElementId::from((id.clone(), index)), source)
            }
        }
    }))
}

#[derive(IntoElement)]
struct PlainBody {
    id: SharedString,
    body: String,
}

struct ParsedBody {
    body: String,
    segments: Vec<BodySegment>,
}

impl ParsedBody {
    fn new(body: String) -> Self {
        Self { segments: body_segments(&body), body }
    }
}

impl RenderOnce for PlainBody {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = (ElementId::from(self.id.clone()), "parsed-body");
        let state = window.use_keyed_state(key, cx, |_, _| ParsedBody::new(self.body.clone()));
        if state.read(cx).body != self.body {
            state.update(cx, |parsed, _| *parsed = ParsedBody::new(self.body));
        }
        comment_body(self.id, &state.read(cx).segments)
    }
}

pub fn plain_comment_body(id: SharedString, body: &str) -> impl IntoElement + use<> {
    PlainBody { id, body: body.to_owned() }
}
