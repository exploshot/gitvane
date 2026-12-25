use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::cvss4;
use crate::dependency_insights::{AdvisorySeverity, AdvisorySeverityScale};

const CVSS3_PREFIXES: [&str; 2] = ["CVSS:3.0/", "CVSS:3.1/"];
const CHANGED_SCOPE_FACTOR: f64 = 1.08;
const UNCHANGED_IMPACT_FACTOR: f64 = 6.42;
const CHANGED_IMPACT_FACTOR: f64 = 7.52;
const CHANGED_IMPACT_OFFSET: f64 = 0.029;
const CHANGED_IMPACT_SUBTRACT: f64 = 3.25;
const CHANGED_IMPACT_BASE: f64 = 0.02;
const CHANGED_IMPACT_POWER: i32 = 15;
const EXPLOITABILITY_FACTOR: f64 = 8.22;
const MAX_SCORE: f64 = 10.0;
const SCORE_STEPS: f64 = 10.0;
const ROUNDING_SCALE: f64 = 100_000.0;
const ROUNDING_STEP: i64 = 10_000;
const MEDIUM_FROM: f64 = 4.0;
const HIGH_FROM: f64 = 7.0;
const CRITICAL_FROM: f64 = 9.0;
const IMPACT_WEIGHTS: [(&str, f64); 3] = [("H", 0.56), ("L", 0.22), ("N", 0.0)];
const ATTACK_VECTOR_WEIGHTS: [(&str, f64); 4] = [("N", 0.85), ("A", 0.62), ("L", 0.55), ("P", 0.2)];
const COMPLEXITY_WEIGHTS: [(&str, f64); 2] = [("L", 0.77), ("H", 0.44)];
const CHANGED_PRIVILEGE_WEIGHTS: [(&str, f64); 3] = [("N", 0.85), ("L", 0.68), ("H", 0.5)];
const UNCHANGED_PRIVILEGE_WEIGHTS: [(&str, f64); 3] = [("N", 0.85), ("L", 0.62), ("H", 0.27)];
const INTERACTION_WEIGHTS: [(&str, f64); 2] = [("N", 0.85), ("R", 0.62)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SeverityBand {
    None,
    Low,
    Medium,
    High,
    Critical,
}

pub fn band(severity: &AdvisorySeverity) -> Option<SeverityBand> {
    score(severity).map(band_of)
}

pub fn outranks(next: &AdvisorySeverity, current: &AdvisorySeverity) -> bool {
    let AdvisorySeverity::Known { scale, vector } = next else {
        return false;
    };
    let AdvisorySeverity::Known { scale: held_scale, vector: held_vector } = current else {
        return true;
    };
    match score(next).partial_cmp(&score(current)) {
        Some(Ordering::Greater) => true,
        Some(Ordering::Equal) => (scale, vector) < (held_scale, held_vector),
        Some(Ordering::Less) | None => false,
    }
}

pub fn score(severity: &AdvisorySeverity) -> Option<f64> {
    match severity {
        AdvisorySeverity::Known { scale: AdvisorySeverityScale::Cvss3, vector } => {
            cvss3_score(vector)
        }
        AdvisorySeverity::Known { scale: AdvisorySeverityScale::Cvss4, vector } => {
            cvss4::score(vector)
        }
        AdvisorySeverity::Known { .. } | AdvisorySeverity::Unavailable => None,
    }
}

fn band_of(score: f64) -> SeverityBand {
    if score <= 0.0 {
        SeverityBand::None
    } else if score < MEDIUM_FROM {
        SeverityBand::Low
    } else if score < HIGH_FROM {
        SeverityBand::Medium
    } else if score < CRITICAL_FROM {
        SeverityBand::High
    } else {
        SeverityBand::Critical
    }
}

fn weight(metrics: &BTreeMap<&str, &str>, name: &str, table: &[(&str, f64)]) -> Option<f64> {
    let value = metrics.get(name)?;
    table.iter().find(|(key, _)| key == value).map(|(_, weight)| *weight)
}

fn round_up(value: f64) -> f64 {
    let scaled = (value * ROUNDING_SCALE).round() as i64;
    if scaled % ROUNDING_STEP == 0 {
        scaled as f64 / ROUNDING_SCALE
    } else {
        (scaled / ROUNDING_STEP + 1) as f64 / SCORE_STEPS
    }
}

fn cvss3_score(vector: &str) -> Option<f64> {
    let body = CVSS3_PREFIXES.iter().find_map(|prefix| vector.strip_prefix(prefix))?;
    let mut metrics: BTreeMap<&str, &str> = BTreeMap::new();
    for (name, value) in body.split('/').filter_map(|pair| pair.split_once(':')) {
        if metrics.insert(name, value).is_some() {
            return None;
        }
    }
    let changed = match *metrics.get("S")? {
        "C" => true,
        "U" => false,
        _ => return None,
    };
    let confidentiality = weight(&metrics, "C", &IMPACT_WEIGHTS)?;
    let integrity = weight(&metrics, "I", &IMPACT_WEIGHTS)?;
    let availability = weight(&metrics, "A", &IMPACT_WEIGHTS)?;
    let attack_vector = weight(&metrics, "AV", &ATTACK_VECTOR_WEIGHTS)?;
    let complexity = weight(&metrics, "AC", &COMPLEXITY_WEIGHTS)?;
    let privileges = if changed {
        weight(&metrics, "PR", &CHANGED_PRIVILEGE_WEIGHTS)?
    } else {
        weight(&metrics, "PR", &UNCHANGED_PRIVILEGE_WEIGHTS)?
    };
    let interaction = weight(&metrics, "UI", &INTERACTION_WEIGHTS)?;
    let base = 1.0 - (1.0 - confidentiality) * (1.0 - integrity) * (1.0 - availability);
    let impact = if changed {
        CHANGED_IMPACT_FACTOR * (base - CHANGED_IMPACT_OFFSET)
            - CHANGED_IMPACT_SUBTRACT * (base - CHANGED_IMPACT_BASE).powi(CHANGED_IMPACT_POWER)
    } else {
        UNCHANGED_IMPACT_FACTOR * base
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let exploitability =
        EXPLOITABILITY_FACTOR * attack_vector * complexity * privileges * interaction;
    let total = impact + exploitability;
    let scaled = if changed { CHANGED_SCOPE_FACTOR * total } else { total };
    Some(round_up(scaled.min(MAX_SCORE)))
}
