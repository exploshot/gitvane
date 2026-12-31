use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::{App, AsyncApp, Context, Entity, WeakEntity};
use shared_errors::{Error, Result};
use shared_types::{LfsDownloadRequest, LfsPreviewUse};

use crate::copy;
use crate::jobs::{
    BackgroundJobs, JobCanceller, JobTracking, is_cancelled, spawn_tracked_with, track_lfs_download,
};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{
    ContextIntent, DiffEffect, DiffModel, LfsDownloadTarget, LoadedImage, PictureId, SoundPreview,
    UassetPreview,
};
use crate::organisms::LfsConsent;
use crate::runtime::{RepositoryRuntime, RuntimeFuture};

const IMAGE_MESSAGE_GROUP: &str = "image-load:";
const UASSET_MESSAGE_GROUP: &str = "uasset-load:";
const TABLE_MESSAGE_GROUP: &str = "table-load:";
const SOUND_MESSAGE_GROUP: &str = "sound-load:";

struct BlobLoadCopy {
    label: &'static str,
    message_group: &'static str,
    failure: &'static str,
}

fn load_diff_blob<V: 'static, T: 'static, K: Clone + 'static>(
    (jobs, messages): (&Entity<BackgroundJobs>, &Entity<MessageCentre>),
    copy: BlobLoadCopy,
    loads: Vec<(K, RuntimeFuture<T>)>,
    identify: impl Fn(&K) -> String + Copy + 'static,
    apply: impl Fn(&mut DiffModel, u64, &K, Result<T>) -> DiffEffect + Copy + 'static,
    target: (u64, impl Fn(&mut V) -> &mut DiffModel + Copy + 'static),
    cx: &mut Context<V>,
) {
    let BlobLoadCopy { label, message_group, failure: failure_copy } = copy;
    let (generation, diff) = target;
    for (key, loading) in loads {
        let failures = messages.clone();
        spawn_tracked_with(
            jobs.clone(),
            messages.clone(),
            Some(label),
            JobTracking::finished(),
            loading,
            cx,
            move |view, outcome, cx| {
                let effect = apply(diff(view), generation, &key, outcome);
                if let DiffEffect::Failed(detail) = effect {
                    let message_key = MessageKey::bare(
                        format!("{message_group}{}", identify(&key)),
                        MessageKind::ImageLoadFailed,
                    );
                    failures.update(cx, |messages, cx| {
                        messages.push_keyed(message_key, failure_copy, Some(detail), cx)
                    });
                }
            },
        );
    }
}

