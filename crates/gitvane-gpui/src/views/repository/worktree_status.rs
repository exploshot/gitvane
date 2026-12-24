use super::*;

impl RepositoryView {
    pub(super) fn expect_head_move(&mut self, previous: Option<String>, cx: &mut Context<Self>) {
        let moved = previous.filter(|previous| {
            self.working.head_sha() != Some(previous.as_str())
                && self.graph_selected.as_deref() == Some(previous.as_str())
        });
        self.head_follow = moved.or(self.head_follow.take());
        self.follow_head(cx);
    }

    pub(super) fn follow_head(&mut self, cx: &mut Context<Self>) {
        let Some(previous) = self.head_follow.take() else {
            return;
        };
        let Some(head) = self.working.head_sha().map(str::to_owned) else {
            return;
        };
        if self.graph_selected.as_deref() != Some(previous.as_str()) {
            return;
        }
        match self.graph.detail(&head).map(|(node, _)| node.parents.clone()) {
            Some(parents) if self.graph.detail(&previous).is_some() => {
                let shown = self.selected_anchor();
                if self.select_commit(&head, parents, SelectionGesture::Replace, cx)
                    && let Some(anchor) = shown
                {
                    self.shift_to_anchor(&ScrollAnchor { sha: head, row: anchor.row });
                }
            }
            Some(_) => {}
            None => self.head_follow = Some(previous),
        }
    }

    pub(super) fn graph_worktrees(&self) -> Vec<WorktreeRowView> {
        let listing = match &self.state {
            RepositoryState::Ready(data) => match &data.worktrees {
                Listing::Listed(worktrees) => worktrees.as_slice(),
                _ => &[],
            },
            _ => &[],
        };
        worktree_rows(&self.path, self.working.change_counts(), listing, &self.worktree_counts)
    }

    pub(super) fn sync_graph_worktrees(&mut self) {
        let anchor = self.held_anchor();
        self.graph.set_wip(self.graph_worktrees());
        if let Some(anchor) = anchor {
            self.shift_to_anchor(&anchor);
        }
        if let Some(anchor) = &mut self.scroll_anchor
            && let Some(row) = self.graph.display_index(&anchor.sha)
        {
            anchor.row = row;
        }
    }

    fn report_unavailable_worktrees(&mut self, rows: &[WorktreeRowView], cx: &mut Context<Self>) {
        let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for row in rows {
            if let WorktreeReadout::Unavailable(Some(reason)) = row.readout {
                groups.entry(worktree_unavailable_line(reason)).or_default().push(row.path.clone());
            }
        }
        let scope = self.path.display().to_string();
        let repository = self.repository_label.clone();
        self.messages.update(cx, |messages, cx| {
            messages.report_worktrees_unavailable(&scope, repository, &groups, cx);
        });
    }

    pub(super) fn load_worktree_counts(&mut self, worktrees: &[Worktree], cx: &mut Context<Self>) {
        let targets = worktree_status_targets(&self.path, worktrees);
        self.worktree_counts.retain(|path, _| targets.contains(path));
        let departed = self.worktree_health.retarget(&targets);
        self.dismiss_worktree_messages(&departed, cx);
        let rows = worktree_rows(&self.path, None, worktrees, &self.worktree_counts);
        self.report_unavailable_worktrees(&rows, cx);
        let pending = targets
            .into_iter()
            .filter(|path| self.worktree_health.begin_read(path))
            .collect::<Vec<_>>();
        self.worktree_queue.extend(pending);
        self.pump_worktree_reads(cx);
    }

    fn listed_worktrees(&self) -> Option<&Vec<Worktree>> {
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        data.worktrees.listed().filter(|worktrees| worktrees.len() > 1)
    }

    pub(super) fn refresh_worktree_overlap_hints(&mut self) {
        let Some(worktrees) = self.listed_worktrees() else {
            self.worktree_overlaps.clear();
            return;
        };
        let mut touched = self.worktree_uncommitted.clone();
        for (path, touch) in &self.worktree_committed {
            touched.entry(path.clone()).or_default().extend(touch.files.iter().cloned());
        }
        self.worktree_overlaps = worktree_overlap_hints(&touched, worktrees);
    }

