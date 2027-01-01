use super::*;
use crate::copy;
use std::sync::atomic::AtomicBool;
use workspace_runtime::preview_routes::PreviewFileRoutes;
use workspace_runtime::preview_setup::{PreviewSetup, PreviewSetupChange};

impl RepositoryRuntime {
    pub fn with_preview(mut self, store: Arc<store::SqlStore>, directory: PathBuf) -> Self {
        self.preview = Some(Arc::new(PreviewHost::new(store, directory)));
        self
    }

    pub(crate) fn preview_host(&self) -> Result<Arc<PreviewHost>> {
        self.preview.clone().ok_or_else(|| Error::Validation {
            reason: copy::PREVIEW_SERVICE_UNAVAILABLE.to_owned(),
        })
    }

    fn preview_operation<T, Fut>(
        &self,
        operation: impl FnOnce(Arc<PreviewService>, Arc<DashboardSession>) -> Fut + Send + 'static,
    ) -> RuntimeFuture<T>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T>> + Send + 'static,
    {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(&self.handle, async move { operation(host?.service(&dashboard)?, dashboard).await })
    }

    fn review_operation<Fut>(
        &self,
        path: PathBuf,
        operation: impl FnOnce(Arc<PreviewService>, Arc<DashboardSession>, PathBuf) -> Fut
        + Send
        + 'static,
    ) -> RuntimeFuture<PreviewReview>
    where
        Fut: Future<Output = Result<PreviewReview>> + Send + 'static,
    {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let host = host?;
            let service = host.service(&dashboard)?;
            let review = operation(Arc::clone(&service), dashboard, path.clone()).await?;
            Ok(preview_host::with_images(&service, host.directory(), &path, review).await)
        })
    }

    pub fn preview_fetch_images(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        shown: PreviewImagesState,
    ) -> RuntimeFuture<PreviewImagesFetched> {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(&self.handle, async move {
            let host = host?;
            let service = host.service(&dashboard)?;
            let directory = host.directory().to_path_buf();
            let scheduler = dashboard.scheduler();
            preview_host::fetch_images(service, scheduler, directory, path, identity, shown).await
        })
    }

    pub fn preview_preflight(
        &self,
    ) -> RuntimeFuture<Vec<shared_types::preview::PreviewUnavailable>> {
        let host = self.preview_host();
        let dashboard = Arc::clone(&self.session);
        run_on(
            &self.handle,
            async move { preview_host::preflight(host?.service(&dashboard)?).await },
        )
    }

    pub fn preview_guest_install(&self) -> RuntimeFuture<()> {
        let host = self.preview_host();
        run_on(&self.handle, async move { host?.install_guest().await })
    }

    pub fn preview_open(
        &self,
        path: PathBuf,
        target: PreviewTarget,
    ) -> RuntimeFuture<PreviewReview> {
        self.review_operation(path, move |service, dashboard, path| {
            let PreviewTarget { pull_request_id, revision } = target;
            preview_host::open(service, dashboard, path, pull_request_id, revision)
        })
    }

    pub fn preview_approve(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        digest: String,
        approval: PreviewApproval,
    ) -> RuntimeFuture<PreviewReview> {
        self.review_operation(path, move |service, dashboard, path| {
            preview_host::approve(service, dashboard, path, identity, digest, approval)
        })
    }

    pub fn preview_configuration_has_comments(&self, path: PathBuf) -> RuntimeFuture<bool> {
        self.preview_operation(move |service, _| {
            preview_host::configuration_has_comments(service, path)
        })
    }

    pub fn preview_setup(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<PreviewSetup> {
        self.preview_operation(move |service, _| preview_host::setup(service, path, identity))
    }

    pub fn preview_save_setup(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        change: PreviewSetupChange,
    ) -> RuntimeFuture<PreviewSetup> {
        self.preview_operation(move |service, _| {
            preview_host::save_setup(service, path, identity, change)
        })
    }

    pub fn preview_edit(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        edit: PreviewConfigurationEdit,
    ) -> RuntimeFuture<PreviewReview> {
        self.review_operation(path, move |service, dashboard, path| {
            preview_host::edit(service, dashboard, path, identity, edit)
        })
    }

    pub fn preview_copy_configuration(
        &self,
        path: PathBuf,
        source: PreviewIdentity,
        target: PreviewIdentity,
    ) -> RuntimeFuture<PreviewReview> {
        self.review_operation(path, move |service, dashboard, path| {
            preview_host::copy_configuration(service, dashboard, path, source, target)
        })
    }

    pub fn preview_use_checkout(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<PreviewReview> {
        self.review_operation(path, move |service, dashboard, path| {
            preview_host::use_checkout(service, dashboard, path, identity)
        })
    }

    pub fn preview_kept_place(&self, identity: PreviewIdentity) -> RuntimeFuture<Option<String>> {
        self.preview_operation(move |service, _| preview_host::kept_place(service, identity))
    }

    pub fn preview_keep_place(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        route: String,
    ) -> RuntimeFuture<()> {
        self.preview_operation(move |service, _| {
            preview_host::keep_place(service, path, identity, route)
        })
    }

    pub fn preview_file_routes(
        &self,
        path: PathBuf,
        revision: String,
        source_prefix: String,
        file: String,
        cancel: Arc<AtomicBool>,
    ) -> RuntimeFuture<PreviewFileRoutes> {
        self.preview_operation(move |service, _| {
            preview_host::file_routes(service, path, revision, source_prefix, file, cancel)
        })
    }

    pub fn preview_export(
        &self,
        path: PathBuf,
        proposal: PreviewProposal,
    ) -> RuntimeFuture<PreviewExportOutcome> {
        self.preview_operation(move |service, _| preview_host::export(service, path, proposal))
    }

    pub fn preview_start(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<workspace_runtime::preview::PreviewLaunch> {
        self.preview_operation(move |service, _| preview_host::start(service, path, identity))
    }

    pub fn preview_start_pair(
        &self,
        path: PathBuf,
        identities: [PreviewIdentity; 2],
    ) -> RuntimeFuture<PreviewPairStart> {
        self.preview_operation(move |service, _| {
            preview_host::start_pair(service, path, identities)
        })
    }

    pub fn preview_close(&self, identity: PreviewIdentity, generation: u64) -> RuntimeFuture<()> {
        self.preview_operation(move |service, _| preview_host::close(service, identity, generation))
    }

    pub fn preview_page_address(
        &self,
        identity: PreviewIdentity,
        generation: u64,
    ) -> RuntimeFuture<Option<(String, String)>> {
        self.preview_operation(move |service, _| {
            preview_host::page_address(service, identity, generation)
        })
    }

    pub fn preview_report(
        &self,
        source_prefix: String,
        message: String,
        changed: Vec<String>,
    ) -> RuntimeFuture<PreviewAdapterSnapshot> {
        run_on(&self.handle, preview_host::report(source_prefix, message, changed))
    }

    pub fn preview_publish(
        &self,
        session: (PreviewIdentity, u64),
        snapshot: PreviewAdapterSnapshot,
        changed: Vec<String>,
    ) -> RuntimeFuture<bool> {
        self.preview_operation(move |service, _| {
            preview_host::publish(service, session, snapshot, changed)
        })
    }

    pub fn preview_stop(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
        generation: u64,
    ) -> RuntimeFuture<PreviewSessionOutcome> {
        self.preview_operation(move |service, _| {
            preview_host::stop(service, path, identity, generation)
        })
    }

    pub fn preview_session(
        &self,
        path: PathBuf,
        identity: PreviewIdentity,
    ) -> RuntimeFuture<PreviewSessionOutcome> {
        self.preview_operation(move |service, _| preview_host::session(service, path, identity))
    }
}
