use super::*;

impl ReviewView {
    pub(super) fn load_local_diff(&mut self, cx: &mut Context<Self>) {
        let linked = self.linked.as_ref().map(|linked| linked.path.clone());
        let Some((base, head, file, previous)) = self.model.local_diff_request() else {
            if let Some(path) = linked {
                self.load_sources(path, cx);
            }
            return;
        };
        let Some(path) = linked else {
            if self.repository_unlinked() && !self.model.shows_drawing_text() {
                let line = copy::REVIEW_IMAGE_UNLINKED.to_owned();
                self.notice_once(REVIEW_IMAGE_UNLINKED_GROUP, line, cx);
            }
            return;
        };
        let generation = self.model.diff().generation();
        let loading = self.runtime.review_file_diff(path.clone(), base, head, file, previous);
        self.spawn_tracked(copy::JOB_LOADING_REVIEW_DIFF, loading, cx, move |view, outcome, cx| {
            match view.model.apply_local_diff(generation, outcome) {
                Ok(DiffEffect::Applied) => {
                    view.apply_pending_jump();
                    let renderer = cx.svg_renderer();
                    let wanted = view.model.diff().wanted();
                    let loads = view
                        .model
                        .diff()
                        .pending_images()
                        .into_iter()
                        .map(|image| {
                            let (path, renderer) = (path.clone(), renderer.clone());
                            let wanted = wanted.clone();
                            let loading =
                                view.runtime.image_blob(path, image.clone(), wanted, renderer);
                            (image, loading)
                        })
                        .collect();
                    load_diff_images(
                        &view.jobs,
                        &view.messages,
                        generation,
                        loads,
                        |view: &mut Self| view.model.diff_mut(),
                        cx,
                    );
                    let uasset_loads = view
                        .model
                        .diff()
                        .pending_uassets()
                        .into_iter()
                        .map(|(key, source)| {
                            (key, view.runtime.uasset_summary(path.clone(), source))
                        })
                        .collect();
                    load_diff_uassets(
                        &view.jobs,
                        &view.messages,
                        generation,
                        uasset_loads,
                        |view: &mut Self| view.model.diff_mut(),
                        cx,
                    );
                    view.load_sources(path, cx);
                }
                Ok(DiffEffect::Failed(detail)) => view.messages.update(cx, |messages, cx| {
                    messages.push(copy::REVIEW_DIFF_FAILED, Some(detail), cx)
                }),
                Ok(_) => {}
                Err(error) => {
                    view.apply_pending_jump();
                    view.report(copy::REVIEW_DIFF_FAILED, &error, cx)
                }
            }
        });
    }

    fn reload_lfs_image(
        &mut self,
        oid: &str,
        generation: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let renderer = cx.svg_renderer();
        let wanted = self.model.diff().wanted();
        let matches: Vec<PictureId> = self
            .model
            .diff()
            .pending_images()
            .into_iter()
            .filter(|picture| picture.oid == oid)
            .collect();
        for picture in &matches {
            self.model.diff_mut().reset_image(picture);
        }
        let loads = matches
            .into_iter()
            .map(|picture| {
                let (path, renderer) = (path.clone(), renderer.clone());
                let loading =
                    self.runtime.image_blob(path, picture.clone(), wanted.clone(), renderer);
                (picture, loading)
            })
            .collect();
        load_diff_images(
            &self.jobs,
            &self.messages,
            generation,
            loads,
            |view: &mut Self| view.model.diff_mut(),
            cx,
        );
    }

    fn reload_lfs_uasset(
        &mut self,
        oid: &str,
        generation: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .model
            .diff()
            .pending_uassets()
            .into_iter()
            .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
        let Some((key, source)) = found else {
            return;
        };
        self.model.diff_mut().reset_uasset(&key);
        let loading = self.runtime.uasset_summary(path, source);
        load_diff_uassets(
            &self.jobs,
            &self.messages,
            generation,
            vec![(key, loading)],
            |view: &mut Self| view.model.diff_mut(),
            cx,
        );
    }

