use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AsyncApp, ClickEvent, Context, Deferred, Entity, IntoElement, Pixels, Point, WeakEntity,
    Window,
};

use crate::atoms::{HoverHandler, TokenHover};
use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, push_failure};
use crate::model::{
    CardTimer, CommitCard, DependencyCardView, DependencyInsightsModel, TokenPointer,
    TokenReleaseLoad,
};
use crate::molecules::{
    DetailsAction, PanelWidth, dependency_card_border, dependency_hovercard, toned_hovercard_host,
};
use crate::runtime::{ReleaseSource, RepositoryRuntime};
use crate::theme;

pub(crate) type CardOpened<V> = fn(&mut V, &str, &mut Context<V>);
pub(crate) type CardRedraw<V> = fn(&mut V, &mut Context<V>);

pub(crate) type CardSlot<V> = fn(&mut V) -> &mut CommitCard;

pub(crate) fn dependency_token_hover<V: 'static>(
    pointed: fn(&mut V, TokenPointer) -> Option<(String, bool)>,
    slot: CardSlot<V>,
    redraw: CardRedraw<V>,
    cx: &mut Context<V>,
) -> TokenHover {
    let entity = cx.entity();
    Rc::new(move |token: TokenPointer, pointer: Point<Pixels>, cx: &mut App| {
        entity.update(cx, |view, cx| {
            if let Some((key, entered)) = pointed(view, token) {
                drive_scoped_hover_card(view, slot, &key, (entered, pointer), None, redraw, cx);
            }
        })
    })
}

pub(crate) fn dependency_card_host<V: 'static>(
    state: &CommitCard,
    (key, card): (String, &DependencyCardView),
    slot: CardSlot<V>,
    dismiss: fn(&mut V),
    details: Option<DetailsAction>,
    redraw: CardRedraw<V>,
    cx: &mut Context<V>,
) -> Deferred {
    let hover = cx.entity();
    let closer = cx.entity();
    let on_hover: HoverHandler = Box::new(move |hovered, window, cx| {
        let pointer = window.mouse_position();
        hover.update(cx, |view, cx| {
            drive_scoped_hover_card(view, slot, &key, (*hovered, pointer), None, redraw, cx)
        })
    });
    let on_close = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
        closer.update(cx, |view, cx| {
            dismiss(view);
            cx.notify();
        })
    };
    let panel = dependency_hovercard(card, state.pinned(), on_close, details).into_any_element();
    let width =
        PanelWidth::Between(theme::DEPENDENCY_CARD_MIN_WIDTH_PX, theme::COMMIT_CARD_WIDTH_PX);
    let border = dependency_card_border(card);
    toned_hovercard_host(panel, width, state.anchor(), on_hover, None, border)
}

pub(crate) fn drive_hover_card<V: 'static>(
    view: &mut V,
    slot: fn(&mut V) -> &mut CommitCard,
    key: &str,
    (entered, pointer): (bool, Point<Pixels>),
    opened: Option<CardOpened<V>>,
    cx: &mut Context<V>,
) {
    drive_scoped_hover_card(view, slot, key, (entered, pointer), opened, |_, cx| cx.notify(), cx);
}

pub(crate) fn drive_scoped_hover_card<V: 'static>(
    view: &mut V,
    slot: fn(&mut V) -> &mut CommitCard,
    key: &str,
    (entered, pointer): (bool, Point<Pixels>),
    opened: Option<CardOpened<V>>,
    redraw: CardRedraw<V>,
    cx: &mut Context<V>,
) {
    let card = slot(view);
    if entered {
        card.track_pointer(pointer);
    }
    let Some(timer) = card.hover(key, entered) else {
        return;
    };
    let timer = card.widen_close(timer, pointer);
    spawn_card_timer(slot, timer, key.to_owned(), (opened, redraw), cx);
}

fn spawn_card_timer<V: 'static>(
    slot: fn(&mut V) -> &mut CommitCard,
    timer: CardTimer,
    key: String,
    (opened, redraw): (Option<CardOpened<V>>, CardRedraw<V>),
    cx: &mut Context<V>,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let mut wait = Duration::from_millis(timer.delay_ms);
        loop {
            cx.background_executor().timer(wait).await;
            let Some(view) = this.upgrade() else {
                return;
            };
            let rest = view.update(cx, |view, cx| {
                let card = slot(view);
                if !card.confirms(timer) {
                    return None;
                }
                let rest = card.rest_remaining(timer);
                if rest.is_none() {
                    card.settle(timer, key.clone());
                    if let Some(opened) = opened.filter(|_| timer.show) {
                        opened(view, &key, cx);
                    }
                    redraw(view, cx);
                }
                rest
            });
            match rest {
                Some(left) => wait = left,
                None => return,
            }
        }
    })
    .detach();
}

pub(crate) fn spawn_token_releases<V: 'static>(
    (jobs, messages, runtime): (
        &Entity<BackgroundJobs>,
        &Entity<MessageCentre>,
        &RepositoryRuntime,
    ),
    path: &Path,
    load: TokenReleaseLoad,
    model: impl Fn(&mut V) -> &mut DependencyInsightsModel + 'static,
    cx: &mut Context<V>,
) {
    let generation = load.generation;
    let fetching = runtime.dependency_releases(
        path,
        load.rows,
        load.latest,
        generation,
        match load.offline {
            true => ReleaseSource::Cache,
            false => ReleaseSource::Registry,
        },
        None,
    );
    let reporter = messages.clone();
    spawn_tracked_with(
        jobs.clone(),
        messages.clone(),
        Some(copy::JOB_FETCHING_DEPENDENCY_RELEASES),
        JobTracking::finished(),
        fetching,
        cx,
        move |view, outcome, cx| {
            let failure = match outcome {
                Ok(fetch) => model(view).apply_token_releases(generation, fetch),
                Err(error) => model(view).token_releases_admit(generation).then_some(error),
            };
            if let Some(error) = failure {
                push_failure(&reporter, copy::DEPENDENCY_RELEASES_FAILED, &error, cx);
            }
            cx.notify();
        },
    );
}