    pub(super) fn load_worktree_overlaps(&mut self, cx: &mut Context<Self>) {
        let Some(worktrees) = self.listed_worktrees().cloned() else {
            self.worktree_overlaps.clear();
            return;
        };
        let current = self.path.display().to_string();
        let targets = worktree_status_targets(&self.path, &worktrees);
        self.worktree_uncommitted.retain(|path, _| *path == current || targets.contains(path));
        self.worktree_committed.retain(|path, _| targets.contains(path));
        self.refresh_worktree_overlap_hints();
        if is_remote_path(&self.path) || self.coalesced(LoadKind::WorktreeOverlap) {
            return;
        }
        let Some(main_head) =
            current_worktree(&self.path, &worktrees).and_then(|tree| tree.head_oid.clone())
        else {
            return;
        };
        let candidates: Vec<(String, String)> = worktrees
            .iter()
            .filter_map(|tree| tree.head_oid.clone().map(|head| (tree.path.clone(), head)))
            .collect();
        let remembered = self.worktree_committed.clone();
        let loading = self.runtime.worktree_committed_touches(
            self.path.clone(),
            main_head,
            candidates,
            remembered,
        );
        self.spawn_single_flight(
            LoadKind::WorktreeOverlap,
            copy::JOB_CHECKING_WORKTREE_OVERLAPS,
            loading,
            cx,
            |view, outcome, cx| view.apply_worktree_committed(outcome, cx),
        );
    }

