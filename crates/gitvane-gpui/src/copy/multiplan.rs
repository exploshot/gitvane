use super::{
    MULTIPLAN_CYCLE, MULTIPLAN_FOCUS_WAITS_ON, MULTIPLAN_MISSING_GROUP, MULTIPLAN_QUEUE_READY,
};

use crate::symbols::DOT_SEPARATOR;

pub const MULTIPLAN_GUIDE: [(::texts::Text, ::texts::Text); 4] = [
    (super::MULTIPLAN_GUIDE_TITLE_0, super::MULTIPLAN_GUIDE_DETAIL_0),
    (super::MULTIPLAN_GUIDE_TITLE_1, super::MULTIPLAN_GUIDE_DETAIL_1),
    (super::MULTIPLAN_GUIDE_TITLE_2, super::MULTIPLAN_GUIDE_DETAIL_2),
    (super::MULTIPLAN_GUIDE_TITLE_3, super::MULTIPLAN_GUIDE_DETAIL_3),
];

pub fn multiplan_totals(prs: usize, repositories: usize, approved: usize) -> String {
    super::multiplan_totals_line(
        super::multiplan_prs(prs),
        super::multiplan_repositories(repositories),
        approved,
    )
}

pub fn multiplan_estimate(minutes: i64) -> String {
    format!("{minutes} min")
}

pub fn multiplan_card_key(key: &str, rank: Option<usize>, changed: bool) -> String {
    let rank = rank.map(super::multiplan_next_rank);
    let changed = changed.then(|| super::MULTIPLAN_CARD_CHANGED.as_str().to_owned());
    [Some(key.to_owned()), rank, changed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(DOT_SEPARATOR)
}

pub fn multiplan_waits_on(keys: &[&str], hidden: usize) -> String {
    let named = format!("{MULTIPLAN_FOCUS_WAITS_ON} {}", keys.join(", "));
    if hidden > 0 { format!("{named} {}", multiplan_more(hidden)) } else { named }
}

pub fn multiplan_more(hidden: usize) -> String {
    format!("+{hidden}")
}

pub fn multiplan_dotted(head: &str, tail: &str) -> String {
    format!("{head}{DOT_SEPARATOR}{tail}")
}

const PROGRAMME_AUTHOR_HEX_CHARS: usize = 8;

pub fn programme_author(label: Option<&str>, device_id: &str) -> String {
    match label {
        Some(label) => label.to_owned(),
        None => device_id.chars().take(PROGRAMME_AUTHOR_HEX_CHARS).collect(),
    }
}

pub fn multiplan_typing(names: &[String]) -> String {
    super::multiplan_typing_line(names.join(", "), names.len())
}

pub fn programme_shared_title(title: &str, authors: &[String]) -> String {
    multiplan_dotted(title, &authors.join(", "))
}

pub fn programme_reported_by(authors: &[String], goal: Option<&str>) -> String {
    let reported = super::multiplan_reported_by(authors.join(", "));
    match goal {
        Some(goal) => multiplan_dotted(&reported, goal),
        None => reported,
    }
}

pub fn programme_plan_report(author: &str, facts: Option<(&str, &str)>) -> String {
    match facts {
        Some((reporter, ago)) if reporter == author => {
            super::multiplan_plan_reported_by(author, ago)
        }
        Some((reporter, ago)) => {
            multiplan_dotted(author, &super::multiplan_plan_reported_by(reporter, ago))
        }
        None => author.to_owned(),
    }
}

pub fn programme_nav_label(title: &str, needs_you: Option<usize>) -> String {
    match needs_you {
        Some(count) if count > 0 => multiplan_dotted(title, &super::multiplan_needs_you(count)),
        _ => title.to_owned(),
    }
}

pub fn multiplan_missing_group(id: &str) -> String {
    format!("{MULTIPLAN_MISSING_GROUP}: {id}")
}

pub const MULTIPLAN_WEEKDAYS: [::texts::Text; 7] = [
    super::MULTIPLAN_WEEKDAYS_0,
    super::MULTIPLAN_WEEKDAYS_1,
    super::MULTIPLAN_WEEKDAYS_2,
    super::MULTIPLAN_WEEKDAYS_3,
    super::MULTIPLAN_WEEKDAYS_4,
    super::MULTIPLAN_WEEKDAYS_5,
    super::MULTIPLAN_WEEKDAYS_6,
];

pub fn multiplan_window(start: &str, end: Option<&str>, days: &[i32], enabled: bool) -> String {
    let span = end.map_or_else(|| start.to_owned(), |finish| format!("{start}–{finish}"));
    let picked: Vec<(i32, &str)> = (0_i32..)
        .zip(MULTIPLAN_WEEKDAYS.map(|day| day.as_str()))
        .filter(|(day, _)| days.contains(day))
        .collect();
    let run = picked.len() > 2
        && picked.windows(2).all(|pair| matches!(pair, [(a, _), (b, _)] if *b == a + 1));
    let names = match (picked.first(), picked.last()) {
        (Some((_, first)), Some((_, last))) if run => format!("{first}–{last}"),
        _ => picked.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", "),
    };
    if enabled {
        super::multiplan_window_line(span, names)
    } else {
        super::multiplan_window_line_off(span, names)
    }
}

pub fn multiplan_edge_blocked(rationale: &str, blocker: &str) -> String {
    multiplan_dotted(rationale, &super::multiplan_blocked_by(blocker))
}

pub fn multiplan_edge_blocker_unknown(rationale: &str) -> String {
    multiplan_dotted(rationale, &super::MULTIPLAN_BLOCKER_UNKNOWN)
}

pub fn multiplan_cycle(edges: &str) -> String {
    format!("{MULTIPLAN_CYCLE} {edges}")
}

pub fn multiplan_queue_ready(window_start: Option<&str>) -> String {
    match window_start {
        Some(start) => format!("{MULTIPLAN_QUEUE_READY} {start}"),
        None => MULTIPLAN_QUEUE_READY.to_owned(),
    }
}

pub fn multiplan_queue_count(matching: usize, total: usize) -> String {
    format!("{matching} / {total}")
}
