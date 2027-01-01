use super::*;

impl RepositoryRuntime {
    pub fn review_pane_widths(&self) -> RuntimeFuture<Option<store::SavedPaneWidths>> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::get_review_panes(&store) })
    }

    pub fn save_review_pane_widths(&self, widths: store::SavedPaneWidths) -> RuntimeFuture<()> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::put_review_panes(&store, &widths) })
    }

    pub fn terminal_panel_height(&self) -> RuntimeFuture<Option<f32>> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::get_terminal_panel_height(&store) })
    }

    pub fn save_terminal_panel_height(&self, height: f32) -> RuntimeFuture<()> {
        let store = self.session.store();
        run_on(&self.handle, async move { store::put_terminal_panel_height(&store, height) })
    }

    pub fn commit_draft(&self, path: PathBuf) -> RuntimeFuture<Option<store::CommitDraft>> {
        self.on_session(move |session| async move {
            let (store, worktree) = (session.store(), path_text(&path)?.to_owned());
            run_blocking(PANE_LAYOUT_OPERATION, move || store::get_commit_draft(&store, &worktree))
                .await
        })
    }

    pub fn save_commit_draft(
        &self,
        path: PathBuf,
        draft: Option<store::CommitDraft>,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let (store, worktree) = (session.store(), path_text(&path)?.to_owned());
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::put_commit_draft(&store, &worktree, draft.as_ref())
            })
            .await
        })
    }

    pub fn forget_committed_draft(&self, path: PathBuf) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let (store, worktree) = (session.store(), path_text(&path)?.to_owned());
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::forget_committed_draft(&store, &worktree)
            })
            .await
        })
    }

    pub fn save_commit_draft_now(
        &self,
        path: &Path,
        draft: Option<&store::CommitDraft>,
    ) -> Result<()> {
        store::put_commit_draft(&self.session.store(), path_text(path)?, draft)
    }

    pub fn conflict_choices(&self, path: PathBuf) -> RuntimeFuture<Option<String>> {
        self.on_session(move |session| async move {
            let (store, worktree) = (session.store(), path_text(&path)?.to_owned());
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::get_conflict_choices(&store, &worktree)
            })
            .await
        })
    }

    pub fn keep_conflict_choices(
        &self,
        path: PathBuf,
        kept: Option<String>,
        mut previous: Option<tokio::sync::watch::Receiver<()>>,
    ) -> (RuntimeFuture<()>, tokio::sync::watch::Receiver<()>) {
        let (done, finished) = tokio::sync::watch::channel(());
        let writing = self.on_session(move |session| async move {
            let _done = done;
            while let Some(last) = &mut previous
                && last.changed().await.is_ok()
            {}
            let (store, worktree) = (session.store(), path_text(&path)?.to_owned());
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::put_conflict_choices(&store, &worktree, kept)
            })
            .await
        });
        (writing, finished)
    }

    pub fn pane_layout(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<shared_types::RepositoryPaneLayout>> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(state.map(|state| state.layout))
        })
    }

    pub fn branch_integration_settings(
        &self,
    ) -> RuntimeFuture<shared_types::BranchIntegrationSettings> {
        self.on_session(move |session| async move {
            let store = session.store();
            let settings = run_blocking(BRANCH_INTEGRATION_SETTINGS_OPERATION, move || {
                workspace_runtime::operational_settings::app_settings(&store)
            })
            .await?;
            Ok(settings.branch_integration)
        })
    }

    pub fn worktree_settings(&self) -> RuntimeFuture<shared_types::WorktreeSettings> {
        self.on_session(move |session| async move {
            let store = session.store();
            let settings = run_blocking(WORKTREE_SETTINGS_OPERATION, move || {
                workspace_runtime::operational_settings::app_settings(&store)
            })
            .await?;
            Ok(settings.worktrees)
        })
    }

    pub fn graph_view(&self, path: PathBuf) -> RuntimeFuture<SavedGraphView> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(SavedGraphView {
                pinned_ref: state.as_ref().and_then(|state| state.pinned_ref.clone()),
                open_summary: state.as_ref().and_then(|state| state.open_summary.clone()),
                seed_filter: state.and_then(|state| state.graph_seed_filter),
            })
        })
    }

    pub fn set_open_summary(
        &self,
        path: PathBuf,
        summary: shared_types::RepositoryOpenSummary,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            shared_types::WorktreeViewPatch::open_summary(worktree_path, &summary)
        })
    }

    pub fn explorer_sections(
        &self,
        path: PathBuf,
    ) -> RuntimeFuture<Option<std::collections::BTreeMap<String, bool>>> {
        self.on_session(move |session| async move {
            let store = session.store();
            let state =
                run_blocking(PANE_LAYOUT_OPERATION, move || saved_view_state(&store, &path))
                    .await?;
            Ok(state.map(|state| state.explorer_sections))
        })
    }

    pub fn set_explorer_sections(
        &self,
        path: PathBuf,
        edits: std::collections::BTreeMap<String, Option<bool>>,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            let sections = edits
                .into_iter()
                .map(|(key, expanded)| (key, serde_json::Value::from(expanded)))
                .collect::<serde_json::Map<_, _>>();
            Ok(shared_types::WorktreeViewPatch {
                worktree_path,
                changes: std::collections::BTreeMap::from([(
                    EXPLORER_SECTIONS_PATCH_FIELD.to_owned(),
                    serde_json::Value::Object(sections),
                )]),
            })
        })
    }

    pub fn set_pinned_ref(&self, path: PathBuf, pinned_ref: Option<String>) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            Ok(shared_types::WorktreeViewPatch::pinned_ref(worktree_path, pinned_ref))
        })
    }

    pub fn set_graph_seed_filter(
        &self,
        path: PathBuf,
        filter: Option<GraphSeedFilter>,
    ) -> RuntimeFuture<()> {
        self.patch_view(path, move |worktree_path| {
            shared_types::WorktreeViewPatch::graph_seed_filter(worktree_path, filter.as_ref())
        })
    }

    fn patch_view(
        &self,
        path: PathBuf,
        build: impl FnOnce(String) -> Result<shared_types::WorktreeViewPatch> + Send + 'static,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let patch = build(path_text(&path)?.to_owned())?;
            let store = session.store();
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::patch_worktree_view_state(&store, &patch)
            })
            .await
        })
    }

    pub fn set_pane_layout(
        &self,
        path: PathBuf,
        layout: shared_types::RepositoryPaneLayout,
    ) -> RuntimeFuture<()> {
        self.on_session(move |session| async move {
            let worktree_path = path_text(&path)?.to_owned();
            let store = session.store();
            let patch = shared_types::WorktreeViewPatch::pane_layout(worktree_path, &layout)?;
            run_blocking(PANE_LAYOUT_OPERATION, move || {
                store::patch_worktree_view_state(&store, &patch)
            })
            .await
        })
    }

    pub fn command_options(&self, path: PathBuf) -> ReadFuture<RepositoryCommandOptions> {
        self.on_session_started(move |session| async move {
            local_path(&path)?;
            session.command_options(path).await
        })
    }

    pub fn set_command_options(
        &self,
        path: PathBuf,
        options: RepositoryCommandOptions,
    ) -> RuntimeFuture<RepositoryCommandOptions> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.set_command_options(path, options).await
        })
    }

    pub fn repository_settings(&self, path: PathBuf) -> RuntimeFuture<RepositorySettings> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.repository_settings(path).await
        })
    }

    pub fn set_repository_setting(
        &self,
        path: PathBuf,
        operation: RepositorySettingsOperation,
    ) -> RuntimeFuture<RepositorySettings> {
        self.on_session(move |session| async move {
            local_path(&path)?;
            session.execute_repository_settings(path, operation).await
        })
    }

    pub fn repository_grants(&self) -> RuntimeFuture<RepositoryGrantList> {
        self.on_session(move |session| async move { session.repository_grants().await })
    }

    pub fn authorize_repository(&self, path: PathBuf) -> OpenFuture {
        self.on_session(move |session| async move { session.open_recorded(path).await })
    }

    pub fn refresh_recents(&self) {
        spawn_refresh(&self.handle, self.session.service().clone());
    }

    pub fn revoke_repository_grant(&self, identity: String) -> RuntimeFuture<bool> {
        self.on_session(
            move |session| async move { session.revoke_repository_grant(identity).await },
        )
    }

    pub fn provider_accounts(&self) -> RuntimeFuture<ProviderAccounts> {
        self.on_session(move |session| async move { session.provider_accounts().await })
    }
}
