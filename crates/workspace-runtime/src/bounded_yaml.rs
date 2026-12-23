use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};

const MAX_YAML_DEPTH: usize = 16;
const MAX_YAML_EVENTS: usize = 2048;
const MAX_YAML_NODES: usize = 1024;

pub(crate) fn bounded_options(max_bytes: usize) -> serde_saphyr::Options {
    serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_anchors: 0,
            max_aliases: 0,
            max_depth: MAX_YAML_DEPTH,
            max_events: MAX_YAML_EVENTS,
            max_nodes: MAX_YAML_NODES,
            max_total_scalar_bytes: max_bytes,
            max_total_comment_bytes: max_bytes,
            max_reader_input_bytes: Some(max_bytes),
            max_documents: 1,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        strict_booleans: true,
        no_schema: true,
        reject_unsupported_tags: true,
    }
}
