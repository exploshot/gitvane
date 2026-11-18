use gpui::prelude::*;
use gpui::{AnyView, App, FontWeight, SharedString, Window, div, px, rgb};

use crate::atoms::{SurfaceVariant, opaque_surface};
use crate::model::TooltipCard;
use crate::theme;

struct CardTooltip(TooltipCard);

impl Render for CardTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette();
        let structured = !self.0.rows.is_empty();
        let rows = self.0.rows.iter().map(|row| {
            div()
                .flex()
                .gap(px(theme::TOOLTIP_ROW_GAP_PX))
                .child(
                    div()
                        .flex_none()
                        .w(px(theme::TOOLTIP_LABEL_WIDTH_PX))
                        .text_color(rgb(palette.text_muted))
                        .child(SharedString::from(row.label.clone())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.value.clone())),
                )
        });
        opaque_surface(SurfaceVariant::Island)
            .max_w(px(theme::TOOLTIP_MAX_WIDTH_PX))
            .px(px(theme::TOOLTIP_PADDING_X_PX))
            .py(px(theme::TOOLTIP_PADDING_Y_PX))
            .gap(px(theme::TOOLTIP_ROW_GAP_PX))
            .text_size(px(theme::TOOLTIP_TEXT_PX))
            .text_color(rgb(palette.text))
            .child(
                div()
                    .min_w_0()
                    .when(structured, |title| title.font_weight(FontWeight::SEMIBOLD))
                    .child(SharedString::from(self.0.title.clone())),
            )
            .children(rows)
    }
}

pub fn card_tooltip(card: TooltipCard) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| cx.new(|_| CardTooltip(card.clone())).into()
}

pub fn text_tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text: SharedString = text.into();
    card_tooltip(TooltipCard::titled(text.to_string()))
}
