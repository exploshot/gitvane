use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Div, ElementId, Entity, ObjectFit, SharedString, Window, div, px, relative, rgb};
use gpui_base::{h_flex, v_flex};

use crate::atoms::{
    ButtonKind, SliderRange, button, meta_text, muted_text, press, slider_state, sync_slider,
    value_slider,
};
use crate::copy;
use crate::element_ids::lfs_download_id;
use crate::model::{
    AFTER_SIDE, BEFORE_SIDE, DiffLayout, ReadyImage, SoundDeck, SoundDecks, SoundPreview,
    SoundReady,
};
use crate::molecules::content_layout as layout;
use crate::molecules::{LfsDownloadState, Picture, lfs_download_row, mode_pill};
use crate::organisms::image_compare::comparison;
use crate::theme;

comparison!(SoundCompare, sound_compare, SoundPreview, decks: SoundDecks);

fn picture_strip(picture: &ReadyImage, share: f32) -> Div {
    div().relative().h(px(theme::SOUND_PICTURE_HEIGHT_PX)).w(relative(share)).child(Picture {
        image: picture.image.clone(),
        raster_bytes: picture.raster_bytes(),
        fit: ObjectFit::Fill,
    })
}

fn side_strip(
    label: &'static str,
    preview: Option<&SoundPreview>,
    lfs: Option<&LfsDownloadState>,
    lfs_id: SharedString,
    longest: f32,
) -> Div {
    let column = v_flex().flex_1().min_w_0().gap_1();
    match preview {
        Some(SoundPreview::Ready(ready)) => {
            let facts = ready.facts;
            let line = copy::sound_facts(label, facts.seconds(), facts.rate, facts.channels);
            column
                .child(muted_text(line))
                .children(facts.damaged.then(|| meta_text(copy::SOUND_DAMAGED)))
                .child(picture_strip(&ready.picture, facts.seconds() / longest))
        }
        Some(SoundPreview::Notice(notice)) => column
            .child(muted_text(copy::sound_side_notice(label, notice.line())))
            .children(lfs.cloned().map(|state| lfs_download_row(lfs_id, state))),
        Some(SoundPreview::Loading) => column.child(muted_text(copy::JOB_LOADING_SOUND)),
        None => {
            column.child(muted_text(copy::sound_side_notice(label, copy::SOUND_ABSENT.as_str())))
        }
    }
}

fn ready(preview: Option<&SoundPreview>) -> Option<Arc<SoundReady>> {
    match preview {
        Some(SoundPreview::Ready(ready)) => Some(Arc::clone(ready)),
        Some(SoundPreview::Loading | SoundPreview::Notice(_)) | None => None,
    }
}

fn controls(
    deck: &Entity<SoundDeck>,
    sides: &[Option<Arc<SoundReady>>; 2],
    key: &str,
    longest: f32,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let state = deck.read(cx);
    let side = state.audible(sides[BEFORE_SIDE].is_some(), sides[AFTER_SIDE].is_some());
    let (position, playing, difference) =
        (state.position, state.playing(), state.showing_difference);
    let seek = deck.downgrade();
    let slider = slider_state(
        ElementId::Name(format!("{key}-position-{longest}").into()),
        SliderRange { min: 0.0, max: longest, step: theme::SOUND_SEEK_STEP_SECONDS },
        position,
        Some(Rc::new(move |seconds: f32, cx: &mut App| {
            if let Some(deck) = seek.upgrade() {
                deck.update(cx, |deck, cx| deck.seek(seconds, cx));
            }
        })),
        window,
        cx,
    );
    sync_slider(&slider, position, window, cx);
    let sources =
        [BEFORE_SIDE, AFTER_SIDE].map(|side| sides[side].as_ref().map(|r| Arc::clone(&r.samples)));
    let play = deck.clone();
    let label = if playing { copy::COMMON_PAUSE } else { copy::SOUND_PLAY };
    let mut row = h_flex().gap_2().items_center().child(button(
        ButtonKind::Secondary,
        "sound-play",
        label,
        press(move |_, _, cx| {
            play.update(cx, |deck, cx| deck.toggle(sources.clone(), cx));
        }),
    ));
    if let [Some(before), Some(after)] = sides {
        for (index, id, label) in [
            (BEFORE_SIDE, "sound-before", copy::COMMON_BEFORE),
            (AFTER_SIDE, "sound-after", copy::COMMON_AFTER),
        ] {
            let listen = deck.clone();
            row = row.child(mode_pill(id, label, !difference && side == index, move |_, _, cx| {
                listen.update(cx, |deck, cx| deck.listen(index, cx));
            }));
        }
        let compare = deck.clone();
        let pair = [Arc::clone(before), Arc::clone(after)];
        row = row.child(mode_pill(
            "sound-difference",
            copy::SOUND_DIFFERENCE,
            difference,
            move |_, _, cx| {
                compare.update(cx, |deck, cx| deck.compare(pair.clone(), cx));
            },
        ));
    }
    row.child(div().flex_1().child(value_slider(&slider, copy::SOUND_POSITION, cx)))
        .child(meta_text(copy::sound_position(position, longest)))
}

impl RenderOnce for SoundCompare {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let deck = self.decks.open(&self.key, cx);
        let sides = [ready(self.before.as_ref()), ready(self.after.as_ref())];
        let longest =
            sides.iter().flatten().map(|side| side.facts.seconds()).fold(0.0_f32, f32::max);
        let shown = deck.read(cx);
        let difference = shown.difference.clone().filter(|_| shown.showing_difference);
        let arrange = match self.layout {
            DiffLayout::Unified => v_flex().gap_2(),
            DiffLayout::Split => h_flex().gap_2().items_start(),
        };
        let strips = match difference {
            Some(picture) => v_flex()
                .gap_1()
                .child(muted_text(copy::SOUND_DIFFERENCE_LEGEND))
                .child(picture_strip(&picture, 1.0)),
            None => arrange
                .child(side_strip(
                    copy::COMMON_BEFORE.as_str(),
                    self.before.as_ref(),
                    self.before_lfs.as_ref(),
                    lfs_download_id(&format!("{}-before", self.key)),
                    longest,
                ))
                .child(side_strip(
                    copy::COMMON_AFTER.as_str(),
                    self.after.as_ref(),
                    self.after_lfs.as_ref(),
                    lfs_download_id(&format!("{}-after", self.key)),
                    longest,
                )),
        };
        let controls =
            (longest > 0.0).then(|| controls(&deck, &sides, &self.key, longest, window, cx));
        layout::column(layout::COMPACT)
            .w_full()
            .h(px(theme::DIFF_SOUND_BLOCK_ROWS as f32 * theme::sized(theme::ROW_H_DENSE_PX)))
            .overflow_hidden()
            .p(px(theme::SPACE_8_PX))
            .bg(rgb(theme::palette().surface))
            .child(strips.flex_1().min_h_0())
            .children(controls)
    }
}
