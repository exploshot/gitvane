use crate::molecules::content_layout as layout;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, MouseButton, SharedString, Window, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, action_click, avatar, badge, muted_text, press,
    pressable, skeleton_block, skeleton_line, status_dot, text_action,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_CARD_OPEN_ID, ISSUE_CARD_SECTIONS_SELECTOR, ISSUE_CARD_SELECTOR, ISSUE_PARTIAL_SELECTOR,
    ISSUE_RICH_CONTENT_SELECTOR, ISSUE_SUBTASKS_SELECTOR, issue_source_row_id,
};
use crate::model::{
    CardTarget, CardValue, CardView, CommentOrder, IssuesAction, initials, is_parent_for_relation,
    is_subtask_of_relation,
};
use crate::molecules::{
    CommentCard, CommentFold, CommentTime, DetailColumns, DropdownAlign, comment_card,
    dropdown_host, hovercard_frame, hovercard_header, menu_row,
};
use crate::theme;
use gpui_base::{h_flex, v_flex};
use shared_types::{IssueRelation, TrackerIssuePreview, TrackerLinkedIssue};

pub type LinkedIssueOpen = Rc<dyn Fn(&str, &mut App)>;

fn value_row(value: &CardValue) -> Div {
    let palette = theme::palette();
    let text = if value.chip {
        badge(SharedString::from(value.text.clone()), BadgeTone::Neutral)
            .text_color(rgb(palette.text_secondary))
            .into_any_element()
    } else {
        layout::flexible().truncate().child(value.text.clone()).into_any_element()
    };
    layout::inline(layout::COMPACT)
        .min_w_0()
        .children(
            value.avatar.as_ref().map(|login| avatar(initials(login), theme::ISSUE_AVATAR_PX)),
        )
        .children(value.color.map(status_dot))
        .child(text)
        .children(value.tag.as_ref().map(|tag| {
            div().flex_none().child(badge(SharedString::from(tag.clone()), BadgeTone::Neutral))
        }))
}

fn list_field(label: &'static str, items: &[CardValue]) -> Div {
    let body = layout::row(layout::COMPACT).children(items.iter().map(value_row));
    let body = if items.iter().all(|item| item.chip) { body.flex_wrap() } else { body.flex_col() };
    v_flex().child(muted_text(label)).child(body)
}

pub fn card_sections(card: &CardView) -> Div {
    layout::column(px(theme::SPACE_12_PX))
        .debug_selector(|| ISSUE_CARD_SECTIONS_SELECTOR.to_owned())
        .children(
            card.sections
                .iter()
                .filter(|(_, lines)| !lines.is_empty())
                .map(|(label, lines)| list_field(label, lines)),
        )
}

pub type SourcePick = Rc<dyn Fn(usize, &mut App)>;

pub struct SourcePicker {
    pub items: Vec<(String, bool)>,
    pub on_pick: SourcePick,
}

fn source_picker(picker: &SourcePicker) -> Div {
    v_flex().children(picker.items.iter().enumerate().map(|(index, (label, chosen))| {
        let on_pick = Rc::clone(&picker.on_pick);
        let shown = if *chosen { copy::issue_source_chosen(label) } else { label.clone() };
        menu_row(
            SharedString::from(issue_source_row_id(index)),
            shown,
            false,
            Some(Box::new(move |_, _, cx| on_pick(index, cx))),
        )
    }))
}

pub fn issue_hovercard(
    card: &CardView,
    sources: Option<&SourcePicker>,
    on_open: ClickHandler,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let open_label = match &card.target {
        CardTarget::Issue
        | CardTarget::PullRequest(_)
        | CardTarget::Reference(_)
        | CardTarget::Commit { .. } => copy::ISSUE_OPEN,
        CardTarget::Link(_) => copy::REPO_PR_OPEN_BROWSER,
    };
    hovercard_frame(
        ISSUE_CARD_SELECTOR,
        hovercard_header().child(card.heading.clone()),
        v_flex()
            .children(card.description.as_ref().map(|text| {
                div()
                    .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
                    .overflow_hidden()
                    .text_color(rgb(palette.text_secondary))
                    .child(text.clone())
            }))
            .children((!card.badges.is_empty()).then(|| {
                layout::wrap(layout::COMPACT)
                    .children(card.badges.iter().map(|(label, tone)| badge(*label, *tone)))
            }))
            .children(sources.map(source_picker))
            .child(card_sections(card)),
        [(ISSUE_CARD_OPEN_ID, open_label, Some(on_open))],
        None,
    )
}

