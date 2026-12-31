use review_analysis::{FitGap, FitLink, HunkWalk};

#[derive(Debug, Clone, PartialEq)]
pub enum FitRow {
    Step { title: String, parts: usize },
    Part(usize),
    Link(FitLink),
    More(usize),
    Gap(FitGap),
}

pub fn fit_rows(walk: &HunkWalk) -> Vec<FitRow> {
    let mut rows = Vec::new();
    for step in walk.fit() {
        rows.push(FitRow::Step { title: step.title, parts: step.parts.len() });
        for part in step.parts {
            rows.push(FitRow::Part(part.unit));
            rows.extend(part.links.into_iter().map(FitRow::Link));
            if part.more_links > 0 {
                rows.push(FitRow::More(part.more_links));
            }
            rows.extend(part.gaps.into_iter().map(FitRow::Gap));
        }
    }
    rows
}
