use std::rc::Rc;
use std::time::SystemTime;

use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{App, Context, Deferred, Entity, Pixels, Point};
use shared_errors::Result;
use shared_types::FileBlame;

use super::hover_card::drive_scoped_hover_card;
use crate::atoms::{AvatarSource, ClickHandler};
use crate::copy;
use crate::messages::MessageCentre;
use crate::model::times::epoch_seconds;
use crate::model::{
    Before, BlameCommit, BlameModel, CommitCard, InspectionEffect, InspectionRequest,
};
use crate::molecules::{
    HovercardActions, IssueHover, IssueOpen, blame_hovercard, hovercard_host, keyed_hover,
};
use crate::theme;

pub struct BlameCardParts<'a> {
    pub picture: Option<AvatarSource>,
    pub binding: ReferenceBinding<'a>,
    pub actions: HovercardActions,
    pub on_show: Option<ClickHandler>,
    pub on_before: Option<ClickHandler>,
}

impl BlameCardParts<'_> {
    pub fn without_issues(picture: Option<AvatarSource>) -> Self {
        let on_issue: IssueOpen = Rc::new(|_, _, _, _| {});
        let on_issue_hover: IssueHover = Rc::new(|_, _, _, _| {});
        Self {
            picture,
            binding: ReferenceBinding { prefixes: &[], provider_path: None },
            actions: (on_issue, on_issue_hover),
            on_show: None,
            on_before: None,
        }
    }
}

pub(crate) fn report_inspection<V: 'static>(
    messages: &Entity<MessageCentre>,
    effect: InspectionEffect,
    cx: &mut Context<V>,
) {
    if let InspectionEffect::Failed(detail) = effect {
        messages
            .update(cx, |messages, cx| messages.push(copy::INSPECTION_FAILED, Some(detail), cx));
    }
    cx.notify();
}

pub trait BlameHost: Sized + 'static {
    fn blame_model(&self) -> &BlameModel;
    fn blame_model_mut(&mut self) -> &mut BlameModel;
    fn blame_card(&self) -> &CommitCard;
    fn blame_card_mut(&mut self) -> &mut CommitCard;
    fn blame_messages(&self) -> &Entity<MessageCentre>;
    fn start_blame(&mut self, request: InspectionRequest, cx: &mut Context<Self>);
    fn blame_card_parts(&self, commit: &BlameCommit, cx: &mut Context<Self>) -> BlameCardParts<'_>;

    fn flip_blame(&mut self, target: Option<Before>, cx: &mut Context<Self>) {
        if self.blame_model().enabled() {
            self.reset_blame();
            cx.notify();
            return;
        }
        match target {
            Some(target) => self.begin_blame(target, cx),
            None => self
                .blame_messages()
                .update(cx, |messages, cx| messages.push(copy::BLAME_NEEDS_TARGET, None, cx)),
        }
    }

    fn reload_blame(&mut self, target: Option<Before>, cx: &mut Context<Self>) {
        if !self.blame_model().enabled() {
            return;
        }
        match target {
            Some(target) if self.blame_model().targets(&target.path, &target.revision) => {}
            Some(target) => self.begin_blame(target, cx),
            None => self.reset_blame(),
        }
    }

    fn reset_blame(&mut self) {
        self.blame_model_mut().disable();
        self.dismiss_blame_card();
    }

    fn begin_blame(&mut self, target: Before, cx: &mut Context<Self>) {
        self.dismiss_blame_card();
        let request = self.blame_model_mut().begin(target);
        self.start_blame(request, cx);
        cx.notify();
    }

    fn apply_blame(&mut self, generation: u64, outcome: Result<FileBlame>, cx: &mut Context<Self>) {
        let now = epoch_seconds(SystemTime::now());
        let effect = self.blame_model_mut().apply(generation, outcome, now);
        report_inspection(self.blame_messages(), effect, cx);
    }

    fn hover_blame_card(
        &mut self,
        sha: &str,
        entered: bool,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        drive_scoped_hover_card(
            self,
            |view: &mut Self| view.blame_card_mut(),
            sha,
            (entered, pointer),
            None,
            Self::redraw_blame,
            cx,
        );
    }

    fn redraw_blame(&mut self, cx: &mut Context<Self>) {
        cx.notify();
    }

    fn dismiss_blame_card(&mut self) {
        self.blame_card_mut().dismiss();
    }

    fn blame_hover_action(entity: &Entity<Self>) -> IssueHover {
        let entity = entity.clone();
        Rc::new(move |sha: &str, entered: bool, pointer: Point<Pixels>, cx: &mut App| {
            entity.update(cx, |view, cx| view.hover_blame_card(sha, entered, pointer, cx));
        })
    }

    fn blame_card_host(&self, cx: &mut Context<Self>) -> Option<Deferred> {
        let sha = self.blame_card().open()?.to_owned();
        let commit = self.blame_model().commit(&sha)?;
        let on_hover = keyed_hover(&Self::blame_hover_action(&cx.entity()), &sha);
        let parts = self.blame_card_parts(commit, cx);
        Some(hovercard_host(
            blame_hovercard(
                commit,
                parts.picture,
                parts.binding,
                &parts.actions,
                parts.on_show,
                parts.on_before,
            )
            .into_any_element(),
            theme::COMMIT_CARD_WIDTH_PX,
            self.blame_card().anchor(),
            on_hover,
            None,
        ))
    }
}
