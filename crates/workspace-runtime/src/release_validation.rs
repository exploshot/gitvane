use shared_errors::{FlowRejection, Result};
use shared_types::flow::{FlowDefinition, FlowNode, FlowNodeType};
use shared_types::local_checks::{MAX_LOCAL_CHECK_ARGUMENT_BYTES, MAX_LOCAL_CHECK_TIMEOUT_SECS};
use shared_types::release_flow::{FlowReleaseSettings, MAX_RELEASE_STEPS};
use shared_types::text_safety::is_invisible_format;

use crate::flows::{rejected, valid_text};

fn branch(value: &str) -> Result<()> {
    if value.chars().any(is_invisible_format) {
        return Err(rejected(FlowRejection::Settings));
    }
    git_engine::validated_branch_name(value).map_err(|_| rejected(FlowRejection::Settings))
}

fn remote(value: &str) -> bool {
    valid_text(value) && !value.chars().any(is_invisible_format)
}

pub(crate) fn settings(node: &FlowNode) -> Result<()> {
    let settings = &node.settings;
    if settings.role.is_some()
        || settings.provider.is_some()
        || settings.concurrency.is_some()
        || settings.workspace.is_some()
        || settings.max_attempts.is_some()
    {
        return Err(rejected(FlowRejection::Settings));
    }
    let valid = match (node.kind, &settings.release) {
        (FlowNodeType::ReleaseFetch, Some(FlowReleaseSettings::Fetch { remote: name }))
        | (FlowNodeType::ReleasePush, Some(FlowReleaseSettings::Push { remote: name })) => {
            remote(name)
        }
        (
            FlowNodeType::ReleasePromote,
            Some(FlowReleaseSettings::Promote { remote: name, from, to, .. }),
        ) => {
            branch(from)?;
            branch(to)?;
            remote(name) && from != to
        }
        (FlowNodeType::ReleaseTag, Some(FlowReleaseSettings::Tag { branch: name, .. })) => {
            branch(name)?;
            true
        }
        (
            FlowNodeType::ReleaseCommand,
            Some(FlowReleaseSettings::Command { branch: name, command, timeout_secs }),
        ) => {
            branch(name)?;
            !command.trim().is_empty()
                && command.len() <= MAX_LOCAL_CHECK_ARGUMENT_BYTES
                && (1..=MAX_LOCAL_CHECK_TIMEOUT_SECS).contains(timeout_secs)
                && command.chars().all(|character| {
                    (!character.is_control() || matches!(character, '\n' | '\t'))
                        && !is_invisible_format(character)
                })
        }
        _ => false,
    };
    if valid { Ok(()) } else { Err(rejected(FlowRejection::Settings)) }
}

pub(crate) fn definition(definition: &FlowDefinition) -> Result<()> {
    let release_count = definition.nodes.iter().filter(|node| node.kind.is_release()).count();
    if release_count == 0 {
        return Ok(());
    }
    if definition.nodes.iter().any(|node| {
        !node.kind.is_release()
            && !matches!(node.kind, FlowNodeType::PackageReceived | FlowNodeType::DeliveryCleanup)
    }) {
        return Err(rejected(FlowRejection::ReleaseMixed));
    }
    if release_count > MAX_RELEASE_STEPS {
        return Err(rejected(FlowRejection::Size));
    }
    if definition.nodes.iter().filter(|node| node.kind == FlowNodeType::ReleaseTag).count() > 1 {
        return Err(rejected(FlowRejection::Settings));
    }
    let mut chosen_remote = None;
    for node in &definition.nodes {
        let name = match &node.settings.release {
            Some(FlowReleaseSettings::Fetch { remote })
            | Some(FlowReleaseSettings::Promote { remote, .. })
            | Some(FlowReleaseSettings::Push { remote }) => remote,
            _ => continue,
        };
        if chosen_remote.is_some_and(|prior| prior != name) {
            return Err(rejected(FlowRejection::Settings));
        }
        chosen_remote = Some(name);
    }
    if chosen_remote.is_none() {
        return Err(rejected(FlowRejection::Settings));
    }
    let cleanup_count =
        definition.nodes.iter().filter(|node| node.kind == FlowNodeType::DeliveryCleanup).count();
    if cleanup_count != 1 || definition.edges.len() + 1 != definition.nodes.len() {
        return Err(rejected(FlowRejection::Settings));
    }
    for node in &definition.nodes {
        let incoming = definition.edges.iter().filter(|edge| edge.to == node.id).count();
        let expected = usize::from(node.kind != FlowNodeType::PackageReceived);
        if incoming != expected {
            return Err(rejected(FlowRejection::Settings));
        }
    }
    Ok(())
}
