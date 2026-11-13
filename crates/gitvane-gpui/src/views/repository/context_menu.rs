use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, KeyDownEvent, MouseButton, MouseDownEvent, Pixels,
    Point, Window,
};

use super::{RepositoryState, RepositoryView};
use crate::atoms::{edited_query, placeholder_field, search_field, typed_query};
use crate::copy;
use crate::element_ids::{CONTEXT_PROMPT_ID, KEY_ENTER};
use crate::messages::MessageSeverity;
use crate::model::{
    CommandAction, ContextAction, ContextEffect, ContextTarget, items as context_items,
};
use crate::organisms::{ContextHandler, ContextMenuView, context_menu};

impl RepositoryView {
    pub(super) fn open_ref_menu(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = match &self.state {
            RepositoryState::Ready(data) => data.context_target(id),
            _ => None,
        }
        .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
    }

    pub(super) fn open_commit_menu(
        &mut self,
        sha: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .graph
            .detail(sha)
            .map(|(node, _)| ContextTarget::Commit {
                sha: sha.to_owned(),
                parents: node.parents.len(),
                summary: node.summary.clone(),
                body: node.body.clone(),
            })
            .ok_or(copy::REFUSAL_COMMIT_UNKNOWN);
        self.open_context_menu(target, position, cx);
    }

    pub(super) fn open_file_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .detail
            .file(index)
            .map(|file| ContextTarget::File { index, path: file.title.to_string() })
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
    }

    fn open_context_menu(
        &mut self,
        target: Result<ContextTarget, &'static str>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        match target {
            Ok(target) => {
                self.graph_menu = None;
                self.context.open(target);
                self.context_position = position;
            }
            Err(refusal) => self.messages.update(cx, |messages, cx| {
                messages.push_severity(MessageSeverity::Warning, refusal, None, None, cx)
            }),
        }
        cx.notify();
    }

    pub(super) fn context_action(&mut self, action: ContextAction, cx: &mut Context<Self>) {
        match action {
            ContextAction::Dismiss => self.context.close(),
            ContextAction::Cancel => self.context.cancel_prompt(),
            ContextAction::Activate(command) => {
                let head = match &self.state {
                    RepositoryState::Ready(data) => data.head_branch().cloned(),
                    _ => None,
                };
                match self.context.activate(command, head.as_ref()) {
                    Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                    Ok(None) => self.context_focus_pending = self.context.prompt_label().is_some(),
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            ContextAction::Submit => match self.context.submit_prompt() {
                Ok(Some(plan)) => self.spawn_plan(plan, cx),
                Ok(None) => self.context_focus_pending = self.context.prompt_label().is_some(),
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
        }
        cx.notify();
    }

    pub(super) fn apply_context_effect(&mut self, effect: ContextEffect, cx: &mut Context<Self>) {
        match effect {
            ContextEffect::Plan(plan) => self.spawn_plan(plan, cx),
            ContextEffect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            ContextEffect::OpenFile(index) => self.select_file(index, cx),
            ContextEffect::Rebase { upstream, head } => self.spawn_rebase_build(upstream, head, cx),
            ContextEffect::Run(kind) => self.command_action(CommandAction::Run(kind), cx),
        }
    }

    pub(super) fn context_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.context.target()?;
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let items = context_items(target, data.head_branch());
        if self.context_focus_pending {
            window.focus(&self.context_focus, cx);
            self.context_focus_pending = false;
        }
        let focused = self.context_focus.is_focused(window);
        let label = self.context.prompt_label();
        let field = self.context.prompt().and_then(|(_, text)| {
            let label = label?;
            let field = match text {
                Some(text) => search_field(CONTEXT_PROMPT_ID, text, label, focused),
                None => placeholder_field(CONTEXT_PROMPT_ID, label, focused),
            };
            Some(
                field
                    .track_focus(&self.context_focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            window.focus(&this.context_focus, cx)
                        }),
                    )
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == KEY_ENTER {
                            this.context_action(ContextAction::Submit, cx);
                        } else {
                            let edited = this.context.prompt().and_then(|(_, text)| match text {
                                Some(text) => edited_query(text, &event.keystroke),
                                None => typed_query(&event.keystroke),
                            });
                            if let Some(edited) = edited {
                                this.context.set_prompt_text(edited);
                                cx.notify();
                            }
                        }
                    }))
                    .into_any_element(),
            )
        });
        Some(context_menu(
            &ContextMenuView {
                items: &items,
                confirming: self.context.confirming(),
                position: self.context_position,
            },
            field,
            &self.context_handler(cx),
        ))
    }

    fn context_handler(&self, cx: &mut Context<Self>) -> ContextHandler {
        let entity = cx.entity();
        Rc::new(move |action: ContextAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.context_action(action, cx))
        })
    }
}