pub fn issue_hovercard_loading() -> impl IntoElement + use<> {
    hovercard_frame(
        ISSUE_CARD_SELECTOR,
        hovercard_header().child(copy::ISSUE_PILL_JOB),
        v_flex()
            .child(skeleton_line(theme::ISSUE_CARD_SKELETON_LONG))
            .child(skeleton_line(theme::ISSUE_CARD_SKELETON_SHORT)),
        [],
        None,
    )
}

fn property(label: &'static str, value: impl Into<SharedString>, compact: bool) -> Div {
    let value: SharedString = value.into();
    let selector = format!("{label}:{value}");
    h_flex()
        .debug_selector(move || selector.clone())
        .min_w_0()
        .items_start()
        .gap_2()
        .child(
            muted_text(label).when(!compact, |label| {
                label.w(gpui::relative(theme::ISSUE_PROPERTY_LABEL_FRACTION))
            }),
        )
        .child(div().min_w_0().when(!compact, |value| value.flex_1()).child(value))
}

fn progress_bar(resolved: u32, total: u32) -> Div {
    let ratio = if total == 0 { 0.0 } else { resolved as f32 / total as f32 };
    let palette = theme::palette();
    div()
        .w_full()
        .h(px(theme::DETAIL_PROGRESS_BAR_PX))
        .rounded_full()
        .bg(rgb(palette.border))
        .child(div().h_full().rounded_full().bg(rgb(palette.success)).w(gpui::relative(ratio)))
}

struct RelationRow<'a> {
    key: &'a str,
    shown_key: SharedString,
    title: &'a str,
    state: Option<&'a str>,
    resolved: bool,
}

fn web_reference(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let (_, path) = rest.split_once('/')?;
    let (page, number) = path.rsplit_once('/')?;
    let (repository, _) = page.rsplit_once('/')?;
    let number: u64 = number.parse().ok()?;
    Some(format!("{}#{number}", repository.trim_end_matches("/-")))
}

fn tracker_row(link: &TrackerLinkedIssue) -> RelationRow<'_> {
    RelationRow {
        key: &link.issue_id,
        shown_key: link.issue_id.clone().into(),
        title: &link.summary,
        state: link.state.as_ref().map(|field| field.name.as_str()),
        resolved: link.resolved_at_millis.is_some(),
    }
}

fn provider_row(link: &IssueRelation) -> RelationRow<'_> {
    let shown_key = match web_reference(&link.id) {
        Some(reference) => reference.into(),
        None => link.id.clone().into(),
    };
    RelationRow { key: &link.id, shown_key, title: &link.title, state: None, resolved: false }
}

fn relation_line(
    id: impl Into<gpui::ElementId>,
    row: &RelationRow<'_>,
    on_open: Option<&LinkedIssueOpen>,
    on_browser: Option<&LinkedIssueOpen>,
) -> AnyElement {
    let line = layout::inline(layout::NORMAL)
        .min_w_0()
        .child(
            div().flex_none().text_color(rgb(theme::palette().accent)).child(row.shown_key.clone()),
        )
        .child(layout::flexible().truncate().child(SharedString::from(row.title.to_owned())))
        .children(
            row.state.map(|state| badge(SharedString::from(state.to_owned()), BadgeTone::Neutral)),
        );
    RelationLine {
        id: id.into(),
        line,
        key: row.key.to_owned(),
        on_open: on_open.cloned(),
        on_browser: on_browser.cloned(),
    }
    .into_any_element()
}

#[derive(IntoElement)]
struct RelationLine {
    id: ElementId,
    line: Div,
    key: String,
    on_open: Option<LinkedIssueOpen>,
    on_browser: Option<LinkedIssueOpen>,
}

impl RenderOnce for RelationLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key = format!("{}-{}-browser-menu", self.id, self.key);
        let state = window.use_keyed_state(key, cx, |_, _| false);
        let show = state.clone();
        let close = state.clone();
        let pick = state.clone();
        let key = self.key.clone();
        let trigger = pressable(
            self.line,
            self.id.clone(),
            self.on_open.map(|open| {
                Box::new(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| open(&key, cx))
                    as ClickHandler
            }),
        )
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            show.update(cx, |open, cx| {
                *open = true;
                cx.notify();
            });
            cx.stop_propagation();
        });
        let menu = self.on_browser.filter(|_| *state.read(cx)).map(|browser| {
            menu_row(
                (self.id.clone(), "browser"),
                copy::REPO_PR_OPEN_BROWSER,
                false,
                press(move |_, _, cx| {
                    pick.update(cx, |open, cx| {
                        *open = false;
                        cx.notify();
                    });
                    browser(&self.key, cx);
                }),
            )
            .into_any_element()
        });
        dropdown_host(
            (self.id, "menu"),
            trigger,
            menu,
            theme::TAB_MENU_WIDTH_PX,
            DropdownAlign::Start,
            move |_, _, cx| {
                close.update(cx, |open, cx| {
                    *open = false;
                    cx.notify();
                });
            },
        )
        .w_full()
    }
}

