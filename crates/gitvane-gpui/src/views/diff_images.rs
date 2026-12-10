use gpui::{Context, Entity};
use shared_types::ImageBlobRead;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{DiffEffect, DiffModel, ImageDimensions};
use crate::runtime::RuntimeFuture;

const IMAGE_MESSAGE_GROUP: &str = "image-load:";

pub(super) fn load_diff_images<V: 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    generation: u64,
    loads: Vec<(String, RuntimeFuture<ImageBlobRead>)>,
    diff: impl Fn(&mut V) -> &mut DiffModel + Copy + 'static,
    cx: &mut Context<V>,
) {
    for (oid, loading) in loads {
        let failures = messages.clone();
        let label = Some(copy::JOB_LOADING_IMAGE);
        spawn_tracked_with(
            jobs.clone(),
            messages.clone(),
            label,
            JobTracking::finished(),
            loading,
            cx,
            move |view, outcome, cx| {
                let renderer = cx.svg_renderer();
                let effect = diff(view).apply_image(generation, &oid, outcome, |image| {
                    ImageDimensions::measure(image, renderer)
                });
                if let DiffEffect::Failed(detail) = effect {
                    let key = MessageKey::bare(
                        format!("{IMAGE_MESSAGE_GROUP}{oid}"),
                        MessageKind::ImageLoadFailed,
                    );
                    failures.update(cx, |messages, cx| {
                        messages.push_keyed(key, copy::IMAGE_LOAD_FAILED, Some(detail), cx)
                    });
                }
            },
        );
    }
}
