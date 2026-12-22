use gpui::{Context, Entity, SvgRenderer};
use shared_errors::Result;
use shared_types::{ImageBlobRead, UassetSummaryRead};

use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{DiffEffect, DiffModel, ImageDimensions};
use crate::runtime::RuntimeFuture;

const IMAGE_MESSAGE_GROUP: &str = "image-load:";
const UASSET_MESSAGE_GROUP: &str = "uasset-load:";

pub(super) struct BlobLoadCopy {
    pub label: &'static str,
    pub message_group: &'static str,
    pub failure: &'static str,
}

pub(super) fn load_diff_blob<V: 'static, T: 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    copy: BlobLoadCopy,
    loads: Vec<(String, RuntimeFuture<T>)>,
    apply: impl Fn(&mut DiffModel, u64, &str, Result<T>, SvgRenderer) -> DiffEffect + Copy + 'static,
    target: (u64, impl Fn(&mut V) -> &mut DiffModel + Copy + 'static),
    cx: &mut Context<V>,
) {
    let BlobLoadCopy { label, message_group, failure: failure_copy } = copy;
    let (generation, diff) = target;
    for (oid, loading) in loads {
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
                let effect = apply(diff(view), generation, &oid, outcome, renderer);
                if let DiffEffect::Failed(detail) = effect {
                    let key = MessageKey::bare(
                        format!("{message_group}{oid}"),
                        MessageKind::ImageLoadFailed,
                    );
                    failures.update(cx, |messages, cx| {
                        messages.push_keyed(key, failure_copy, Some(detail), cx)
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
    loads: Vec<(String, RuntimeFuture<ImageBlobRead>)>,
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
        |diff, generation, oid, outcome, renderer| {
            diff.apply_image(generation, oid, outcome, |image| {
                ImageDimensions::measure(image, renderer)
            })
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
        |diff, generation, oid, outcome, renderer| {
            diff.apply_uasset(generation, oid, outcome, |image| {
                ImageDimensions::measure(image, renderer)
            })
        },
        (generation, diff),
        cx,
    );
}