    fn apply_worktree_committed(
        &mut self,
        outcome: Result<BTreeMap<String, WorktreeCommittedTouch>>,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(touches) => {
                self.worktree_committed = touches;
                self.refresh_worktree_overlap_hints();
            }
            Err(error) if is_cancelled(&error) => return,
            Err(error) => tracing::debug!(%error, "worktree committed overlap check unavailable"),
        }
        cx.notify();
    }

    pub(super) fn forget_worktree_reads(&mut self, cx: &mut Context<Self>) {
        self.worktree_queue.clear();
        let mut departed = self.worktree_health.reset();
        departed.push(self.path.display().to_string());
        self.dismiss_worktree_messages(&departed, cx);
    }

    pub fn retire_worktree_messages(&mut self, cx: &mut Context<Self>) {
        self.cancel_all_flights(cx);
        self.forget_worktree_reads(cx);
        let shown = [self.shown_path().display().to_string()];
        self.dismiss_worktree_messages(&shown, cx);
        self.report_unavailable_worktrees(&[], cx);
    }

    pub(super) fn dismiss_worktree_messages(&mut self, paths: &[String], cx: &mut Context<Self>) {
        self.messages.update(cx, |messages, cx| {
            for path in paths {
                messages.dismiss_worktree_status(path, cx);
            }
        });
    }

    pub(super) fn pump_worktree_reads(&mut self, cx: &mut Context<Self>) {
        if self.coalesced(LoadKind::WorktreeStatus) {
            return;
        }
        let mut batch = Vec::new();
        while batch.len() < WORKTREE_STATUS_BATCH_PATHS {
            let Some(path) = self.worktree_queue.pop_front() else {
                break;
            };
            if !self.worktree_health.is_target(&path) {
                self.worktree_health.finish_read(&path);
            } else if !batch.contains(&path) {
                batch.push(path);
            }
        }
        if batch.is_empty() {
            return;
        }
        let loading = self.runtime.worktree_states(self.path.clone(), batch.clone());
        self.spawn_single_flight(
            LoadKind::WorktreeStatus,
            copy::JOB_LOADING_WORKTREE_STATUS,
            loading,
            cx,
            move |view, outcome, cx| view.apply_worktree_states(batch, outcome, cx),
        );
    }

    fn apply_worktree_states(
        &mut self,
        batch: Vec<String>,
        outcome: Result<Vec<WorktreeStateRead>>,
        cx: &mut Context<Self>,
    ) {
        batch.iter().for_each(|path| self.worktree_health.finish_read(path));
        self.pump_worktree_reads(cx);
        let paired = outcome.and_then(|reads| {
            if reads.len() == batch.len() {
                Ok(batch.iter().cloned().zip(reads).collect::<Vec<_>>())
            } else {
                Err(Error::Validation { reason: copy::WORKTREE_STATE_MISMATCH.to_owned() })
            }
        });
        let outcomes = match paired {
            Ok(reads) => reads
                .into_iter()
                .map(|(path, read)| (path, WorktreeFailure::of_read(read)))
                .collect(),
            Err(error) if is_superseded(&error) && !is_scheduler_shutdown(&error) => {
                let requeued =
                    batch.into_iter().filter(|path| self.worktree_health.is_target(path)).collect();
                self.retry_worktree_statuses(requeued, cx);
                return;
            }
            Err(error) if is_cancelled(&error) => return,
            Err(error) => {
                let failure = WorktreeFailure::classify(&error);
                batch.into_iter().map(|path| (path, Err(failure.clone()))).collect()
            }
        };
        self.apply_worktree_outcomes(outcomes, cx);
    }

    fn apply_worktree_outcomes(
        &mut self,
        outcomes: Vec<(String, std::result::Result<RepositoryStatus, WorktreeFailure>)>,
        cx: &mut Context<Self>,
    ) {
        let (mut failed, mut reported) = (Vec::new(), Vec::new());
        for (path, outcome) in outcomes {
            if !self.worktree_health.is_target(&path) {
                continue;
            }
            let failure = match outcome {
                Ok(status) => {
                    let readout = WorktreeReadout::Counts(ChangeCounts::of_status(&status));
                    self.worktree_counts.insert(path.clone(), readout);
                    self.worktree_uncommitted.insert(path.clone(), touched_paths(&status));
                    self.worktree_health.recovered(&path);
                    self.dismiss_worktree_messages(std::slice::from_ref(&path), cx);
                    continue;
                }
                Err(failure) => failure,
            };
            self.worktree_uncommitted.remove(&path);
            let retryable = failure != WorktreeFailure::EndpointUnsupported;
            let reason = failure.unavailable_reason();
            if let Some(reason) = reason.filter(|_| self.inspects(Path::new(&path))) {
                self.inspected_working.mark_unavailable(reason);
            }
            let readout = WorktreeReadout::Unavailable(reason.map(WorktreeUnavailableReason::from));
            self.worktree_counts.insert(path.clone(), readout);
            if reason.is_none() && !reported.contains(&failure) {
                let repository = self.repository_label.clone();
                self.messages.update(cx, |messages, cx| {
                    messages.report_worktree_status(repository, &path, &failure, cx)
                });
                reported.push(failure);
            }
            if retryable {
                failed.push(path);
            }
        }
        self.refresh_worktree_overlap_hints();
        let rows = self.graph_worktrees();
        self.report_unavailable_worktrees(&rows, cx);
        self.sync_graph_worktrees();
        self.retry_worktree_statuses(failed, cx);
        cx.notify();
    }

    fn retry_worktree_statuses(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        for (delay, tickets) in self.worktree_health.failed_all(paths) {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                if let Some(view) = this.upgrade() {
                    view.update(cx, |view, cx| view.retry_worktrees_due(tickets, cx));
                }
            })
            .detach();
        }
    }

    fn retry_worktrees_due(&mut self, tickets: Vec<(String, u64)>, cx: &mut Context<Self>) {
        let due = tickets
            .into_iter()
            .filter(|(path, token)| {
                self.worktree_health.retry_due(path, *token)
                    && self.worktree_health.begin_read(path)
            })
            .map(|(path, _)| path)
            .collect::<Vec<_>>();
        self.worktree_queue.extend(due);
        self.pump_worktree_reads(cx);
    }

    pub(super) fn reread_worktrees<'a>(
        &mut self,
        paths: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        for path in paths {
            if self.worktree_health.is_target(path)
                && !self.worktree_queue.iter().any(|queued| queued == path)
            {
                self.worktree_health.begin_read(path);
                self.worktree_queue.push_back(path.to_owned());
            }
        }
        self.pump_worktree_reads(cx);
    }
}

fn touched_paths(status: &RepositoryStatus) -> BTreeSet<String> {
    status
        .entries
        .iter()
        .flat_map(|entry| std::iter::once(entry.path.clone()).chain(entry.orig_path.clone()))
        .collect()
}
