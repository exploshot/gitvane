use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use crate::atoms::{
    BadgeTone, IconButtonKind, IconName, action_press, avatar, badge, icon, icon_button, meta_text,
    pressable, text_action,
};
use crate::copy;
use crate::element_ids::{
    ThreadControl, diff_thread_body_id, review_comment_body_id, thread_control_id,
};
use crate::model::{
    CommentPromptKind, CommentRef, MINIMIZE_CLASSIFIERS, REACTIONS, ReviewThread,
    ReviewThreadComment, ReviewThreadState, ThreadDisplay, ThreadSlot, initials,
};
use crate::molecules::icon_label;
use crate::organisms::{ThreadAction, ThreadIntent, comment_body};
use crate::theme::{self, ThemeStyle};
use gpui_base::h_flex;
use shared_types::provider::ProviderReaction;

pub struct ThreadFace<'a> {
    pub side_pane: bool,
    pub id: usize,
    pub thread: &'a ReviewThread,
    pub display: &'a ThreadDisplay,
    pub on_intent: Option<&'a ThreadAction>,
}

pub fn intent_button(
    content: Div,
    id: SharedString,
    intent: ThreadIntent,
    on_intent: Option<&ThreadAction>,
) -> AnyElement {
    match on_intent {
        Some(action) => pressable(content, id, action_press(action, intent)).into_any_element(),
        None => content.into_any_element(),
    }
}

pub fn row() -> Div {
    h_flex().h(px(theme::ROW_H_DENSE_PX)).items_center().gap_2().px_2()
}

fn state_tone(state: ReviewThreadState) -> BadgeTone {
    match state {
        ReviewThreadState::Resolved => BadgeTone::Success,
        ReviewThreadState::Outdated => BadgeTone::Warning,
        ReviewThreadState::Unresolved | ReviewThreadState::Conversation => BadgeTone::Neutral,
    }
}

pub fn thread_header(thread: &ReviewThread) -> Div {
    let palette = theme::palette();
    let slot = thread.anchor.as_ref().map(|anchor| anchor.slot);
    let range = match slot {
        Some(ThreadSlot::Line { first, line, .. }) if first < line => {
            Some(copy::diff_thread_range(first, line))
        }
        _ => None,
    };
    let file_level = matches!(slot, Some(ThreadSlot::File)).then_some(copy::DIFF_THREAD_FILE_LEVEL);
    let replies = thread
        .comments
        .len()
        .checked_sub(1)
        .filter(|count| *count > 0)
        .map(copy::diff_thread_replies);
    let author = thread.comments.first().map(|comment| comment.author.clone());
    row()
        .overflow_hidden()
        .child(icon(IconName::MessageSquare, palette.text_muted))
        .child(meta_text(thread.location.clone()).min_w_0().truncate())
        .children(file_level.map(meta_text))
        .children(range.map(meta_text))
        .children(author.map(meta_text))
        .child(badge(copy::thread_state_title(thread.state), state_tone(thread.state)))
        .children(replies.map(meta_text))
        .children(
            (thread.outdated && thread.state != ReviewThreadState::Outdated)
                .then(|| badge(copy::REVIEW_THREADS_OUTDATED, BadgeTone::Warning)),
        )
}

