use crate::wire;
use shared_errors::{Error, Result, StackRejection};
use shared_types::{StackNavigationLink, StackNavigationView};

pub const STACK_NAV_BEGIN_MARKER: &str = "<!-- gitvane:stack-nav:begin -->";
pub const STACK_NAV_END_MARKER: &str = "<!-- gitvane:stack-nav:end -->";

const NAV_HEADING: &str = "**Stack navigation** (managed by GitVane, do not edit below)";
const NAV_POSITION_PREFIX: &str = "Position: ";
const NAV_POSITION_SEPARATOR: &str = " of ";
const NAV_PARENTS_PREFIX: &str = "Parent: ";
const NAV_CHILDREN_PREFIX: &str = "Children: ";
const NAV_NO_PARENT: &str = "(stack base)";
const NAV_NO_CHILDREN: &str = "(top of stack)";
const NAV_JOIN_PREFIX: &str = "Join: merge after ";
const NAV_JOIN_OPEN_SUFFIX: &str = " (gate open)";
const NAV_JOIN_CLOSED_SUFFIX: &str = " (gate closed)";
const NAV_LINK_SEPARATOR: &str = ", ";
const NAV_UNBOUND_LINK: &str = "(no pull request)";
const NAV_LINE_SEPARATOR: &str = "\n";
const CODE_SPAN_DELIMITER: char = '`';

pub fn render_stack_navigation_block(view: &StackNavigationView) -> Result<String> {
    if view.position.index == 0 || view.position.index > view.position.count {
        return Err(Error::Stack {
            reason: StackRejection::StackNavigationPositionOutOfRange {
                branch_name: view.branch_name.clone(),
                index: view.position.index,
                count: view.position.count,
            },
        });
    }
    let mut lines = vec![
        NAV_HEADING.to_string(),
        format!(
            "{NAV_POSITION_PREFIX}{}{NAV_POSITION_SEPARATOR}{}",
            view.position.index, view.position.count
        ),
        format!("{NAV_PARENTS_PREFIX}{}", render_links(&view.parents, NAV_NO_PARENT)?),
        format!("{NAV_CHILDREN_PREFIX}{}", render_links(&view.children, NAV_NO_CHILDREN)?),
    ];
    if let Some(join) = &view.join {
        if join.secondary_parents.is_empty() {
            return Err(Error::Stack {
                reason: StackRejection::StackNavigationJoinWithoutSecondaryParents {
                    branch_name: view.branch_name.clone(),
                },
            });
        }
        let gate_suffix =
            if join.gate_open { NAV_JOIN_OPEN_SUFFIX } else { NAV_JOIN_CLOSED_SUFFIX };
        lines.push(format!(
            "{NAV_JOIN_PREFIX}{}{gate_suffix}",
            render_links(&join.secondary_parents, NAV_UNBOUND_LINK)?
        ));
    }
    Ok(lines.join(NAV_LINE_SEPARATOR))
}

fn render_links(links: &[StackNavigationLink], empty: &str) -> Result<String> {
    if links.is_empty() {
        return Ok(empty.to_string());
    }
    let rendered = links.iter().map(render_link).collect::<Result<Vec<_>>>()?;
    Ok(rendered.join(NAV_LINK_SEPARATOR))
}

fn render_link(link: &StackNavigationLink) -> Result<String> {
    let name = safe_branch_name(&link.branch_name)?;
    Ok(match link.change_request_number {
        Some(number) => format!("{CODE_SPAN_DELIMITER}{name}{CODE_SPAN_DELIMITER} (#{number})"),
        None => format!("{CODE_SPAN_DELIMITER}{name}{CODE_SPAN_DELIMITER} {NAV_UNBOUND_LINK}"),
    })
}

fn safe_branch_name(branch_name: &str) -> Result<&str> {
    let renderable = wire::ref_name(branch_name, "branch_name").is_ok()
        && !branch_name.contains(CODE_SPAN_DELIMITER)
        && !branch_name.contains(STACK_NAV_BEGIN_MARKER)
        && !branch_name.contains(STACK_NAV_END_MARKER);
    if !renderable {
        return Err(Error::Stack {
            reason: StackRejection::StackNavigationBranchNameUnrenderable {
                branch_name: branch_name.to_owned(),
            },
        });
    }
    Ok(branch_name)
}

pub(crate) fn assert_markers_well_formed(body: &str) -> Result<()> {
    let begins: Vec<usize> = find_all(body, STACK_NAV_BEGIN_MARKER);
    let ends: Vec<usize> = find_all(body, STACK_NAV_END_MARKER);
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Ok(()),
        ([begin], [end]) if end > begin => Ok(()),
        _ => Err(Error::Stack {
            reason: StackRejection::StackNavigationMarkersCorrupted { branch_name: String::new() },
        }),
    }
}

fn find_all(haystack: &str, needle: &str) -> Vec<usize> {
    haystack.match_indices(needle).map(|(index, _)| index).collect()
}
