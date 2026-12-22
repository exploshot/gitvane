use gpui::{Context, Entity, SvgRenderer};
use shared_errors::Result;
use shared_types::UassetSummaryRead;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{DiffEffect, DiffModel, LoadedImage, PictureId};
use crate::runtime::RuntimeFuture;

const IMAGE_MESSAGE_GROUP: &str = "image-load:";
const UASSET_MESSAGE_GROUP: &str = "uasset-load:";

pub(super) struct BlobLoadCopy {
    pub label: &'static str,
    pub message_group: &'static str,
    pub failure: &'static str,
}

pub(super) fn load_diff_blob<V: 'static, T: 'static, K: Clone + 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    copy: BlobLoadCopy,
    loads: Vec<(K, RuntimeFuture<T>)>,
    identify: impl Fn(&K) -> String + Copy + 'static,
    apply: impl Fn(&mut DiffModel, u64, &K, Result<T>, SvgRenderer) -> DiffEffect + Copy + 'static,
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
                let renderer = cx.svg_renderer();
                let effect = apply(diff(view), generation, &key, outcome, renderer);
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

pub(super) fn load_diff_images<V: 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    generation: u64,
    loads: Vec<(PictureId, RuntimeFuture<LoadedImage>)>,
    diff: impl Fn(&mut V) -> &mut DiffModel + Copy + 'static,
    cx: &mut Context<V>,
) {
    load_diff_blob(
        jobs,
        messages,
        BlobLoadCopy {
            label: copy::JOB_LOADING_IMAGE,
            message_group: IMAGE_MESSAGE_GROUP,
            failure: copy::IMAGE_LOAD_FAILED,
        },
        loads,
        |picture: &PictureId| picture.oid.clone(),
        |diff, generation, picture, outcome, _renderer| {
            diff.apply_image(generation, picture, outcome)
        },
        (generation, diff),
        cx,
    );
}

pub(super) fn load_diff_uassets<V: 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    generation: u64,
    loads: Vec<(String, RuntimeFuture<UassetSummaryRead>)>,
    diff: impl Fn(&mut V) -> &mut DiffModel + Copy + 'static,
    cx: &mut Context<V>,
) {
    load_diff_blob(
        jobs,
        messages,
        BlobLoadCopy {
            label: copy::JOB_LOADING_UASSET,
            message_group: UASSET_MESSAGE_GROUP,
            failure: copy::UASSET_LOAD_FAILED,
        },
        loads,
        |oid: &String| oid.clone(),
        |diff, generation, oid, outcome, renderer| {
            diff.apply_uasset(generation, oid, outcome, renderer)
        },
        (generation, diff),
        cx,
    );
}
