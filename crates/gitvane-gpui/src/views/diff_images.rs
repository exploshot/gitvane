use gpui::{Context, Entity};
use shared_types::ImageBlobRead;

use crate::copy;
use crate::jobs::{BackgroundJobs, spawn_tracked};
use crate::messages::MessageCentre;
use crate::model::{DiffEffect, DiffModel, ImageDimensions};
use crate::runtime::RuntimeFuture;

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
        spawn_tracked(
            jobs.clone(),
            messages.clone(),
            label,
            loading,
            cx,
            move |view, outcome, cx| {
                let renderer = cx.svg_renderer();
                let effect = diff(view).apply_image(generation, &oid, outcome, |image| {
                    ImageDimensions::measure(image, renderer)
                });
                if let DiffEffect::Failed(detail) = effect {
                    failures.update(cx, |messages, cx| {
                        messages.push(copy::IMAGE_LOAD_FAILED, Some(detail), cx)
                    });
                }
            },
        );
    }
}