impl ThreadFace<'_> {
    fn control(
        &self,
        comment: usize,
        name: ThreadControl,
        label: &str,
        intent: ThreadIntent,
    ) -> AnyElement {
        match self.on_intent {
            Some(action) => text_action(
                thread_control_id(self.side_pane, self.id, comment, name),
                label.to_owned(),
                action_press(action, intent),
            )
            .into_any_element(),
            None => meta_text(label.to_owned()).into_any_element(),
        }
    }

    fn icon_control(
        &self,
        comment: usize,
        name: ThreadControl,
        glyph: IconName,
        label: &'static str,
        intent: ThreadIntent,
    ) -> AnyElement {
        icon_button(
            thread_control_id(self.side_pane, self.id, comment, name),
            glyph,
            label,
            IconButtonKind::Compact,
            self.on_intent.and_then(|action| action_press(action, intent)),
        )
        .into_any_element()
    }

    fn reference(&self, comment: usize) -> CommentRef {
        CommentRef { thread: self.id, comment }
    }

    fn body_id(&self, comment: usize) -> SharedString {
        if self.side_pane {
            review_comment_body_id(self.id, comment)
        } else {
            diff_thread_body_id(self.id, comment)
        }
    }

    fn collapsed(&self, index: usize, comment: &ReviewThreadComment) -> AnyElement {
        let label = comment.minimized.as_ref().map(copy::minimized_reason_label);
        let line = row()
            .child(meta_text(comment.author.clone()))
            .children(label.map(|label| badge(label, BadgeTone::Warning)))
            .child(meta_text(copy::THREAD_SHOW_COMMENT));
        intent_button(
            line,
            thread_control_id(self.side_pane, self.id, index, ThreadControl::Expand),
            ThreadIntent::Expand(self.reference(index)),
            self.on_intent,
        )
    }

    fn header(&self, comment: &ReviewThreadComment) -> Div {
        let association = comment
            .association
            .and_then(copy::author_association_label)
            .map(|label| badge(label, BadgeTone::Neutral));
        row()
            .child(
                avatar(initials(&comment.author), theme::ISSUE_AVATAR_PX)
                    .image(comment.picture.clone()),
            )
            .child(meta_text(comment.author.clone()))
            .children(association)
            .children(comment.edited.then(|| badge(copy::THREAD_EDITED, BadgeTone::Neutral)))
            .child(meta_text(comment.created_at.clone()))
    }

    fn reaction_chip(
        &self,
        index: usize,
        slot: usize,
        comment: &ReviewThreadComment,
        reaction: ProviderReaction,
        picking: bool,
    ) -> Option<AnyElement> {
        let group = comment.reactions.iter().find(|group| group.content == reaction);
        let count = group.map_or(0, |group| group.count);
        let reacted = group.is_some_and(|group| group.viewer_reacted);
        if count == 0 && !picking {
            return None;
        }
        let interactive = comment.can_react() && self.on_intent.is_some();
        let chip = reaction_chip(copy::reaction_chip(reaction, count), reacted);
        let intent = ThreadIntent::React(self.reference(index), reaction);
        Some(intent_button(
            chip,
            thread_control_id(self.side_pane, self.id, index, ThreadControl::React(slot)),
            intent,
            self.on_intent.filter(|_| interactive),
        ))
    }

    fn reactions(&self, index: usize, comment: &ReviewThreadComment) -> Div {
        let picking = self.display.prompt_for(index) == Some(CommentPromptKind::React);
        let trailing = if !comment.can_react() {
            None
        } else if picking {
            Some(self.control(index, ThreadControl::Cancel, copy::CANCEL, ThreadIntent::Dismiss))
        } else {
            Some(self.icon_control(
                index,
                ThreadControl::AddReaction,
                IconName::Plus,
                copy::THREAD_ADD_REACTION,
                ThreadIntent::Ask(self.reference(index), CommentPromptKind::React),
            ))
        };
        row()
            .when(picking, |row| {
                row.h(px(theme::INLINE_THREAD_MINIMIZE_PROMPT_HEIGHT_PX)).flex_wrap()
            })
            .overflow_hidden()
            .children(REACTIONS.iter().enumerate().filter_map(|(slot, reaction)| {
                self.reaction_chip(index, slot, comment, *reaction, picking)
            }))
            .children(trailing)
    }

    fn actions(&self, index: usize, comment: &ReviewThreadComment) -> AnyElement {
        let at = self.reference(index);
        row()
            .min_w_0()
            .id(format!("thread-actions-{}-{}-{index}", self.side_pane, self.id))
            .overflow_x_scroll()
            .children(comment.can_edit().then(|| {
                self.icon_control(
                    index,
                    ThreadControl::Edit,
                    IconName::Pencil,
                    copy::THREAD_EDIT,
                    ThreadIntent::Edit(at),
                )
            }))
            .children(self.thread.suggestion_range(comment).map(|_| {
                self.control(
                    index,
                    ThreadControl::Apply,
                    copy::THREAD_APPLY_SUGGESTION,
                    ThreadIntent::ApplySuggestion(at),
                )
            }))
            .children(comment.can_minimize().then(|| {
                self.control(
                    index,
                    ThreadControl::Minimize,
                    copy::THREAD_MINIMIZE,
                    ThreadIntent::Ask(at, CommentPromptKind::Minimize),
                )
            }))
            .children(comment.can_delete().then(|| {
                self.icon_control(
                    index,
                    ThreadControl::Delete,
                    IconName::Trash,
                    copy::THREAD_DELETE,
                    ThreadIntent::Ask(at, CommentPromptKind::Delete),
                )
            }))
            .children(comment.can_dismiss().then(|| {
                self.control(
                    index,
                    ThreadControl::DismissReview,
                    copy::THREAD_DISMISS_REVIEW,
                    ThreadIntent::DismissReview(at),
                )
            }))
            .children(comment.is_minimized().then(|| {
                self.control(
                    index,
                    ThreadControl::Hide,
                    copy::THREAD_HIDE_COMMENT,
                    ThreadIntent::Expand(at),
                )
            }))
            .children(comment.can_bridge().then(|| {
                div()
                    .w(px(theme::ROW_H_DENSE_PX))
                    .h(px(theme::ROW_H_DENSE_PX))
                    .flex_shrink_0()
                    .children(
                        comment
                            .node_id
                            .as_ref()
                            .and_then(|id| self.display.agent_threads.get(id))
                            .and_then(|bridge| bridge.receiving_run)
                            .map(|_| {
                                self.icon_control(
                                    index,
                                    ThreadControl::OpenAgentThread,
                                    IconName::MessageSquare,
                                    copy::REVIEW_OPEN_AGENT_THREAD,
                                    ThreadIntent::OpenAgentThread(at),
                                )
                            }),
                    )
            }))
            .children(comment.can_bridge().then(|| {
                self.icon_control(
                    index,
                    ThreadControl::SendToAgent,
                    IconName::Bot,
                    copy::THREAD_SEND_TO_AGENT,
                    ThreadIntent::SendToAgent(at),
                )
            }))
            .into_any_element()
    }

    fn prompt(&self, index: usize, kind: CommentPromptKind) -> Option<Div> {
        let at = self.reference(index);
        let cancel =
            self.control(index, ThreadControl::Cancel, copy::CANCEL, ThreadIntent::Dismiss);
        match kind {
            CommentPromptKind::React => None,
            CommentPromptKind::Delete => Some(
                row()
                    .child(meta_text(copy::THREAD_DELETE_ASK))
                    .child(self.control(
                        index,
                        ThreadControl::Confirm,
                        copy::THREAD_DELETE,
                        ThreadIntent::Delete(at),
                    ))
                    .child(cancel),
            ),
            CommentPromptKind::Minimize => Some(
                row()
                    .h(px(theme::INLINE_THREAD_MINIMIZE_PROMPT_HEIGHT_PX))
                    .flex_wrap()
                    .overflow_hidden()
                    .child(meta_text(copy::THREAD_MINIMIZE_ASK))
                    .children(MINIMIZE_CLASSIFIERS.iter().enumerate().map(|(slot, classifier)| {
                        self.control(
                            index,
                            ThreadControl::Classifier(slot),
                            copy::minimize_classifier_title(*classifier),
                            ThreadIntent::Minimize(at, *classifier),
                        )
                    }))
                    .child(cancel),
            ),
        }
    }

    fn comment(&self, index: usize, comment: &ReviewThreadComment) -> Div {
        if comment.is_minimized() && !self.display.expanded.contains(&index) {
            return div().child(self.collapsed(index, comment));
        }
        let prompt = self.display.prompt_for(index);
        let controls = comment.shows_actions().then(|| {
            match prompt.and_then(|kind| self.prompt(index, kind)) {
                Some(prompt) => prompt.into_any_element(),
                None => self.actions(index, comment),
            }
        });
        div()
            .child(self.header(comment))
            .child(
                div()
                    .px_2()
                    .pl(px(theme::INLINE_THREAD_INDENT_PX))
                    .child(comment_body(self.body_id(index), &comment.segments)),
            )
            .children(comment.shows_reactions().then(|| self.reactions(index, comment)))
            .children(controls)
    }

    fn thread_actions(&self) -> Option<Div> {
        let thread = self.thread;
        (thread.replyable() || thread.resolvable()).then(|| {
            let resolve_label = match thread.state {
                ReviewThreadState::Resolved => copy::THREAD_UNRESOLVE,
                _ => copy::THREAD_RESOLVE,
            };
            row()
                .children(thread.replyable().then(|| {
                    intent_button(
                        icon_label(
                            icon(IconName::MessageSquare, theme::palette().accent),
                            copy::THREAD_REPLY,
                        )
                        .type_primary()
                        .text_color(rgb(theme::palette().accent)),
                        thread_control_id(self.side_pane, self.id, 0, ThreadControl::Reply),
                        ThreadIntent::Reply(self.id),
                        self.on_intent,
                    )
                }))
                .children(thread.resolvable().then(|| {
                    self.control(
                        0,
                        ThreadControl::Resolve,
                        resolve_label,
                        ThreadIntent::Resolve(self.id),
                    )
                }))
        })
    }

    pub fn comments(&self) -> Vec<Div> {
        self.thread
            .comments
            .iter()
            .enumerate()
            .map(|(index, comment)| self.comment(index, comment))
            .chain(self.thread_actions())
            .collect()
    }
}

fn reaction_chip(label: String, highlighted: bool) -> Div {
    let palette = theme::palette();
    div()
        .px_1()
        .text_color(rgb(if highlighted { palette.accent } else { palette.text_secondary }))
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .type_secondary()
        .border_color(rgb(if highlighted { palette.accent } else { palette.border }))
        .when(highlighted, |chip| chip.bg(palette.accent_bg.rgba()))
        .child(label)
}
