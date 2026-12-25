use crate::cvss4_scores::BASE_SCORES;

const PREFIX: &str = "CVSS:4.0/";
const METRIC_SEPARATOR: char = '/';
const VALUE_SEPARATOR: char = ':';
const BASE_METRICS: usize = 11;
const NO_IMPACT: u8 = 2;
const MAX_SCORE: f64 = 10.0;
const SCORE_STEPS: f64 = 10.0;
const ROUNDING_TOLERANCE: f64 = 0.000_01;
const EQ1_DEPTHS: [u8; 3] = [1, 4, 5];
const EQ2_DEPTHS: [u8; 2] = [1, 2];
const EQ36_DEPTHS: [u8; 5] = [7, 0, 8, 0, 10];
const EQ4_DEPTHS: [u8; 2] = [5, 4];
const EQ1_MAXIMA: [&[[u8; 3]]; 3] =
    [&[[0, 0, 0]], &[[1, 0, 0], [0, 1, 0], [0, 0, 1]], &[[3, 0, 0], [1, 1, 1]]];
const EQ2_MAXIMA: [&[[u8; 2]]; 2] = [&[[0, 0]], &[[1, 0], [0, 1]]];
const EQ36_MAXIMA: [&[[u8; 3]]; 5] =
    [&[[0, 0, 0]], &[], &[[1, 0, 0], [0, 1, 0]], &[], &[[1, 1, 1]]];
const EQ4_MAXIMA: [&[[u8; 3]]; 2] = [&[[0, 0, 0]], &[[1, 1, 1]]];

const METRICS: [(&str, &[&str]); 32] = [
    ("AV", &["N", "A", "L", "P"]),
    ("AC", &["L", "H"]),
    ("AT", &["N", "P"]),
    ("PR", &["N", "L", "H"]),
    ("UI", &["N", "P", "A"]),
    ("VC", &["H", "L", "N"]),
    ("VI", &["H", "L", "N"]),
    ("VA", &["H", "L", "N"]),
    ("SC", &["H", "L", "N"]),
    ("SI", &["H", "L", "N"]),
    ("SA", &["H", "L", "N"]),
    ("E", &["X", "A", "P", "U"]),
    ("CR", &["X", "H", "M", "L"]),
    ("IR", &["X", "H", "M", "L"]),
    ("AR", &["X", "H", "M", "L"]),
    ("MAV", &["X", "N", "A", "L", "P"]),
    ("MAC", &["X", "L", "H"]),
    ("MAT", &["X", "N", "P"]),
    ("MPR", &["X", "N", "L", "H"]),
    ("MUI", &["X", "N", "P", "A"]),
    ("MVC", &["X", "H", "L", "N"]),
    ("MVI", &["X", "H", "L", "N"]),
    ("MVA", &["X", "H", "L", "N"]),
    ("MSC", &["X", "H", "L", "N"]),
    ("MSI", &["X", "S", "H", "L", "N"]),
    ("MSA", &["X", "S", "H", "L", "N"]),
    ("S", &["X", "N", "P"]),
    ("AU", &["X", "N", "Y"]),
    ("R", &["X", "A", "U", "I"]),
    ("V", &["X", "D", "C"]),
    ("RE", &["X", "L", "M", "H"]),
    ("U", &["X", "Clear", "Green", "Amber", "Red"]),
];

fn base_levels(vector: &str) -> Option<[u8; BASE_METRICS]> {
    let mut parts = vector.strip_prefix(PREFIX)?.split(METRIC_SEPARATOR).peekable();
    let mut levels = [0; BASE_METRICS];
    for (position, (name, allowed)) in METRICS.iter().enumerate() {
        let value = parts
            .peek()
            .and_then(|part| part.split_once(VALUE_SEPARATOR))
            .filter(|(found, _)| found == name)
            .map(|(_, value)| value);
        let Some(value) = value else {
            if position < BASE_METRICS {
                return None;
            }
            continue;
        };
        let level = u8::try_from(allowed.iter().position(|known| *known == value)?).ok()?;
        if let Some(slot) = levels.get_mut(position) {
            *slot = level;
        }
        parts.next();
    }
    parts.next().is_none().then_some(levels)
}

fn distance<const N: usize>(current: [u8; N], maxima: &[[u8; N]]) -> Option<u8> {
    maxima.iter().find_map(|highest| {
        current
            .iter()
            .zip(highest)
            .try_fold(0_u8, |total, (level, top)| Some(total + level.checked_sub(*top)?))
    })
}

pub(crate) fn score(vector: &str) -> Option<f64> {
    let [av, ac, at, pr, ui, vc, vi, va, sc, si, sa] = base_levels(vector)?;
    if [vc, vi, va, sc, si, sa].iter().all(|level| *level == NO_IMPACT) {
        return Some(0.0);
    }
    let network_like = [av, pr, ui].contains(&0);
    let eq1 = match (av, pr, ui) {
        (0, 0, 0) => 0,
        (0..=2, _, _) if network_like => 1,
        _ => 2,
    };
    let eq2 = usize::from((ac, at) != (0, 0));
    let eq36 = match (vc, vi) {
        (0, 0) => 0,
        _ if [vc, vi, va].contains(&0) => 2,
        _ => 4,
    };
    let eq4 = usize::from(![sc, si, sa].contains(&0));
    let at_classes = |eq1: usize, eq2: usize, eq36: usize, eq4: usize| -> Option<f64> {
        BASE_SCORES.get(eq1)?.get(eq2)?.get(eq36)?.get(eq4).copied()
    };
    let value = at_classes(eq1, eq2, eq36, eq4)?;
    let lower_eq36 = match eq36 {
        0 => at_classes(eq1, eq2, 1, eq4)
            .zip(at_classes(eq1, eq2, 2, eq4))
            .map(|(left, right)| left.max(right)),
        2 => at_classes(eq1, eq2, 3, eq4),
        _ => None,
    };
    let classes = [
        (
            at_classes(eq1 + 1, eq2, eq36, eq4),
            distance([av, pr, ui], EQ1_MAXIMA.get(eq1)?)?,
            *EQ1_DEPTHS.get(eq1)?,
        ),
        (
            at_classes(eq1, eq2 + 1, eq36, eq4),
            distance([ac, at], EQ2_MAXIMA.get(eq2)?)?,
            *EQ2_DEPTHS.get(eq2)?,
        ),
        (lower_eq36, distance([vc, vi, va], EQ36_MAXIMA.get(eq36)?)?, *EQ36_DEPTHS.get(eq36)?),
        (
            at_classes(eq1, eq2, eq36, eq4 + 1),
            distance([sc, si, sa], EQ4_MAXIMA.get(eq4)?)?,
            *EQ4_DEPTHS.get(eq4)?,
        ),
    ];
    let eq5_classes = 1.0;
    let (sum, count) = classes.iter().fold(
        (0.0, eq5_classes),
        |(sum, count), (lower, distance, depth)| match lower {
            Some(lower) => {
                (sum + (value - lower) * f64::from(*distance) / f64::from(*depth), count + 1.0)
            }
            None => (sum, count),
        },
    );
    let interpolated = (value - sum / count).clamp(0.0, MAX_SCORE);
    Some((interpolated * SCORE_STEPS + ROUNDING_TOLERANCE).round() / SCORE_STEPS)
}