fn subtasks_section(
    issue: &TrackerIssuePreview,
    on_issue: Option<&LinkedIssueOpen>,
    on_browser: Option<&LinkedIssueOpen>,
    show_all: bool,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let rows: Vec<&TrackerLinkedIssue> =
        issue.linked_issues.iter().filter(|link| is_parent_for_relation(&link.link_type)).collect();
    if rows.is_empty() {
        return None;
    }
    let progress = issue.subtask_progress.as_ref().filter(|count| count.total > 0);
    let visible =
        if show_all { rows.len() } else { rows.len().min(theme::DETAIL_SUBTASKS_VISIBLE_ROWS) };
    let mut block =
        layout::column(layout::COMPACT)
            .debug_selector(|| ISSUE_SUBTASKS_SELECTOR.to_owned())
            .children(progress.map(|count| {
                muted_text(copy::issue_subtasks_progress(count.resolved, count.total))
            }))
            .children(progress.map(|count| progress_bar(count.resolved, count.total)));
    for (index, link) in rows.iter().take(visible).enumerate() {
        block = block.child(relation_line(
            ("subtask-row", index),
            &tracker_row(link),
            on_issue,
            on_browser,
        ));
    }
    if rows.len() > visible {
        block = block.child(text_action(
            "subtasks-show-all",
            copy::show_all(rows.len()),
            press(action_click(on_action, IssuesAction::ToggleSubtasksAll)),
        ));
    }
    Some(block)
}

fn relation_key(relation: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    relation.hash(&mut hasher);
    hasher.finish()
}

fn relation_groups(issue: &TrackerIssuePreview) -> BTreeMap<String, Vec<RelationRow<'_>>> {
    let mut groups: BTreeMap<String, Vec<RelationRow<'_>>> = BTreeMap::new();
    for link in issue.linked_issues.iter().filter(|link| {
        !is_parent_for_relation(&link.link_type) && !is_subtask_of_relation(&link.link_type)
    }) {
        groups.entry(link.link_type.clone()).or_default().push(tracker_row(link));
    }
    let relations =
        issue.details.as_ref().and_then(|details| details.linked_issues.as_deref()).into_iter();
    let shown: BTreeSet<&str> =
        issue.linked_issues.iter().map(|link| link.issue_id.as_str()).collect();
    for link in relations.flatten().filter(|link| !shown.contains(link.id.as_str())) {
        groups.entry(link.relationship.clone()).or_default().push(provider_row(link));
    }
    groups
}

fn linked_issues_section(
    issue: &TrackerIssuePreview,
    on_issue: Option<&LinkedIssueOpen>,
    on_browser: Option<&LinkedIssueOpen>,
    resolved_expanded: &BTreeSet<u64>,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let groups = relation_groups(issue);
    if groups.is_empty() {
        return None;
    }
    let mut block = layout::column(layout::NORMAL);
    for (group_index, (relation, rows)) in groups.into_iter().enumerate() {
        let total = rows.len();
        let (active, resolved): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| !row.resolved);
        let group_key = relation_key(&relation);
        let expanded = resolved_expanded.contains(&group_key);
        let group_id = format!("linked-group-{group_index}");
        let mut group = layout::column(layout::COMPACT)
            .child(muted_text(copy::issue_relation(&relation, total)));
        for (index, row) in active.iter().enumerate() {
            group = group.child(relation_line(
                (SharedString::from(format!("{group_id}-row")), index),
                row,
                on_issue,
                on_browser,
            ));
        }
        if !resolved.is_empty() {
            if expanded {
                for (index, row) in resolved.iter().enumerate() {
                    group = group.child(relation_line(
                        (SharedString::from(format!("{group_id}-resolved-row")), index),
                        row,
                        on_issue,
                        on_browser,
                    ));
                }
            }
            let label = if expanded {
                copy::SHOW_FEWER.to_owned()
            } else {
                copy::issue_linked_folded(resolved.len())
            };
            group = group.child(text_action(
                SharedString::from(format!("{group_id}-toggle")),
                label,
                press(action_click(on_action, IssuesAction::ToggleLinkedResolved(group_key))),
            ));
        }
        block = block.child(group);
    }
    Some(block)
}