pub(super) trait DiffMediaHost: Sized + 'static {
    type Slot: Copy + 'static;

    fn media_diff(&self, slot: Self::Slot) -> &DiffModel;
    fn media_diff_mut(&mut self, slot: Self::Slot) -> &mut DiffModel;
    fn media_path(&self, slot: Self::Slot) -> Option<PathBuf>;
    fn media_services(
        &self,
    ) -> (&RepositoryRuntime, &Entity<BackgroundJobs>, &Entity<MessageCentre>);
    fn lfs_consent_slot(&mut self) -> &mut Option<LfsConsent>;
    fn lfs_text_found(&mut self, slot: Self::Slot, cx: &mut Context<Self>);

    fn load_images(
        &mut self,
        path: PathBuf,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) {
        let pictures = self.media_diff(slot).pending_images();
        self.load_pictures(path, pictures, generation, slot, cx);
    }

    fn load_pictures(
        &mut self,
        path: PathBuf,
        pictures: Vec<PictureId>,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) {
        let renderer = cx.svg_renderer();
        let wanted = self.media_diff(slot).wanted();
        let (runtime, jobs, messages) = self.media_services();
        let loads: Vec<(PictureId, RuntimeFuture<LoadedImage>)> = pictures
            .into_iter()
            .map(|picture| {
                let (path, renderer) = (path.clone(), renderer.clone());
                let loading = runtime.image_blob(path, picture.clone(), wanted.clone(), renderer);
                (picture, loading)
            })
            .collect();
        load_diff_blob(
            (jobs, messages),
            BlobLoadCopy {
                label: copy::JOB_LOADING_IMAGE,
                message_group: IMAGE_MESSAGE_GROUP,
                failure: copy::IMAGE_LOAD_FAILED,
            },
            loads,
            |picture: &PictureId| picture.oid.clone(),
            |diff, generation, picture, outcome| diff.apply_image(generation, picture, outcome),
            (generation, move |view: &mut Self| view.media_diff_mut(slot)),
            cx,
        );
    }

    fn load_uassets(
        &mut self,
        path: PathBuf,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) {
        let blobs = self.media_diff(slot).pending_uassets();
        self.load_uasset_blobs(path, blobs, generation, slot, cx);
    }

    fn load_sounds(
        &mut self,
        path: PathBuf,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) {
        let blobs = self.media_diff(slot).pending_sounds();
        self.load_sound_blobs(path, blobs, generation, slot, cx);
    }

    fn load_sound_blobs<I>(
        &mut self,
        path: PathBuf,
        blobs: I,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) where
        I: IntoIterator<Item = (String, shared_types::DiffBlob)>,
    {
        let renderer = cx.svg_renderer();
        let wanted = self.media_diff(slot).wanted();
        let (runtime, jobs, messages) = self.media_services();
        let loads: Vec<(String, RuntimeFuture<(SoundPreview, Option<Error>)>)> = blobs
            .into_iter()
            .map(|(key, source)| {
                let (path, wanted, renderer) = (path.clone(), wanted.clone(), renderer.clone());
                (key, runtime.sound_blob(path, source, wanted, renderer))
            })
            .collect();
        load_diff_blob(
            (jobs, messages),
            BlobLoadCopy {
                label: copy::JOB_LOADING_SOUND,
                message_group: SOUND_MESSAGE_GROUP,
                failure: copy::SOUND_LOAD_FAILED,
            },
            loads,
            String::clone,
            |diff, generation, key, outcome| diff.apply_sound(generation, key, outcome),
            (generation, move |view: &mut Self| view.media_diff_mut(slot)),
            cx,
        );
    }

    fn load_table(
        &mut self,
        file: usize,
        intent: ContextIntent,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) {
        let diff = self.media_diff(slot);
        let request = diff.table_request(file);
        let generation = diff.generation();
        let (ContextIntent::ShowTable(true), Some(request), Some(path)) =
            (intent, request, self.media_path(slot))
        else {
            return;
        };
        let (runtime, jobs, messages) = self.media_services();
        let key = request.path.clone();
        let loading = runtime.diff_table(path, request);
        load_diff_blob(
            (jobs, messages),
            BlobLoadCopy {
                label: copy::JOB_LOADING_TABLE,
                message_group: TABLE_MESSAGE_GROUP,
                failure: copy::TABLE_LOAD_FAILED,
            },
            vec![(key, loading)],
            String::clone,
            |diff, generation, path, sheet| diff.apply_table(generation, path, sheet),
            (generation, move |view: &mut Self| view.media_diff_mut(slot)),
            cx,
        );
    }

    fn load_uasset_blobs<I>(
        &mut self,
        path: PathBuf,
        blobs: I,
        generation: u64,
        slot: Self::Slot,
        cx: &mut Context<Self>,
    ) where
        I: IntoIterator<Item = (String, shared_types::DiffBlob)>,
    {
        let renderer = cx.svg_renderer();
        let wanted = self.media_diff(slot).wanted();
        let (runtime, jobs, messages) = self.media_services();
        let loads: Vec<(String, RuntimeFuture<(UassetPreview, Option<Error>)>)> = blobs
            .into_iter()
            .map(|(key, source)| {
                let (path, wanted, renderer) = (path.clone(), wanted.clone(), renderer.clone());
                (key, runtime.uasset_summary(path, source, wanted, renderer))
            })
            .collect();
        load_diff_blob(
            (jobs, messages),
            BlobLoadCopy {
                label: copy::JOB_LOADING_UASSET,
                message_group: UASSET_MESSAGE_GROUP,
                failure: copy::UASSET_LOAD_FAILED,
            },
            loads,
            |oid: &String| oid.clone(),
            |diff, generation, oid, outcome| diff.apply_uasset(generation, oid, outcome),
            (generation, move |view: &mut Self| view.media_diff_mut(slot)),
            cx,
        );
    }

    fn apply_lfs_download(
        &mut self,
        slot: Self::Slot,
        oid: &str,
        preview: LfsPreviewUse,
        size: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let generation = self.media_diff(slot).generation();
        match preview {
            LfsPreviewUse::Image => {
                let pictures: Vec<PictureId> = self
                    .media_diff(slot)
                    .pending_images()
                    .into_iter()
                    .filter(|picture| picture.oid == oid)
                    .collect();
                for picture in &pictures {
                    self.media_diff_mut(slot).reset_image(picture);
                }
                self.load_pictures(path, pictures, generation, slot, cx);
            }
            LfsPreviewUse::Uasset => {
                let found = self
                    .media_diff(slot)
                    .pending_uassets()
                    .into_iter()
                    .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
                let Some((key, source)) = found else {
                    return;
                };
                self.media_diff_mut(slot).reset_uasset(&key);
                self.load_uasset_blobs(path, [(key, source)], generation, slot, cx);
            }
            LfsPreviewUse::Sound => {
                let found = self
                    .media_diff(slot)
                    .pending_sounds()
                    .into_iter()
                    .find(|(_, blob)| blob.oid.as_deref() == Some(oid));
                let Some((key, source)) = found else {
                    return;
                };
                self.media_diff_mut(slot).reset_sound(&key);
                self.load_sound_blobs(path, [(key, source)], generation, slot, cx);
            }
            LfsPreviewUse::Text => {
                if self.media_diff_mut(slot).mark_lfs_found(oid, size) {
                    self.lfs_text_found(slot, cx);
                }
            }
        }
    }

    fn start_lfs_download(
        &mut self,
        slot: Self::Slot,
        target: LfsDownloadTarget,
        cx: &mut Context<Self>,
    ) {
        let request = LfsDownloadRequest {
            blob_oid: target.oid.clone(),
            remote_name: None,
            preview: Some(target.preview),
            allow_server: None,
            allow_storage: None,
            instead_of: None,
        };
        self.start_lfs_download_request(slot, target, request, cx);
    }

    fn start_lfs_download_request(
        &mut self,
        slot: Self::Slot,
        target: LfsDownloadTarget,
        request: LfsDownloadRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.media_path(slot) else {
            return;
        };
        if self.media_diff(slot).is_downloading_lfs(&target.oid) {
            return;
        }
        self.media_diff_mut(slot).set_downloading_lfs(target.oid.clone(), true);
        cx.notify();
        let cancelled = Arc::new(AtomicBool::new(false));
        let canceller: JobCanceller = {
            let cancelled = Arc::clone(&cancelled);
            Rc::new(move |_id: u64, _cx: &mut App| cancelled.store(true, Ordering::SeqCst))
        };
        let bytes = Arc::new(AtomicU64::new(0));
        let (runtime, jobs, messages) = self.media_services();
        let loading = runtime.download_lfs_object(
            path.clone(),
            request.clone(),
            cancelled,
            Arc::clone(&bytes),
        );
        let (jobs, messages) = (jobs.clone(), messages.clone());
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
                if !view.media_diff(slot).is_downloading_lfs(&oid) {
                    return;
                }
                view.media_diff_mut(slot).set_downloading_lfs(oid.clone(), false);
                match outcome {
                    Ok(result) => {
                        view.apply_lfs_download(slot, &oid, preview, result.size, path, cx)
                    }
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        let weak = cx.weak_entity();
                        let retry_target = target.clone();
                        let retry_path = path.clone();
                        let on_decide =
                            Rc::new(move |request: Option<LfsDownloadRequest>, cx: &mut App| {
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |view, cx| {
                                        *view.lfs_consent_slot() = None;
                                        if let Some(request) = request
                                            && view.media_path(slot).as_ref() == Some(&retry_path)
                                        {
                                            view.start_lfs_download_request(
                                                slot,
                                                retry_target.clone(),
                                                request,
                                                cx,
                                            );
                                        }
                                        cx.notify();
                                    });
                                }
                            });
                        let Some(detail) = LfsConsent::show_or_explain(
                            view.lfs_consent_slot(),
                            &error,
                            (&path, &request),
                            on_decide,
                            cx,
                        ) else {
                            cx.notify();
                            return;
                        };
                        let key = MessageKey::bare(
                            format!("lfs-download:{oid}"),
                            MessageKind::LfsDownloadFailed,
                        );
                        messages.update(cx, |messages, cx| {
                            messages.push_keyed(key, copy::LFS_DOWNLOAD_FAILED, Some(detail), cx)
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
