use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{AnyView, App, FontWeight, SharedString, Window, div, px, rgb};

use crate::atoms::{SurfaceVariant, opaque_surface};
use crate::model::TooltipCard;
use crate::theme;

const NEVER_SHOWN: u64 = u64::MAX;
const MS_PER_SECOND: u64 = 1000;

static CLOCK_START: OnceLock<Instant> = OnceLock::new();
static LAST_SHOWN_MS: AtomicU64 = AtomicU64::new(NEVER_SHOWN);

fn now_ms() -> u64 {
    let elapsed = CLOCK_START.get_or_init(Instant::now).elapsed();
    elapsed.as_secs() * MS_PER_SECOND + u64::from(elapsed.subsec_millis())
}

fn open_delay() -> Duration {
    let last = LAST_SHOWN_MS.load(Ordering::Relaxed);
    let warm = last != NEVER_SHOWN && now_ms().saturating_sub(last) < theme::TOOLTIP_WARM_MS;
    Duration::from_millis(if warm { 0 } else { theme::TOOLTIP_OPEN_MS })
}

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
            .min_w(px(theme::TOOLTIP_MIN_WIDTH_PX))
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

fn card_tooltip(card: TooltipCard) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| {
        LAST_SHOWN_MS.store(now_ms(), Ordering::Relaxed);
        cx.new(|_| CardTooltip(card.clone())).into()
    }
}

pub trait TooltipExt: StatefulInteractiveElement + Sized {
    fn card_hint(self, card: TooltipCard) -> Self {
        self.tooltip_show_delay(open_delay()).tooltip(card_tooltip(card))
    }

    fn hint(self, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();
        self.card_hint(TooltipCard::titled(text.to_string()))
    }
}

impl<T: StatefulInteractiveElement> TooltipExt for T {}
