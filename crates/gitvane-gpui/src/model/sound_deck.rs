use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity};
use shared_errors::Result;
use shared_types::DiffBlob;

use crate::copy;
use crate::messages::report_view_failure;
use crate::model::{
    PcmSound, ReadyImage, SoundLoading, SoundReady, SoundSamples, difference_picture, png_picture,
};
use crate::sound_player::SoundPlayer;
use crate::theme;

pub const BEFORE_SIDE: usize = 0;
pub const AFTER_SIDE: usize = 1;

pub type SoundVersions = [Option<DiffBlob>; 2];

#[derive(Default)]
struct Decks {
    shown: HashMap<String, SoundVersions>,
    open: HashMap<String, Entity<SoundDeck>>,
}

#[derive(Clone, Default)]
pub struct SoundDecks(Rc<RefCell<Decks>>);

impl SoundDecks {
    pub fn open(&self, key: &str, cx: &mut App) -> Entity<SoundDeck> {
        let mut decks = self.0.borrow_mut();
        decks.open.entry(key.to_owned()).or_insert_with(|| cx.new(|_| SoundDeck::default())).clone()
    }

    pub fn close(&self) {
        self.0.borrow_mut().open.clear();
    }

    pub fn show(&self, shown: HashMap<String, SoundVersions>) {
        let mut decks = self.0.borrow_mut();
        let Decks { shown: before, open } = &mut *decks;
        open.retain(|key, _| before.get(key).is_some() && before.get(key) == shown.get(key));
        *before = shown;
    }
}

#[derive(Default)]
pub struct SoundDeck {
    player: Option<SoundPlayer>,
    starting: bool,
    ticking: bool,
    chose_before: bool,
    idle_ms: u64,
    pub position: f32,
    pub difference: Option<ReadyImage>,
    pub showing_difference: bool,
}

async fn loaded(side: Option<SoundLoading>) -> Result<Option<PcmSound>> {
    match side {
        Some(loading) => loading.await.map(Some),
        None => Ok(None),
    }
}

impl SoundDeck {
    pub fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(SoundPlayer::is_playing)
    }

    pub fn seek(&mut self, seconds: f32, cx: &mut Context<Self>) {
        self.position = seconds;
        if let Some(player) = &self.player {
            player.seek(seconds);
        }
        cx.notify();
    }

    pub fn listen(&mut self, side: usize, cx: &mut Context<Self>) {
        self.chose_before = side == BEFORE_SIDE;
        self.showing_difference = false;
        if let Some(player) = &self.player {
            player.set_side(side);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, sources: [Option<SoundSamples>; 2], cx: &mut Context<Self>) {
        match &self.player {
            Some(player) if player.is_playing() => player.pause(),
            Some(player) => {
                if let Err(error) = player.play() {
                    self.fail(error.to_string(), cx);
                }
                self.tick(cx);
            }
            None if !self.starting => {
                self.starting = true;
                let [before, after] = sources.map(|source| source.map(|samples| samples()));
                cx.spawn(async move |deck, cx| {
                    let (before, after) = (loaded(before).await, loaded(after).await);
                    let Some(deck) = deck.upgrade() else {
                        return;
                    };
                    deck.update(cx, |deck, cx| match (before, after) {
                        (Ok(before), Ok(after)) => deck.start([before, after], cx),
                        (Err(error), _) | (_, Err(error)) => deck.fail(error.to_string(), cx),
                    });
                })
                .detach();
            }
            None => {}
        }
        cx.notify();
    }

    pub fn audible(&self, has_before: bool, has_after: bool) -> usize {
        if has_before && (self.chose_before || !has_after) { BEFORE_SIDE } else { AFTER_SIDE }
    }

    fn start(&mut self, sides: [Option<PcmSound>; 2], cx: &mut Context<Self>) {
        self.starting = false;
        let side = self.audible(sides[BEFORE_SIDE].is_some(), sides[AFTER_SIDE].is_some());
        let opened = SoundPlayer::open(sides, side).and_then(|player| {
            player.seek(self.position);
            player.play()?;
            Ok(player)
        });
        match opened {
            Ok(player) => {
                self.player = Some(player);
                self.tick(cx);
            }
            Err(error) => self.fail(error.to_string(), cx),
        }
        cx.notify();
    }

    fn release_when_idle(&mut self) {
        self.idle_ms = if self.playing() { 0 } else { self.idle_ms + theme::SOUND_TICK_MS };
        if self.idle_ms >= theme::SOUND_RELEASE_AFTER_MS {
            self.player = None;
            self.idle_ms = 0;
        }
    }

    fn fail(&mut self, detail: String, cx: &mut Context<Self>) {
        self.starting = false;
        self.player = None;
        report_view_failure(&detail, copy::sound_playback_failed(&detail), cx);
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |deck, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(theme::SOUND_TICK_MS)).await;
                let Some(deck) = deck.upgrade() else {
                    return;
                };
                let going = deck.update(cx, |deck, cx| {
                    if let Some(player) = &deck.player {
                        deck.position = player.position();
                        if player.has_failed() {
                            deck.fail(copy::SOUND_DEVICE_LOST.to_owned(), cx);
                        }
                    }
                    deck.release_when_idle();
                    deck.ticking = deck.player.is_some();
                    cx.notify();
                    deck.ticking
                });
                if !going {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn compare(&mut self, sides: [Arc<SoundReady>; 2], cx: &mut Context<Self>) {
        self.showing_difference = true;
        cx.notify();
        if self.difference.is_some() {
            return;
        }
        let renderer = cx.svg_renderer();
        let drawing = cx.background_executor().spawn(async move {
            let [before, after] = sides;
            png_picture(&difference_picture(&before.spectrum, &after.spectrum), renderer)
        });
        cx.spawn(async move |deck, cx| {
            let drawn = drawing.await;
            let Some(deck) = deck.upgrade() else {
                return;
            };
            deck.update(cx, |deck, cx| match drawn {
                Ok(picture) => {
                    deck.difference = Some(picture);
                    cx.notify();
                }
                Err(error) => deck.fail(error.to_string(), cx),
            });
        })
        .detach();
    }
}
