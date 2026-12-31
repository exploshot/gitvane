macro_rules! offline_host {
    ($view:ty, report = $report:ident, changed = $changed:ident) => {
        impl $view {
            pub(crate) fn take_offline(
                &mut self,
                set: shared_errors::Result<$crate::pull_requests::OfflineSet>,
                cx: &mut gpui::Context<Self>,
            ) {
                let set = match set {
                    Ok(set) => set,
                    Err(error) => {
                        return self.$report($crate::copy::TAKE_OFFLINE_FAILED, &error, cx);
                    }
                };
                let work = self.runtime.take_offline(set);
                self.spawn_tracked(
                    ($crate::copy::JOB_TAKING_OFFLINE).as_str(),
                    work,
                    cx,
                    |view, outcome, cx| match outcome {
                        Ok(report) => {
                            for error in &report.failed {
                                view.$report($crate::copy::OFFLINE_PULL_REQUEST_FAILED, error, cx);
                            }
                            for error in &report.budget_failed {
                                view.$report(
                                    $crate::copy::OFFLINE_BUDGET_ENFORCEMENT_FAILED,
                                    error,
                                    cx,
                                );
                            }
                            for error in &report.mirror_failed {
                                view.$report($crate::copy::OFFLINE_THREAD_MIRROR_FAILED, error, cx);
                            }
                            for error in &report.fallback {
                                view.$report($crate::copy::OFFLINE_SYNC_FELL_BACK, error, cx);
                            }
                            view.$changed(cx);
                        }
                        Err(error) => view.$report($crate::copy::TAKE_OFFLINE_FAILED, &error, cx),
                    },
                );
            }

            pub(crate) fn release_offline(
                &mut self,
                set: shared_errors::Result<$crate::pull_requests::OfflineSet>,
                cx: &mut gpui::Context<Self>,
            ) {
                let set = match set {
                    Ok(set) => set,
                    Err(error) => {
                        return self.$report($crate::copy::RELEASE_OFFLINE_FAILED, &error, cx);
                    }
                };
                let work = self.runtime.release_offline(set);
                self.spawn_tracked(
                    ($crate::copy::JOB_RELEASING_OFFLINE).as_str(),
                    work,
                    cx,
                    |view, outcome, cx| match outcome {
                        Ok(release) => {
                            for error in &release.failed {
                                view.$report($crate::copy::RELEASE_OFFLINE_FAILED, error, cx);
                            }
                            view.$changed(cx);
                        }
                        Err(error) => {
                            view.$report($crate::copy::RELEASE_OFFLINE_FAILED, &error, cx)
                        }
                    },
                );
            }

            pub(crate) fn load_outbox(&mut self, cx: &mut gpui::Context<Self>) {
                let Some((key, true)) = self.selected_outbox() else {
                    self.outbox.clear();
                    return;
                };
                let generation = self.outbox.begin(key.clone());
                let work = self.runtime.outbox_entries(
                    key.connection_id,
                    key.repository_remote_id,
                    key.number,
                );
                self.spawn_tracked(None, work, cx, move |view, outcome, cx| {
                    if !view.outbox.admits(generation) {
                        return;
                    }
                    match outcome {
                        Ok(entries) => view.outbox.set(&entries),
                        Err(error) => view.$report($crate::copy::OUTBOX_LOAD_FAILED, &error, cx),
                    }
                });
            }

            fn outbox_intent(
                &mut self,
                intent: $crate::model::OutboxIntent,
                cx: &mut gpui::Context<Self>,
            ) {
                if let Some(operation) = self.outbox.apply(intent, cx) {
                    self.resolve_outbox(operation, cx);
                }
                cx.notify();
            }

            fn resolve_outbox(
                &mut self,
                operation: workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation,
                cx: &mut gpui::Context<Self>,
            ) {
                let Some((key, _)) = self.selected_outbox() else {
                    return;
                };
                if !self.outbox.holds(&key) {
                    return;
                }
                let work = self.runtime.resolve_outbox(
                    key.connection_id,
                    key.repository_remote_id,
                    operation,
                );
                self.spawn_tracked(
                    ($crate::copy::JOB_RESOLVING_OUTBOX).as_str(),
                    work,
                    cx,
                    |view, outcome, cx| {
                        if let Err(error) = outcome {
                            view.$report($crate::copy::OUTBOX_RESOLVE_FAILED, &error, cx);
                        }
                        view.$changed(cx);
                    },
                );
            }
        }
    };
}

pub(crate) use offline_host;