fn comments_section(
    issue: &TrackerIssuePreview,
    now: i64,
    (order, expanded): (CommentOrder, &BTreeSet<usize>),
    composer: Option<Div>,
    markdown: &mut impl FnMut(SharedString, SharedString) -> AnyElement,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<(Option<AnyElement>, Div)> {
    let comments = issue
        .details
        .as_ref()
        .and_then(|details| details.comments.as_ref())
        .filter(|comments| !comments.is_empty());
    let Some(comments) = comments else { return composer.map(|composer| (None, composer)) };
    let mut ordered: Vec<(usize, &shared_types::IssueComment)> =
        comments.iter().enumerate().collect();
    if order == CommentOrder::Newest {
        ordered.reverse();
    }
    let switch = text_action(
        "comment-order",
        order.label(),
        press(action_click(on_action, IssuesAction::ToggleCommentOrder)),
    );
    let mut block = layout::column(layout::LOOSE).children(composer);
    for (index, comment) in ordered {
        let long = comment.body.chars().count() > theme::COMMENT_LONG_CHARS_THRESHOLD;
        let folded = long && !expanded.contains(&index);
        let body = markdown(format!("detail-comment-{index}").into(), comment.body.clone().into());
        block = block.child(comment_card(CommentCard {
            id: ("issue-comment", index).into(),
            author: comment.author.clone().map(SharedString::from),
            time: Some(CommentTime::Millis { created_at_millis: comment.created_at_millis, now }),
            body,
            fold: Some(CommentFold {
                long,
                folded,
                on_toggle: Box::new(action_click(on_action, IssuesAction::ToggleComment(index))),
            }),
        }));
    }
    Some((Some(switch.into_any_element()), block))
}

pub struct IssueDetailProps<'a> {
    pub issue: &'a TrackerIssuePreview,
    pub now: i64,
    pub attachments: Option<Div>,
    pub composer: Option<Div>,
    pub pull_requests: Option<Div>,
    pub development: Option<Div>,
    pub compact: bool,
    pub shows_points: bool,
    pub on_issue: Option<&'a LinkedIssueOpen>,
    pub on_browser: Option<&'a LinkedIssueOpen>,
    pub on_pull_request: Option<&'a LinkedIssueOpen>,
    pub comment_order: CommentOrder,
    pub comment_expanded: &'a BTreeSet<usize>,
    pub subtasks_show_all: bool,
    pub linked_resolved_expanded: &'a BTreeSet<u64>,
    pub description_loading: bool,
}

