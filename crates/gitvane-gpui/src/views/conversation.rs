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

pub fn spawn_review_stack<V: 'static>(
    runtime: Result<crate::runtime::RepositoryRuntime>,
    row: &crate::model::PullRequestRowView,
    jobs: Entity<BackgroundJobs>,
    messages: Entity<MessageCentre>,
    slot: impl Fn(&mut V) -> Option<&mut crate::model::ReviewStackNav> + 'static,
    cx: &mut Context<V>,
) {
    let target = crate::model::ReviewTarget::from_row(row);
    let loading = async move {
        let runtime = runtime?;
        let repository = runtime.review_repository_path(target.workspace_review()).await?;
        let listing = match repository {
            Some(repository) => Some(runtime.read_stack_listing(repository.path).await?),
            None => None,
        };
        let remote = runtime.review_stacks(target.workspace_review()).await?;
        Ok(crate::model::ReviewStackNav::from_sources(
            listing.as_ref().map(|listing| listing.stacks.as_slice()),
            &remote,
            &target,
            &crate::model::ReviewStackNav::Pending,
        ))
    };
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let outcome = track(&jobs, &messages, copy::JOB_LOADING_REVIEW_STACK, loading, cx).await;
        let Some(view) = this.upgrade() else { return };
        view.update(cx, |view, cx| {
            let Some(stack) = slot(view) else { return };
            match outcome {
                Ok(nav) => *stack = nav,
                Err(error) => {
                    *stack = crate::model::ReviewStackNav::Failed;
                    messages.update(cx, |messages, cx| {
                        messages.push_error(copy::REVIEW_STACK_LOAD_FAILED, &error, cx);
                    });
                }
            }
            cx.notify();
        });
    })
    .detach();
}
