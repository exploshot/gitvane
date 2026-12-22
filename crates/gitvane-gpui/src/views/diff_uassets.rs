use gpui::{Context, Entity};
use shared_types::UassetSummaryRead;

use crate::copy;
use crate::jobs::{BackgroundJobs, JobTracking, spawn_tracked_with};
use crate::messages::{MessageCentre, MessageKey, MessageKind};
use crate::model::{DiffEffect, DiffModel, ImageDimensions};
use crate::runtime::RuntimeFuture;

const UASSET_MESSAGE_GROUP: &str = "uasset-load:";

pub(super) fn load_diff_uassets<V: 'static>(
    jobs: &Entity<BackgroundJobs>,
    messages: &Entity<MessageCentre>,
    generation: u64,
    loads: Vec<(String, RuntimeFuture<UassetSummaryRead>)>,
    diff: impl Fn(&mut V) -> &mut DiffModel + Copy + 'static,
    cx: &mut Context<V>,
) {
    for (oid, loading) in loads {
        let failures = messages.clone();
        let label = Some(copy::JOB_LOADING_UASSET);
        spawn_tracked_with(
            jobs.clone(),
            messages.clone(),
            label,
            JobTracking::finished(),
            loading,
            cx,
            move |view, outcome, cx| {
                let renderer = cx.svg_renderer();
                let effect = diff(view).apply_uasset(generation, &oid, outcome, |image| {
                    ImageDimensions::measure(image, renderer)
                });
                if let DiffEffect::Failed(detail) = effect {
                    let key = MessageKey::bare(
                        format!("{UASSET_MESSAGE_GROUP}{oid}"),
                        MessageKind::ImageLoadFailed,
                    );
                    failures.update(cx, |messages, cx| {
                        messages.push_keyed(key, copy::UASSET_LOAD_FAILED, Some(detail), cx)
                    });
                }
            },
        );
    }
}
