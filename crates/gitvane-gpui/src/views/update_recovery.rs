use std::path::PathBuf;
use std::time::SystemTime;

use gitvane_core::app_install::{
    BundleTools, MacTools, Starting, go_back_to_copy, try_update_again,
};
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Div, Render, SharedString, Window, px, rgb};
use shared_errors::Result;

use crate::atoms::{ButtonKind, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{UPDATE_GO_BACK_ID, UPDATE_QUIT_ID, UPDATE_RETRY_ID, UPDATE_TRY_AGAIN_ID};
use crate::messages::failure_detail;
use crate::model::times::{epoch_seconds, relative_long};
use crate::theme;

#[derive(Debug, Clone)]
pub enum RecoveryOffer {
    Blocked(Option<(SystemTime, PathBuf)>),
    Starting,
    Busy(String),
}

pub struct AlreadyRunning;

impl Render for AlreadyRunning {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let quit = button(
            ButtonKind::Primary,
            UPDATE_QUIT_ID,
            copy::UPDATE_QUIT,
            Some(Box::new(cx.listener(|_, _, _, cx| App::quit(cx)))),
        );
        notice(copy::ALREADY_RUNNING_TITLE.as_str())
            .child(muted_text(copy::ALREADY_RUNNING_TEXT))
            .child(quit)
    }
}

pub(super) fn notice(title: &'static str) -> Div {
    gpui_base::v_flex()
        .size_full()
        .items_start()
        .justify_center()
        .gap(px(theme::SPACE_12_PX))
        .p(px(theme::SPACE_32_PX))
        .bg(rgb(theme::palette().surface))
        .text_color(rgb(theme::palette().text))
        .child(section_title(title))
}

pub struct UpdateRecovery {
    data: PathBuf,
    app: PathBuf,
    tag: &'static str,
    offer: RecoveryOffer,
    refusal: Option<String>,
    working: bool,
}

impl UpdateRecovery {
    pub fn new(data: PathBuf, app: PathBuf, tag: &'static str, offer: RecoveryOffer) -> Self {
        Self { data, app, tag, offer, refusal: None, working: false }
    }

    pub fn is_working(&self) -> bool {
        self.working
    }

    fn restart_after(
        &mut self,
        change: impl FnOnce(&Starting<'_>) -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.working {
            return;
        }
        self.working = true;
        self.refusal = None;
        cx.notify();
        let (data, app, tag) = (self.data.clone(), self.app.clone(), self.tag);
        let restart = cx.background_executor().spawn(async move {
            let start = Starting {
                tools: &MacTools,
                data: &data,
                app: &app,
                tag,
                process: std::process::id(),
            };
            change(&start).and_then(|()| MacTools.launch(&app))
        });
        cx.spawn(async move |view, cx| {
            let outcome = restart.await;
            let shown = view.update(cx, |view, cx| {
                view.working = false;
                match outcome {
                    Ok(()) => App::quit(cx),
                    Err(error) => view.refusal = Some(failure_detail(&error)),
                }
                cx.notify();
            });
            if let Err(error) = shown {
                tracing::warn!(%error, "the recovery window closed before the restart ended");
            }
        })
        .detach();
    }
}

fn choice(
    kind: ButtonKind,
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &mut Context<UpdateRecovery>,
    act: impl Fn(&mut UpdateRecovery, &mut Context<UpdateRecovery>) + 'static,
) -> AnyElement {
    let press = cx.listener(move |view, _, _, cx| act(view, cx));
    button(kind, id, label, Some(Box::new(press))).into_any_element()
}

fn try_again(cx: &mut Context<UpdateRecovery>) -> AnyElement {
    choice(ButtonKind::Primary, UPDATE_TRY_AGAIN_ID, copy::UPDATE_TRY_AGAIN, cx, |view, cx| {
        view.restart_after(try_update_again, cx)
    })
}

impl Render for UpdateRecovery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, text) = match self.offer {
            RecoveryOffer::Blocked(_) => {
                (copy::UPDATE_BLOCKED_TITLE, Some(copy::UPDATE_BLOCKED_TEXT))
            }
            RecoveryOffer::Starting => {
                (copy::UPDATE_STARTING_TITLE, Some(copy::UPDATE_STARTING_TEXT))
            }
            RecoveryOffer::Busy(_) => (copy::UPDATE_BUSY_TITLE, None),
        };
        let choices: Vec<AnyElement> = match self.offer.clone() {
            RecoveryOffer::Starting => Vec::new(),
            RecoveryOffer::Blocked(None) => {
                vec![muted_text(copy::UPDATE_COPY_MISSING).into_any_element(), try_again(cx)]
            }
            RecoveryOffer::Blocked(Some((copied, set_aside))) => {
                let now = epoch_seconds(SystemTime::now());
                let copied = relative_long(now, epoch_seconds(copied));
                let aside = copy::update_set_aside(set_aside.display().to_string());
                let go_back = choice(
                    ButtonKind::Secondary,
                    UPDATE_GO_BACK_ID,
                    copy::update_go_back(&copied),
                    cx,
                    move |view, cx| {
                        let set_aside = set_aside.clone();
                        view.restart_after(move |start| go_back_to_copy(start, &set_aside), cx)
                    },
                );
                vec![muted_text(aside).into_any_element(), try_again(cx), go_back]
            }
            RecoveryOffer::Busy(holders) => vec![
                muted_text(copy::update_busy(&holders)).into_any_element(),
                choice(
                    ButtonKind::Primary,
                    UPDATE_RETRY_ID,
                    copy::COMMON_TRY_AGAIN,
                    cx,
                    |view, cx| view.restart_after(|_| Ok(()), cx),
                ),
                choice(ButtonKind::Secondary, UPDATE_QUIT_ID, copy::UPDATE_QUIT, cx, |view, cx| {
                    if !view.working {
                        App::quit(cx)
                    }
                }),
            ],
        };
        notice(title.as_str())
            .children(text.map(muted_text))
            .children(choices)
            .children(self.refusal.clone().map(muted_text))
    }
}
