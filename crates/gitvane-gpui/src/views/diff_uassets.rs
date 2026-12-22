use gpui::{Context, Entity};
use shared_types::UassetSummaryRead;

use crate::copy;
use crate::jobs::BackgroundJobs;
use crate::messages::MessageCentre;
use crate::model::{DiffModel, ImageDimensions};
use crate::runtime::RuntimeFuture;

use super::diff_images::load_diff_blob;

const UASSET_MESSAGE_GROUP: &str = "uasset-load:";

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
        copy::JOB_LOADING_UASSET,
        UASSET_MESSAGE_GROUP,
        copy::UASSET_LOAD_FAILED,
        loads,
        |diff, generation, oid, outcome, renderer| {
            diff.apply_uasset(generation, oid, outcome, |image| {
                ImageDimensions::measure(image, renderer)
            })
        },
        generation,
        diff,
        cx,
    );
}