pub fn issue_detail_content(
    props: IssueDetailProps,
    mut markdown: impl FnMut(SharedString, SharedString) -> AnyElement,
    mut section: impl FnMut(&'static str, Option<AnyElement>, Div) -> Div,
    on_action: &ActionHandler<IssuesAction>,
) -> DetailColumns {
    let IssueDetailProps {
        issue,
        now,
        attachments,
        composer,
        pull_requests,
        development,
        compact,
        shows_points,
        on_issue,
        on_browser,
        on_pull_request,
        comment_order,
        comment_expanded,
        subtasks_show_all,
        linked_resolved_expanded,
        description_loading,
    } = props;
    let details = issue.details.as_ref();
    let jira = details.and_then(|details| details.jira.as_ref());
    let more = |more: bool| more.then_some(copy::ISSUE_MORE_NOT_SHOWN);
    let assignees = issue.assignees.iter().map(crate::model::assignee_label);
    let people = assignees.chain(more(issue.more_assignees)).collect::<Vec<_>>().join(", ");
    let labels = issue.labels.iter().map(String::as_str);
    let labels = labels.chain(more(issue.more_labels)).collect::<Vec<_>>().join(", ");
    let people = if people.is_empty() { copy::ISSUE_UNASSIGNED.to_owned() } else { people };
    let reporter =
        issue.reporter.as_ref().map(|person| crate::model::assignee_label(person).to_owned());
    let fields = if compact {
        layout::wrap(layout::WIDE).gap_y(layout::COMPACT)
    } else {
        layout::column(layout::NORMAL)
    }
    .children(
        [
            (copy::ISSUES_COLUMN_ASSIGNEE, Some(people)),
            (copy::ISSUE_FIELD_REPORTER, reporter),
            (copy::ISSUES_COLUMN_PRIORITY, issue.priority.as_ref().map(|field| field.name.clone())),
            (
                copy::TRIAGE_POINTS,
                jira.and_then(|jira| jira.story_points.clone())
                    .or_else(|| shows_points.then(|| copy::STATS_UNAVAILABLE.to_owned())),
            ),
            (copy::ISSUE_LABELS, (!labels.is_empty()).then_some(labels)),
        ]
        .into_iter()
        .filter_map(|(label, value)| Some(property(label, value?, compact))),
    );
    let description = details
        .and_then(|details| details.description.as_ref())
        .or(issue.description_excerpt.as_ref());
    let merged_pull_requests = match (
        pull_requests,
        details
            .and_then(|details| details.linked_pull_requests.as_ref())
            .filter(|links| !links.is_empty()),
    ) {
        (None, None) => None,
        (prs, relations) => Some(layout::column(layout::COMPACT).children(prs).children(
            relations.into_iter().flatten().enumerate().map(|(index, link)| {
                let browser = link
                    .web_url
                    .as_ref()
                    .filter(|url| crate::model::is_browsable(url))
                    .and_then(|url| {
                        on_browser.map(|open| {
                            let (url, open) = (url.clone(), Rc::clone(open));
                            Rc::new(move |_: &str, cx: &mut App| open(&url, cx)) as LinkedIssueOpen
                        })
                    });
                relation_line(
                    ("issue-pr", index),
                    &provider_row(link),
                    on_pull_request,
                    browser.as_ref(),
                )
            }),
        )),
    };
    let description_section = match description {
        Some(text) => Some(section(
            copy::TRIAGE_DESCRIPTION,
            None,
            div().child(markdown("detail-description".into(), text.clone().into())),
        )),
        None if description_loading => Some(section(
            copy::TRIAGE_DESCRIPTION,
            None,
            skeleton_block(&[
                theme::ISSUE_CARD_SKELETON_LONG,
                theme::ISSUE_CARD_SKELETON_LONG,
                theme::ISSUE_CARD_SKELETON_SHORT,
            ]),
        )),
        None => None,
    };
    let composer = composer.map(|composer| {
        if description_loading {
            skeleton_block(&[theme::ISSUE_CARD_SKELETON_LONG, theme::ISSUE_CARD_SKELETON_SHORT])
        } else {
            composer
        }
    });
    let read = layout::column(layout::NORMAL)
        .debug_selector(|| ISSUE_RICH_CONTENT_SELECTOR.to_owned())
        .children(description_section)
        .children(attachments.map(|body| section(copy::TRIAGE_FILES, None, body)))
        .children(
            subtasks_section(issue, on_issue, on_browser, subtasks_show_all, on_action)
                .map(|body| section(copy::TRIAGE_SUBTASKS, None, body)),
        )
        .children(
            comments_section(
                issue,
                now,
                (comment_order, comment_expanded),
                composer,
                &mut markdown,
                on_action,
            )
            .map(|(switch, body)| section(copy::TRIAGE_COMMENTS, switch, body)),
        )
        .children(details.filter(|details| details.partial).map(|_| {
            muted_text(copy::TRIAGE_PARTIAL).debug_selector(|| ISSUE_PARTIAL_SELECTOR.to_owned())
        }));
    let side = layout::column(layout::NORMAL)
        .child(section(copy::TRIAGE_DETAILS, None, fields))
        .children(development.map(|body| section(copy::JIRA_DEVELOPMENT, None, body)));
    let late = layout::column(layout::NORMAL)
        .children(
            linked_issues_section(issue, on_issue, on_browser, linked_resolved_expanded, on_action)
                .map(|body| section(copy::ISSUE_LINKED_ISSUES, None, body)),
        )
        .children(
            merged_pull_requests.map(|body| section(copy::ISSUE_LINKED_PULL_REQUESTS, None, body)),
        )
        .children({
            let more_fields: Vec<_> = match jira {
                Some(data) => data
                    .more_fields
                    .iter()
                    .filter(|(kind, _)| *kind != shared_types::JiraFieldKind::Parent)
                    .collect(),
                None => Vec::new(),
            };
            (!more_fields.is_empty()).then(|| {
                section(
                    copy::TRIAGE_MORE,
                    None,
                    layout::column(layout::NORMAL).children(more_fields.into_iter().map(
                        |(kind, value)| {
                            property(copy::jira_field_label(*kind), value.clone(), compact)
                        },
                    )),
                )
            })
        });
    DetailColumns { read, side, late: Some(late) }
}
