use std::time::Duration;

use gpui::{AsyncApp, Context, Pixels, Point, WeakEntity};

use crate::model::{CardTimer, CommitCard};

pub(crate) type CardOpened<V> = fn(&mut V, &str, &mut Context<V>);

pub(crate) fn drive_hover_card<V: 'static>(
    view: &mut V,
    slot: fn(&mut V) -> &mut CommitCard,
    key: &str,
    (entered, pointer): (bool, Point<Pixels>),
    opened: Option<CardOpened<V>>,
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
    spawn_card_timer(slot, timer, key.to_owned(), opened, cx);
}

fn spawn_card_timer<V: 'static>(
    slot: fn(&mut V) -> &mut CommitCard,
    timer: CardTimer,
    key: String,
    opened: Option<CardOpened<V>>,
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
                    cx.notify();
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
