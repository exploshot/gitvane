use std::collections::HashMap;
use std::ops::Range;

use gitvane_core::dependency_local::DependencyReleaseRow;
use shared_types::{DependencyInsight, ReleaseState, SourceSpan};

use super::dependency_insights::{
    DependencyDetailRowView, DependencyStatus, detail_row, insight_state,
};
use crate::atoms::BadgeTone;
use crate::copy;

const TOKEN_QUOTES: [char; 2] = ['"', '\''];
const SOURCE_POSITION_BASE: u32 = 1;
const KEY_SEPARATOR: &str = ":";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineToken {
    pub range: Range<usize>,
    pub tone: BadgeTone,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyCardView {
    pub manifest: String,
    pub ecosystem: String,
    pub status: DependencyStatus,
    pub row: DependencyDetailRowView,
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
        released: &[DependencyReleaseRow],
    ) -> Self {
        let mut tokens = Self { path: path.to_owned(), ..Self::default() };
        for insight in insights {
            let status = insight_state(insight.status, insight.provenance.freshness);
            let mut row = detail_row(insight);
            let latest = insight
                .resolved
                .as_ref()
                .filter(|_| insight.releases.state != ReleaseState::Known)
                .and_then(|resolved| {
                    released.iter().find(|fetched| {
                        fetched.identity == insight.identity
                            && fetched.resolved_version == resolved.version
                    })
                });
            if let Some(fetched) = latest {
                row.release =
                    copy::dependency_release(fetched.wanted.as_deref(), Some(&fetched.latest));
            }
            let card = DependencyCardView {
                manifest: insight.identity.manifest_path.clone(),
                ecosystem: insight.identity.ecosystem.name().to_owned(),
                status,
                row,
            };
            let declared = (insight.identity.manifest_path == path)
                .then_some((insight.declared.span, insight.declared.raw.as_str()));
            let resolved = insight
                .resolved
                .as_ref()
                .filter(|resolved| resolved.lockfile_path == path)
                .map(|resolved| (resolved.span, resolved.version.as_str()));
            for (span, expected) in declared.into_iter().chain(resolved) {
                if let Some(span) = span {
                    tokens.add(&span, expected, card.status.tone, &card);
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
        card: &DependencyCardView,
    ) {
        let (Some(start), Some(len)) =
            (in_line_start(span), span.byte_end.checked_sub(span.byte_start))
        else {
            return;
        };
        let key = format!("{}{KEY_SEPARATOR}{start}", span.line);
        self.cards.insert(key.clone(), card.clone());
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
