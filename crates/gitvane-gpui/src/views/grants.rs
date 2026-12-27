use std::path::{Path, PathBuf};

use gpui::{AsyncApp, Context, Entity, WeakEntity};
use shared_errors::Error;

use crate::copy;
use crate::jobs::{
    BackgroundJobs, JobTracking, is_endpoint_unsupported, spawn_tracked_with, track,
};
use crate::messages::{MessageCentre, MessageKey, MessageKind, MessageSeverity, toast_dropped_pin};
use crate::model::RepositorySettingsModel;
use crate::picker::{directory_options, picked_paths};
use crate::runtime::RepositoryRuntime;

const GRANTS_MESSAGE_GROUP: &str = "repository-grants";

pub(super) type GrantServices = (RepositoryRuntime, Entity<BackgroundJobs>, Entity<MessageCentre>);

pub(super) trait GrantHost: Sized + 'static {
    fn grant_model(&mut self) -> &mut RepositorySettingsModel;
    fn grant_services(&self) -> Option<GrantServices>;
    fn open_folders(&self) -> Vec<PathBuf>;
}

pub(super) fn load_grants<V: GrantHost>(view: &mut V, cx: &mut Context<V>) {
    let Some((runtime, jobs, messages)) = view.grant_services() else {
        return;
    };
    let reading = runtime.repository_grants();
    let open = view.open_folders();
    spawn_tracked_with(
        jobs,
        messages.clone(),
        Some(copy::JOB_LOADING_GRANTS),
        JobTracking::finished(),
        reading,
        cx,
        move |view: &mut V, outcome, cx| {
            match outcome.and_then(|grants| view.grant_model().set_grants(grants)) {
                Ok(()) => {
                    locate_grants(view.grant_model(), &open, &runtime, &messages, cx);
                    report_notes(view.grant_model(), &messages, cx)
                }
                Err(error) if is_endpoint_unsupported(&error) => {
                    view.grant_model().mark_unavailable()
                }
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push_error(copy::GRANTS_LOAD_FAILED, &error, cx)
                }),
            }
            cx.notify();
        },
    );
}

pub(super) fn revoke_grant<V: GrantHost>(view: &mut V, identity: String, cx: &mut Context<V>) {
    let Some((runtime, jobs, messages)) = view.grant_services() else {
        return;
    };
    let revoking = runtime.revoke_repository_grant(identity);
    spawn_tracked_with(
        jobs,
        messages.clone(),
        Some(copy::JOB_REVOKING_GRANT),
        JobTracking::finished(),
        revoking,
        cx,
        move |view: &mut V, outcome, cx| {
            match outcome {
                Ok(_) => load_grants(view, cx),
                Err(error) => messages.update(cx, |messages, cx| {
                    messages.push_error(copy::GRANT_REVOKE_FAILED, &error, cx)
                }),
            }
            cx.notify();
        },
    );
}

pub(super) fn authorize_grant<V: GrantHost>(view: &mut V, cx: &mut Context<V>) {
    let Some((runtime, jobs, messages)) = view.grant_services() else {
        return;
    };
    view.grant_model().set_authorizing(true);
    let picked = cx.prompt_for_paths(directory_options(copy::REPO_SETTINGS_AUTHORIZE_PROMPT));
    cx.spawn(async move |this: WeakEntity<V>, cx: &mut AsyncApp| {
        let chosen = picked_paths(picked, &messages, cx).await.into_iter().next();
        let outcome = match chosen {
            Some(path) => {
                let granting = runtime.authorize_repository(path);
                let outcome =
                    track(&jobs, &messages, copy::JOB_AUTHORIZING_GRANT, granting, cx).await;
                runtime.refresh_recents();
                if let Ok((_, dropped)) = &outcome {
                    toast_dropped_pin(dropped.clone(), &messages, cx);
                }
                Some(outcome)
            }
            None => None,
        };
        if let Some(view) = this.upgrade() {
            view.update(cx, |view, cx| {
                view.grant_model().set_authorizing(false);
                match outcome {
                    Some(Ok(_)) => load_grants(view, cx),
                    Some(Err(error)) => messages.update(cx, |messages, cx| {
                        messages.push_error(copy::GRANT_AUTHORIZE_FAILED, &error, cx)
                    }),
                    None => {}
                }
                cx.notify();
            });
        }
    })
    .detach();
}

fn locate_grants<V: 'static>(
    model: &mut RepositorySettingsModel,
    open: &[PathBuf],
    runtime: &RepositoryRuntime,
    messages: &Entity<MessageCentre>,
    cx: &mut Context<V>,
) {
    let mut failed = Vec::new();
    model.locate(open, |path| match runtime.common_directory(Path::new(path)) {
        Ok(common) => Some(common),
        Err(Error::RepositoryNotInSession { .. }) => None,
        Err(error) => {
            failed.push(error);
            None
        }
    });
    for error in failed {
        messages
            .update(cx, |messages, cx| messages.push_error(copy::GRANTS_LOAD_FAILED, &error, cx));
    }
}

fn report_notes<V: 'static>(
    model: &mut RepositorySettingsModel,
    messages: &Entity<MessageCentre>,
    cx: &mut Context<V>,
) {
    if let Some(count) = model.take_unreadable_report() {
        messages.update(cx, |messages, cx| {
            messages.push_severity(
                MessageSeverity::Warning,
                copy::grants_unreadable(count),
                None,
                None,
                cx,
            )
        });
    }
    if let Some(paths) = model.take_identity_change_report() {
        let key = MessageKey {
            group: GRANTS_MESSAGE_GROUP.to_owned(),
            kind: MessageKind::IdentityNotice,
            code: Some(paths.join(copy::DETAIL_SEPARATOR)),
        };
        messages.update(cx, |messages, cx| {
            messages.push_keyed_lines_in(
                key,
                MessageSeverity::Warning,
                None,
                copy::GRANTS_IDENTITY_CHANGED,
                &paths,
                cx,
            )
        });
    }
}