    fn apply_lfs_download(
        &mut self,
        oid: &str,
        preview: LfsPreviewUse,
        size: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let generation = self.model.diff().generation();
        match preview {
            LfsPreviewUse::Image => self.reload_lfs_image(oid, generation, path, cx),
            LfsPreviewUse::Uasset => self.reload_lfs_uasset(oid, generation, path, cx),
            LfsPreviewUse::Text => {
                if self.model.diff_mut().mark_lfs_found(oid, size) {
                    self.load_local_diff(cx);
                }
            }
        }
    }

    pub(super) fn start_lfs_download(&mut self, target: LfsDownloadTarget, cx: &mut Context<Self>) {
        let request = LfsDownloadRequest {
            blob_oid: target.oid.clone(),
            remote_name: None,
            preview: target.preview,
            allow_server: None,
            allow_storage: None,
        };
        self.start_lfs_download_request(target, request, cx);
    }

    fn start_lfs_download_request(
        &mut self,
        target: LfsDownloadTarget,
        request: LfsDownloadRequest,
        cx: &mut Context<Self>,
    ) {
        let generation = self.model.diff().generation();
        let Some(path) = self.linked.as_ref().map(|linked| linked.path.clone()) else {
            return;
        };
        if self.model.diff().is_downloading_lfs(&target.oid) {
            return;
        }
        self.model.diff_mut().set_downloading_lfs(target.oid.clone(), true);
        cx.notify();
        let cancelled = Arc::new(AtomicBool::new(false));
        let canceller: JobCanceller = {
            let cancelled = Arc::clone(&cancelled);
            Rc::new(move |_id: u64, _cx: &mut App| {
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst)
            })
        };
        let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let loading = self.runtime.download_lfs_object(
            path.clone(),
            request.clone(),
            cancelled,
            Arc::clone(&bytes),
        );
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        let oid = target.oid.clone();
        let preview = target.preview;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome =
                track_lfs_download(&jobs, &messages, canceller, loading, (bytes, target.bytes), cx)
                    .await;
            let Some(view) = this.upgrade() else {
                return;
            };
            view.update(cx, |view, cx| {
                if generation != view.model.diff().generation() {
                    cx.notify();
                    return;
                }
                view.model.diff_mut().set_downloading_lfs(oid.clone(), false);
                match outcome {
                    Ok(result) => view.apply_lfs_download(&oid, preview, result.size, path, cx),
                    Err(error) if crate::jobs::is_cancelled(&error) => {}
                    Err(error) => {
                        let weak = cx.weak_entity();
                        let retry_target = target.clone();
                        let retry_path = path.clone();
                        let on_decide =
                            Rc::new(move |request: Option<LfsDownloadRequest>, cx: &mut App| {
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |view, cx| {
                                        view.lfs_consent = None;
                                        if let Some(request) = request
                                            && generation == view.model.diff().generation()
                                            && view
                                                .linked
                                                .as_ref()
                                                .is_some_and(|linked| linked.path == retry_path)
                                        {
                                            view.start_lfs_download_request(
                                                retry_target.clone(),
                                                request,
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        view.lfs_consent =
                            crate::organisms::LfsConsent::new(&error, &request, on_decide, cx);
                        if view.lfs_consent.is_some() {
                            cx.notify();
                            return;
                        }
                        let key = MessageKey::bare(
                            format!("lfs-download:{oid}"),
                            MessageKind::LfsDownloadFailed,
                        );
                        view.messages.update(cx, |messages, cx| {
                            messages.push_keyed(
                                key,
                                copy::LFS_DOWNLOAD_FAILED,
                                Some(error.to_string()),
                                cx,
                            )
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_sources(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let requests = self.model.diff_mut().source_requests();
        if requests.is_empty() {
            return;
        }
        let loading = self.runtime.diff_sources(path, requests);
        let (jobs, messages) = (self.jobs.clone(), self.messages.clone());
        cx.spawn(async move |this, cx| {
            let label = copy::JOB_LOADING_HIGHLIGHTING;
            let outcome =
                track_routine(&jobs, &messages, label, loading, |_| JobOutcome::Finished, cx).await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    if let DiffEffect::Failed(detail) = view.model.diff_mut().apply_sources(outcome)
                    {
                        messages.update(cx, |messages, cx| {
                            messages.push(copy::HIGHLIGHT_SOURCE_FAILED, Some(detail), cx)
                        });
                    }
                    view.model.recolor_threads();
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
