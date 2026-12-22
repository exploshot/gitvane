use std::future::pending;
use std::time::Instant;

use gpui::{AsyncApp, Context, WeakEntity};

use crate::managed::ManagedBackend;
use crate::model::account_watch::RefreshWindows;
use shared_types::provider::ProviderRepository;

use super::AppShell;

impl AppShell {
    fn watch_account_hints(&mut self, backend: &ManagedBackend, cx: &mut Context<Self>) {
        if self.account_watch.is_some() {
            return;
        }
        let Some(runtime) = self.repository_runtime.clone() else { return };
        let starting = backend.gitvane_watch();
        self.account_watch = Some(cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let mut hints = match starting.await {
                Ok(hints) => hints,
                Err(error) => {
                    runtime.report_watch_failure(error);
                    return;
                }
            };
            let mut windows = RefreshWindows::default();
            loop {
                let executor = cx.background_executor().clone();
                let deadline = windows.next_deadline();
                let timer = async move {
                    match deadline {
                        Some(deadline) => executor.timer(deadline.saturating_duration_since(Instant::now())).await,
                        None => pending().await,
                    }
                };
                let targets = tokio::select! {
                    hint = hints.recv() => {
                        let hint = match hint {
                            Ok(hint) => hint,
                            Err(error) => {
                                runtime.report_watch_failure(error);
                                return;
                            }
                        };
                        let Some(shell) = this.upgrade() else { return };
                        let open = shell.update(cx, |shell, cx| shell.watch_open_repository(cx));
                        match runtime.watch_repositories(hint, open).await {
                            Ok(repositories) => {
                                let now = Instant::now();
                                repositories.into_iter().filter(|repository| windows.hint(repository.clone(), now)).collect()
                            }
                            Err(error) => {
                                runtime.report_watch_failure(error);
                                continue;
                            }
                        }
                    }
                    () = timer => windows.due(Instant::now()),
                };
                for target in targets {
                    let Some(shell) = this.upgrade() else { return };
                    let open = shell.update(cx, |shell, cx| shell.watch_open_repository(cx));
                    match runtime.refresh_watch_repository(target.clone(), open).await {
                        Ok(Some(open)) => {
                            let settled = shell.update(cx, |shell, cx| {
                                let Some(view) = shell.shown_repository_view().cloned() else { return true };
                                view.update(cx, |view, cx| view.sync_pull_requests_from_hint(&open, cx))
                            });
                            if !settled {
                                windows.defer(target, Instant::now());
                            }
                        }
                        Ok(None) => {}
                        Err(error) => runtime.report_watch_failure(error),
                    }
                }
            }
        }));
    }

    fn watch_open_repository(&self, cx: &gpui::App) -> Option<ProviderRepository> {
        self.shown_repository_view()?.read(cx).watch_repository().cloned()
    }
}
