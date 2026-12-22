use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Result;

use crate::copy;
use crate::jobs::{BackgroundJobs, track};
use crate::messages::{MessageCentre, MessageKey, MessageKind, failure_detail};
use crate::model::ConversationComment;
use crate::runtime::ConversationReads;

pub fn spawn_conversation<V: 'static>(
    reads: Result<ConversationReads>,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    slot: impl Fn(&mut V) -> Option<&mut Option<Vec<ConversationComment>>> + 'static,
    cx: &mut Context<V>,
) {
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let deliver = |outcome: Result<Vec<ConversationComment>>, live: bool, cx: &mut AsyncApp| {
            let Some(view) = this.upgrade() else { return };
            view.update(cx, |view, cx| {
                let Some(shown) = slot(view) else { return };
                match outcome {
                    Ok(comments) if live || (shown.is_none() && !comments.is_empty()) => {
                        *shown = Some(comments);
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(error) => messages.update(cx, |messages, cx| {
                        let key = MessageKey::bare(
                            copy::PR_CONVERSATION_GROUP,
                            MessageKind::PullRequestNotice,
                        );
                        let detail = Some(failure_detail(&error));
                        messages.push_keyed(key, copy::REPO_PR_CONVERSATION_FAILED, detail, cx)
                    }),
                }
            });
        };
        let ConversationReads { stored, live } = match reads {
            Ok(reads) => reads,
            Err(error) => return deliver(Err(error), true, cx),
        };
        deliver(stored.await, false, cx);
        let label = copy::JOB_LOADING_REPO_PR_CONVERSATION;
        deliver(track(&jobs, &messages, label, live, cx).await, true, cx);
    })
    .detach();
}
