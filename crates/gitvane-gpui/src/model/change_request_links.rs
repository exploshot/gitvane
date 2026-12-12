use gitvane_core::issue_references::parse_issue_references;

const CODE_MARK: char = '`';
const FENCE_MARKS: [&str; 2] = ["```", "~~~"];
const URL_SEPARATOR: char = '/';
const LINK_BLOCKERS: [char; 2] = ['[', URL_SEPARATOR];

pub fn link_change_request_numbers(text: &str, request_url: &str) -> String {
    let Some((base, _)) = request_url.rsplit_once(URL_SEPARATOR) else {
        return text.to_owned();
    };
    let mut linked = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let fence = FENCE_MARKS.iter().any(|mark| line.trim_start().starts_with(mark));
        fenced ^= fence;
        if fence || fenced {
            linked.push_str(line);
        } else {
            link_line(line, base, &mut linked);
        }
    }
    linked
}

fn link_line(line: &str, base: &str, linked: &mut String) {
    let mut rest = line;
    while let Some(open) = rest.find(CODE_MARK) {
        let Some((prose, code)) = rest.split_at_checked(open) else {
            break;
        };
        link_prose(prose, base, linked);
        let run = code.chars().take_while(|mark| *mark == CODE_MARK).count();
        let Some((marks, after)) = code.split_at_checked(run) else {
            break;
        };
        let Some(close) = after.find(marks) else {
            linked.push_str(code);
            return;
        };
        let Some((span, tail)) = code.split_at_checked(run + close + run) else {
            break;
        };
        linked.push_str(span);
        rest = tail;
    }
    link_prose(rest, base, linked);
}

fn link_prose(prose: &str, base: &str, linked: &mut String) {
    let mut copied = 0;
    for reference in parse_issue_references(prose) {
        let range = reference.range.clone();
        let blocked = prose
            .get(..range.start)
            .and_then(|before| before.chars().next_back())
            .is_some_and(|mark| LINK_BLOCKERS.contains(&mark));
        let (Some(number), None, false) =
            (reference.provider_number(), reference.repository.as_ref(), blocked)
        else {
            continue;
        };
        let (Some(kept), Some(label)) = (prose.get(copied..range.start), prose.get(range.clone()))
        else {
            continue;
        };
        linked.push_str(kept);
        linked.push_str(&format!("[{label}]({base}{URL_SEPARATOR}{number})"));
        copied = range.end;
    }
    if let Some(tail) = prose.get(copied..) {
        linked.push_str(tail);
    }
}
