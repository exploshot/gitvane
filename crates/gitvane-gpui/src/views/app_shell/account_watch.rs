use std::{future::pending, time::Instant};

use gpui::Context;

use workspace_runtime::gitvane_account::WatchHint;

use crate::messages::MessageSeverity;
use crate::model::account_watch::{RefreshDispatch, dispatch, next_deadline};
use crate::{copy, managed::ManagedBackend, theme};

use super::AppShell;

impl AppShell {
    pub(super) fn watch_token_expiry(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(theme::UPDATE_CHECK_FIRST_DELAY).await;
            while let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| shell.check_token_expiry(cx));
                drop(shell);
                cx.background_executor().timer(theme::UPDATE_CHECK_WAKE_INTERVAL).await;
            }
        })
        .detach();
    }

    pub(super) fn check_token_expiry(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = &self.backend else {
            return;
        };
        let reading = backend.token_expiry_warnings(self.token_expiry_checked.clone());
        cx.spawn(async move |this, cx| {
            let outcome = reading.await;
            let Some(shell) = this.upgrade() else { return };
            shell.update(cx, |shell, cx| {
                let read = match outcome {
                    Ok(read) => read,
                    Err(error) => return shell.report(copy::TOKEN_EXPIRY_UNREAD, error, cx),
                };
                for (key, warning) in read {
                    let first = shell.token_expiry_checked.insert(key);
                    let Some(warning) = warning.filter(|_| first) else { continue };
                    shell.messages.update(cx, |messages, cx| {
                        messages.push_severity(
                            MessageSeverity::Warning,
                            format!("{}: {}", warning.login, warning.summary),
                            Some(copy::token_expiry_step(&warning.day)),
                            None,
                            cx,
                        );
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn watch_account_hints(&mut self, backend: &ManagedBackend, cx: &mut Context<Self>) {
        if self.account_watch.is_some() {
            return;
        }
        let starting = backend.gitvane_watch();
        let task = cx.spawn(async move |this, cx| {
            let outcome: shared_errors::Result<()> = async {
                let (runtime, mut hints) = starting.await?;
                let started = Instant::now();
                let mut window = RefreshDispatch::default();
                loop {
                    let bg = cx.background_executor().clone();
                    let timer = async {
                        match next_deadline(&window) {
                            Some(until) => bg.timer(until.saturating_sub(started.elapsed())).await,
                            None => pending().await,
                        }
                    };
                    let hint = tokio::select! {
                        hint = hints.recv() => Some(hint?),
                        () = timer => None,
                    };
                    let Some(shell) = this.upgrade() else { return Ok(()) };
                    let reloads_spaces =
                        matches!(&hint, Some(WatchHint::Spaces | WatchHint::RefreshEverything));
                    let open = shell.update(cx, |shell, cx| {
                        if reloads_spaces && let Some(spaces) = shell.spaces.clone() {
                            spaces.update(cx, |spaces, cx| spaces.reload(cx));
                        }
                        let views = shell.open_repository_views();
                        views
                            .into_iter()
                            .filter_map(|view| {
                                let repository = view.read(cx).watch_repository()?.clone();
                                Some((view, repository))
                            })
                            .collect::<Vec<_>>()
                    });
                    let repos = open.iter().map(|(_, repository)| repository.clone()).collect();
                    let (targets, ids) = runtime.watch_repositories(hint, repos).await?;
                    shell.update(cx, |_, cx| {
                        let states = ids
                            .iter()
                            .map(|(index, id)| {
                                let (view, repo) = &open[*index];
                                (id.clone(), view.read(cx).watch_sync_busy(repo))
                            })
                            .collect::<Vec<_>>();
                        for index in
                            dispatch(&mut window, targets.as_deref(), &states, started.elapsed())
                        {
                            open[ids[index].0]
                                .0
                                .update(cx, |view, cx| view.start_quiet_pull_request_sync(cx));
                        }
                    });
                }
            }
            .await;
            if let Some(shell) = this.upgrade() {
                shell.update(cx, |shell, cx| {
                    shell.account_watch = None;
                    if let Err(error) = outcome {
                        tracing::warn!(%error);
                        shell.report(copy::ACCOUNT_GITVANE_WATCH_FAILED, error, cx);
                    }
                });
            }
        });
        self.account_watch = Some(task);
    }
}
