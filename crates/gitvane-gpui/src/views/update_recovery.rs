use std::path::PathBuf;
use std::time::SystemTime;

use gitvane_core::app_install::{
    BundleTools, MacTools, Starting, go_back_to_copy, try_update_again,
};
use gpui::prelude::*;
use gpui::{App, Context, Render, Window, div, px, rgb};
use shared_errors::Result;

use crate::atoms::{ButtonKind, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{UPDATE_GO_BACK_ID, UPDATE_TRY_AGAIN_ID};
use crate::messages::failure_detail;
use crate::model::times::{epoch_seconds, relative_long};
use crate::theme;

pub struct UpdateRecovery {
    data: PathBuf,
    app: PathBuf,
    tag: &'static str,
    offer: Option<(SystemTime, PathBuf)>,
    refusal: Option<String>,
}

impl UpdateRecovery {
    pub fn new(
        data: PathBuf,
        app: PathBuf,
        tag: &'static str,
        offer: Option<(SystemTime, PathBuf)>,
    ) -> Self {
        Self { data, app, tag, offer, refusal: None }
    }

    fn restart_after(
        &mut self,
        change: impl FnOnce(&Starting<'_>) -> Result<()>,
        cx: &mut Context<Self>,
    ) {
        let start = Starting {
            tools: &MacTools,
            data: &self.data,
            app: &self.app,
            tag: self.tag,
            process: std::process::id(),
        };
        match change(&start).and_then(|()| MacTools.launch(&self.app)) {
            Ok(()) => App::quit(cx),
            Err(error) => self.refusal = Some(failure_detail(&error)),
        }
        cx.notify();
    }
}

impl Render for UpdateRecovery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, text) = match self.offer {
            Some(_) => (copy::UPDATE_BLOCKED_TITLE, copy::UPDATE_BLOCKED_TEXT),
            None => (copy::UPDATE_STARTING_TITLE, copy::UPDATE_STARTING_TEXT),
        };
        let choices = self.offer.clone().map(|(copied, set_aside)| {
            let now = epoch_seconds(SystemTime::now());
            let copied = relative_long(now, epoch_seconds(copied));
            let aside = copy::update_set_aside(&set_aside.display().to_string());
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(theme::SPACE_12_PX))
                .child(muted_text(aside))
                .child(button(
                    ButtonKind::Primary,
                    UPDATE_TRY_AGAIN_ID,
                    copy::UPDATE_TRY_AGAIN,
                    Some(Box::new(
                        cx.listener(|view, _, _, cx| view.restart_after(try_update_again, cx)),
                    )),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    UPDATE_GO_BACK_ID,
                    copy::update_go_back(&copied),
                    Some(Box::new(cx.listener(move |view, _, _, cx| {
                        view.restart_after(|start| go_back_to_copy(start, &set_aside), cx)
                    }))),
                ))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .justify_center()
            .gap(px(theme::SPACE_12_PX))
            .p(px(theme::SPACE_32_PX))
            .bg(rgb(theme::palette().surface))
            .text_color(rgb(theme::palette().text))
            .child(section_title(title))
            .child(muted_text(text))
            .children(choices)
            .children(self.refusal.clone().map(muted_text))
    }
}
