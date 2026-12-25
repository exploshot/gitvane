use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};

const MAX_YAML_DEPTH: usize = 16;
const MAX_YAML_EVENTS: usize = 2048;
const MAX_YAML_NODES: usize = 1024;

#[derive(Clone, Copy)]
pub(crate) struct YamlLimits {
    pub bytes: usize,
    pub depth: usize,
    pub events: usize,
    pub nodes: usize,
    pub anchors: usize,
    pub aliases: usize,
}

impl YamlLimits {
    pub(crate) fn strict(bytes: usize) -> Self {
        Self {
            bytes,
            depth: MAX_YAML_DEPTH,
            events: MAX_YAML_EVENTS,
            nodes: MAX_YAML_NODES,
            anchors: 0,
            aliases: 0,
        }
    }
}

pub(crate) fn bounded_options(limits: YamlLimits) -> serde_saphyr::Options {
    let merges = if limits.anchors == 0 { MergeKeyPolicy::Error } else { MergeKeyPolicy::Merge };
    serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_anchors: limits.anchors,
            max_aliases: limits.aliases,
            max_depth: limits.depth,
            max_events: limits.events,
            max_nodes: limits.nodes,
            max_total_scalar_bytes: limits.bytes,
            max_total_comment_bytes: limits.bytes,
            max_reader_input_bytes: Some(limits.bytes),
            max_documents: 1,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: merges,
        strict_booleans: true,
        no_schema: true,
        reject_unsupported_tags: true,
    }
}
