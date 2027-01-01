use std::collections::HashMap;
use std::ops::Range;
use std::time::SystemTime;

use gitvane_core::dependency_local::{
    DependencyChange, DependencyDiffSummary, DependencyReleaseRow, same_package,
};
use gitvane_core::dependency_policy::{UpdateKind, change_update_kind, compare_versions};
use shared_types::{
    AdvisoryFreshness, DependencyInsight, DependencyInsightStatus, LicenseConcern,
    PackageLicenseConcern, SourceSpan,
};

use super::dependency_insights::{
    NO_KNOWN_PROBLEM_STATUS, advisory_cards, advisory_passage, insight_state, licence_label,
    only_unmaintained,
};
use super::dependency_policy_form::AdvisoryCardView;
use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::insights::epoch_day;
use crate::model::times::day_label;

const TOKEN_QUOTES: [char; 2] = ['"', '\''];
const REQUIREMENT_OPERATORS: [char; 6] = ['=', '^', '~', '>', '<', ' '];
const SOURCE_POSITION_BASE: u32 = 1;
const KEY_SEPARATOR: &str = ":";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineToken {
    pub range: Range<usize>,
    pub tone: BadgeTone,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvisoryVerdict {
    Clean { since: Option<String> },
    Affected(Vec<AdvisoryCardView>),
    Unchecked(::texts::Text),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardMisfit {
    pub before: Option<String>,
    pub after: String,
    pub concern: LicenseConcern,
}

#[derive(Debug, Default)]
pub struct TokenReleases {
    pub rows: Vec<DependencyReleaseRow>,
    pub license_concerns: Vec<PackageLicenseConcern>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyCardView {
    pub name: String,
    pub ecosystem: &'static str,
    pub manifest: Option<String>,
    pub from: Option<String>,
    pub version: String,
    pub step: Option<(::texts::Text, BadgeTone)>,
    pub locked: Option<String>,
    pub fixes: Vec<String>,
    pub verdict: AdvisoryVerdict,
    pub licence: Option<String>,
    pub misfit: Option<CardMisfit>,
    pub released: Option<String>,
}

fn bare(version: &str) -> &str {
    version.trim_start_matches(REQUIREMENT_OPERATORS)
}

fn version_in(insight: &DependencyInsight, locked: bool) -> Option<&str> {
    match locked {
        true => insight.resolved.as_ref().map(|resolved| resolved.version.as_str()),
        false => Some(insight.declared.raw.as_str()),
    }
}

fn step(from: &str, to: &str) -> Option<(::texts::Text, BadgeTone)> {
    let (from, to) = (bare(from), bare(to));
    let kind = change_update_kind(from, to)?;
    Some(match (compare_versions(from, to), kind) {
        (std::cmp::Ordering::Greater, _) => (copy::DEPENDENCY_CARD_STEP_BACK, BadgeTone::Warning),
        (_, UpdateKind::Major) => (copy::DEPENDENCY_CARD_STEP_MAJOR, BadgeTone::Warning),
        (_, UpdateKind::Minor) => (copy::DEPENDENCY_CARD_STEP_MINOR, BadgeTone::Neutral),
        (_, UpdateKind::Patch) => (copy::COMMON_PATCH, BadgeTone::Neutral),
    })
}

fn fixed_lines(change: &DependencyChange) -> Vec<String> {
    let line = |identifier: &shared_types::AdvisoryIdentifier| {
        let named = change
            .before
            .findings
            .iter()
            .find(|finding| identifier.matches(&finding.identifier.primary));
        match named {
            Some(finding) => copy::dependency_named_line(
                &identifier.primary,
                [advisory_passage(&finding.summary)],
            ),
            None => identifier.primary.clone(),
        }
    };
    change.fixed.iter().map(line).collect()
}

fn unchecked_reason(insight: &DependencyInsight, offline: bool) -> ::texts::Text {
    let freshness = insight.provenance.freshness;
    match (insight.status, freshness) {
        (DependencyInsightStatus::Unsupported, _) => copy::DEPENDENCY_STATUS_UNSUPPORTED,
        (DependencyInsightStatus::Failed, _) => copy::DEPENDENCY_FAILED,
        _ if !insight.identity.ecosystem.has_public_data() => copy::DEPENDENCY_CARD_REASON_PACKAGE,
        (DependencyInsightStatus::Stale, _) | (_, AdvisoryFreshness::Stale) => {
            copy::DEPENDENCY_STATUS_STALE
        }
        (_, AdvisoryFreshness::Absent) if offline => copy::DEPENDENCY_CARD_REASON_OFFLINE,
        (_, AdvisoryFreshness::Absent) => copy::DEPENDENCY_STATUS_ABSENT,
        (_, AdvisoryFreshness::Invalid) => copy::DEPENDENCY_STATUS_INVALID,
        (_, AdvisoryFreshness::Fresh) if insight.resolved.is_none() => {
            copy::DEPENDENCY_CARD_REASON_VERSION
        }
        (_, AdvisoryFreshness::Fresh) => copy::DEPENDENCY_CARD_REASON_PACKAGE,
    }
}

fn advisory_verdict(insight: &DependencyInsight, offline: bool) -> AdvisoryVerdict {
    let cards = advisory_cards(insight);
    if !cards.is_empty() {
        return AdvisoryVerdict::Affected(cards);
    }
    if insight_state(insight.status, insight.provenance.freshness) != NO_KNOWN_PROBLEM_STATUS {
        return AdvisoryVerdict::Unchecked(unchecked_reason(insight, offline));
    }
    let fetched = insight.provenance.fetched_at_millis;
    AdvisoryVerdict::Clean { since: fetched.and_then(|millis| day_label(millis, &chrono::Local)) }
}

struct CardContext<'a> {
    path: &'a str,
    released: &'a TokenReleases,
    offline: bool,
    today: i64,
    concerns: &'a [PackageLicenseConcern],
}

impl CardContext<'_> {
    fn card(
        &self,
        current: &DependencyInsight,
        change: Option<&DependencyChange>,
        locked: bool,
    ) -> Option<DependencyCardView> {
        let resolved = current.resolved.as_ref().map(|resolved| resolved.version.as_str());
        let version = version_in(current, locked)?;
        let changed = change.and_then(|change| {
            let from = version_in(&change.before, locked).filter(|from| *from != version)?;
            Some((from.to_owned(), change))
        });
        let (from, fixes, before) = match changed {
            Some((from, change)) => {
                let before = change.before.releases.license.as_ref();
                (Some(from), fixed_lines(change), before)
            }
            None => (None, Vec::new(), None),
        };
        let fetched = self.released.rows.iter().find(|fetched| {
            fetched.identity == current.identity
                && Some(fetched.resolved_version.as_str()) == resolved
        });
        let day = current
            .releases
            .release_days
            .get(bare(version))
            .or_else(|| fetched.and_then(|fetched| fetched.release_days.get(bare(version))));
        let manifest = &current.identity.manifest_path;
        let known = resolved.and_then(|version| {
            self.concerns
                .iter()
                .chain(&self.released.license_concerns)
                .find(|known| known.identity == current.identity && known.version == version)
        });
        let license = current
            .releases
            .license
            .as_ref()
            .or_else(|| fetched.and_then(|fetched| fetched.license.as_ref()));
        let misfit = license.zip(known.filter(|known| known.concern.does_not_fit())).map(
            |(after, known)| {
                let before = before.filter(|before| *before != after).cloned();
                CardMisfit { before, after: after.clone(), concern: known.concern.clone() }
            },
        );
        let licence = match (license, before.zip(from.as_deref())) {
            (None, Some((before, from))) => {
                Some(copy::dependency_card_licence_earlier(before.clone(), from))
            }
            _ => licence_label(license.map(String::as_str), known.map(|known| &known.concern))
                .or_else(|| {
                    license.map(|licence| {
                        if before == Some(licence) {
                            copy::dependency_card_licence_unchanged(licence.clone())
                        } else {
                            licence.clone()
                        }
                    })
                }),
        };
        Some(DependencyCardView {
            misfit,
            name: current.identity.name.clone(),
            ecosystem: copy::ecosystem_label(current.identity.ecosystem),
            manifest: (manifest != self.path).then(|| manifest.clone()),
            step: from.as_deref().and_then(|from| step(from, version)),
            from,
            version: version.to_owned(),
            locked: resolved
                .filter(|resolved| !locked && *resolved != bare(version))
                .map(str::to_owned),
            fixes,
            verdict: advisory_verdict(current, self.offline),
            licence,
            released: day.map(|day| copy::dependency_age_ago((self.today - day).max(0))),
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TokenPointer<'a> {
    Over(Option<&'a str>),
    Left(u32),
}

#[derive(Debug)]
struct TokenSite {
    start: usize,
    len: usize,
    expected: String,
    key: String,
    tone: BadgeTone,
}

#[derive(Debug, Default)]
pub struct DependencyTokens {
    path: String,
    sites: HashMap<u32, Vec<TokenSite>>,
    cards: HashMap<String, DependencyCardView>,
    hovered: Option<String>,
}

fn token_range(text: &str, site: &TokenSite) -> Option<Range<usize>> {
    let slice = text.get(site.start..site.start.checked_add(site.len)?)?;
    let inner = slice.trim_matches(TOKEN_QUOTES);
    if inner != site.expected {
        return None;
    }
    let lead = slice.len() - slice.trim_start_matches(TOKEN_QUOTES).len();
    Some(site.start + lead..site.start + lead + inner.len())
}

fn in_line_start(span: &SourceSpan) -> Option<usize> {
    usize::try_from(span.column.checked_sub(SOURCE_POSITION_BASE)?).ok()
}

impl DependencyTokens {
    pub fn build(
        path: &str,
        insights: &[DependencyInsight],
        released: &TokenReleases,
        summary: Option<&DependencyDiffSummary>,
        concerns: Option<&Vec<PackageLicenseConcern>>,
    ) -> Self {
        let mut tokens = Self { path: path.to_owned(), ..Self::default() };
        let context = CardContext {
            path,
            released,
            offline: summary.is_some_and(|summary| summary.offline),
            today: epoch_day(SystemTime::now()),
            concerns: concerns.map_or(&[], Vec::as_slice),
        };
        for insight in insights {
            let change = summary
                .into_iter()
                .flat_map(|summary| &summary.changes)
                .find(|change| same_package(&change.before, insight));
            let tone = if only_unmaintained(&insight.findings) {
                BadgeTone::Info
            } else {
                insight_state(insight.status, insight.provenance.freshness).tone
            };
            let declared = (insight.identity.manifest_path == path).then_some((
                insight.declared.span,
                insight.declared.raw.as_str(),
                false,
            ));
            let resolved = insight
                .resolved
                .as_ref()
                .filter(|resolved| resolved.lockfile_path == path)
                .map(|resolved| (resolved.span, resolved.version.as_str(), true));
            for (span, expected, locked) in declared.into_iter().chain(resolved) {
                if let Some((span, card)) = span.zip(context.card(insight, change, locked)) {
                    tokens.add(&span, expected, tone, card);
                }
            }
        }
        tokens
    }

    fn add(
        &mut self,
        span: &SourceSpan,
        expected: &str,
        tone: BadgeTone,
        card: DependencyCardView,
    ) {
        let (Some(start), Some(len)) =
            (in_line_start(span), span.byte_end.checked_sub(span.byte_start))
        else {
            return;
        };
        let key = format!("{}{KEY_SEPARATOR}{start}", span.line);
        self.cards.insert(key.clone(), card);
        self.sites.entry(span.line).or_default().push(TokenSite {
            start,
            len: len as usize,
            expected: expected.to_owned(),
            key,
            tone,
        });
    }

    pub fn line_tokens(&self, path: &str, new_lineno: Option<u32>, text: &str) -> Vec<LineToken> {
        let Some(sites) = new_lineno.filter(|_| self.path == path).and_then(|n| self.sites.get(&n))
        else {
            return Vec::new();
        };
        let mut tokens: Vec<LineToken> = sites
            .iter()
            .filter_map(|site| {
                let range = token_range(text, site)?;
                Some(LineToken { range, tone: site.tone, key: site.key.clone() })
            })
            .collect();
        tokens.sort_by_key(|token| token.range.start);
        tokens
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn card(&self, key: &str) -> Option<&DependencyCardView> {
        self.cards.get(key)
    }

    pub fn pointer(&mut self, pointer: TokenPointer) -> Option<(String, bool)> {
        match pointer {
            TokenPointer::Over(key) if self.hovered.as_deref() == key => None,
            TokenPointer::Over(Some(entered)) => {
                self.hovered = Some(entered.to_owned());
                Some((entered.to_owned(), true))
            }
            TokenPointer::Over(None) => self.hovered.take().map(|left| (left, false)),
            TokenPointer::Left(line) => {
                let prefix = format!("{line}:");
                if !self.hovered.as_deref()?.starts_with(&prefix) {
                    return None;
                }
                self.hovered.take().map(|left| (left, false))
            }
        }
    }

    pub fn clear_hover(&mut self) {
        self.hovered = None;
    }
}
