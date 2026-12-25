use std::cell::Cell;
use std::fmt;

use serde::de::{self, DeserializeSeed, EnumAccess, SeqAccess, VariantAccess, Visitor};
use shared_errors::{Error, Result};

pub const PR_QUERY_MAX_DEPTH: usize = 8;
pub const PR_QUERY_MAX_CLAUSES: usize = 64;
pub const PR_QUERY_MAX_TEXT_BYTES: usize = 4_096;
pub const PR_QUERY_MAX_LABEL_BYTES: usize = 256;
pub const PR_QUERY_EMPTY_GROUP: &str = "pull request query group needs at least one clause";

pub fn repository_matches_pattern(display_name: &str, pattern: &str) -> bool {
    display_name.to_lowercase().contains(&pattern.to_lowercase())
}

const ROOT_DEPTH: usize = 1;
const TOO_DEEP: &str = "pull request query nesting exceeds its budget";
const TOO_MANY_CLAUSES: &str = "pull request query clause count exceeds its budget";
const EMPTY_TEXT: &str = "pull request query text must not be empty";
const OVERSIZED_TEXT: &str = "pull request query text exceeds its stored budget";
const CONTROL_TEXT: &str = "pull request query text must not contain control characters";
const EMPTY_RANGE: &str = "pull request query range needs at least one bound";
const INVERTED_RANGE: &str = "pull request query range minimum exceeds its maximum";
const ENCODE_FAILURE: &str = "pull request query could not be encoded";
const DECODE_FAILURE: &str = "pull request query could not be decoded";
const UNHANDLED_VARIANT: &str = "pull request query clause kind has no decoder";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrQueryState {
    Open,
    Merged,
    Closed,
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrQueryReview {
    None,
    Required,
    Approved,
    ChangesRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrQueryRange {
    pub min: Option<i64>,
    pub max: Option<i64>,
}

impl PrQueryRange {
    pub fn validated(&self) -> Result<()> {
        match (self.min, self.max) {
            (None, None) => Err(Error::Validation { reason: EMPTY_RANGE.to_string() }),
            (Some(min), Some(max)) if min > max => {
                Err(Error::Validation { reason: INVERTED_RANGE.to_string() })
            }
            _ => Ok(()),
        }
    }

    pub fn contains(&self, value: i64) -> bool {
        self.min.is_none_or(|min| value >= min) && self.max.is_none_or(|max| value <= max)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrQueryRangeField {
    Created,
    Updated,
    Merged,
    Closed,
    Comments,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum PrQuery {
    And(Vec<PrQuery>),
    Or(Vec<PrQuery>),
    Not(Box<PrQuery>),
    Author(String),
    State(PrQueryState),
    Label(String),
    RepoPattern(String),
    RepoIdEquals(String),
    TitleContains(String),
    HeadOidEquals(String),
    Assignee(String),
    ReviewRequested(String),
    TeamReviewRequested(String),
    CiStatus(String),
    HasConflict(bool),
    IsStacked(bool),
    IsDraft(bool),
    StackedOnMyBranches(String),
    HeadBranch(String),
    BaseBranch(String),
    ReviewedBy(String),
    ApprovedBy(String),
    Involves(String),
    Review(PrQueryReview),
    HasAssignee(bool),
    HasLabel(bool),
    Created(PrQueryRange),
    Updated(PrQueryRange),
    Merged(PrQueryRange),
    Closed(PrQueryRange),
    Comments(PrQueryRange),
    Anything,
}

#[derive(serde::Deserialize)]
#[serde(field_identifier, rename_all = "camelCase")]
enum PrQueryVariant {
    And,
    Or,
    Not,
    Author,
    State,
    Label,
    RepoPattern,
    RepoIdEquals,
    TitleContains,
    HeadOidEquals,
    Assignee,
    ReviewRequested,
    TeamReviewRequested,
    CiStatus,
    HasConflict,
    IsStacked,
    IsDraft,
    StackedOnMyBranches,
    HeadBranch,
    BaseBranch,
    ReviewedBy,
    ApprovedBy,
    Involves,
    Review,
    HasAssignee,
    HasLabel,
    Created,
    Updated,
    Merged,
    Closed,
    Comments,
    Anything,
}

const PR_QUERY_VARIANTS: &[&str] = &[
    "and",
    "or",
    "not",
    "author",
    "state",
    "label",
    "repoPattern",
    "repoIdEquals",
    "titleContains",
    "headOidEquals",
    "assignee",
    "reviewRequested",
    "teamReviewRequested",
    "ciStatus",
    "hasConflict",
    "isStacked",
    "isDraft",
    "stackedOnMyBranches",
    "headBranch",
    "baseBranch",
    "reviewedBy",
    "approvedBy",
    "involves",
    "review",
    "hasAssignee",
    "hasLabel",
    "created",
    "updated",
    "merged",
    "closed",
    "comments",
    "anything",
];

struct PrQuerySeed<'a> {
    clauses: &'a Cell<usize>,
    depth: usize,
}

impl<'de> serde::Deserialize<'de> for PrQuery {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let clauses = Cell::new(0);
        PrQuerySeed { clauses: &clauses, depth: ROOT_DEPTH }.deserialize(deserializer)
    }
}

impl<'de> DeserializeSeed<'de> for PrQuerySeed<'_> {
    type Value = PrQuery;

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        if self.depth > PR_QUERY_MAX_DEPTH {
            return Err(de::Error::custom(TOO_DEEP));
        }
        if self.clauses.get() >= PR_QUERY_MAX_CLAUSES {
            return Err(de::Error::custom(TOO_MANY_CLAUSES));
        }
        self.clauses.set(self.clauses.get() + 1);
        deserializer.deserialize_enum(
            "PrQuery",
            PR_QUERY_VARIANTS,
            PrQueryVisitor { clauses: self.clauses, depth: self.depth },
        )
    }
}

struct PrQueryVisitor<'a> {
    clauses: &'a Cell<usize>,
    depth: usize,
}

impl<'de> Visitor<'de> for PrQueryVisitor<'_> {
    type Value = PrQuery;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a pull request query clause")
    }

    fn visit_enum<A>(self, data: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: EnumAccess<'de>,
    {
        let (variant, access) = data.variant::<PrQueryVariant>()?;
        let child = PrQuerySeed { clauses: self.clauses, depth: self.depth + 1 };
        match variant {
            PrQueryVariant::And => {
                access.newtype_variant_seed(PrQueryGroupSeed { child }).map(PrQuery::And)
            }
            PrQueryVariant::Or => {
                access.newtype_variant_seed(PrQueryGroupSeed { child }).map(PrQuery::Or)
            }
            PrQueryVariant::Not => {
                access.newtype_variant_seed(child).map(|query| PrQuery::Not(Box::new(query)))
            }
            PrQueryVariant::Anything => access.unit_variant().map(|()| PrQuery::Anything),
            PrQueryVariant::State => access.newtype_variant().map(PrQuery::State),
            PrQueryVariant::HasConflict => access.newtype_variant().map(PrQuery::HasConflict),
            PrQueryVariant::IsStacked => access.newtype_variant().map(PrQuery::IsStacked),
            PrQueryVariant::IsDraft => access.newtype_variant().map(PrQuery::IsDraft),
            PrQueryVariant::Review => access.newtype_variant().map(PrQuery::Review),
            PrQueryVariant::HasAssignee => access.newtype_variant().map(PrQuery::HasAssignee),
            PrQueryVariant::HasLabel => access.newtype_variant().map(PrQuery::HasLabel),
            PrQueryVariant::Created => bounded_range(access).map(PrQuery::Created),
            PrQueryVariant::Updated => bounded_range(access).map(PrQuery::Updated),
            PrQueryVariant::Merged => bounded_range(access).map(PrQuery::Merged),
            PrQueryVariant::Closed => bounded_range(access).map(PrQuery::Closed),
            PrQueryVariant::Comments => bounded_range(access).map(PrQuery::Comments),
            text => {
                let (make, budget) =
                    text_clause(text).ok_or_else(|| de::Error::custom(UNHANDLED_VARIANT))?;
                bounded_text(access, budget).map(make)
            }
        }
    }
}

type TextClause = fn(String) -> PrQuery;

fn sized(make: TextClause, budget: usize) -> Option<(TextClause, usize)> {
    Some((make, budget))
}

fn text_clause(variant: PrQueryVariant) -> Option<(TextClause, usize)> {
    let text = PR_QUERY_MAX_TEXT_BYTES;
    match variant {
        PrQueryVariant::Label => sized(PrQuery::Label, PR_QUERY_MAX_LABEL_BYTES),
        PrQueryVariant::Author => sized(PrQuery::Author, text),
        PrQueryVariant::RepoPattern => sized(PrQuery::RepoPattern, text),
        PrQueryVariant::RepoIdEquals => sized(PrQuery::RepoIdEquals, text),
        PrQueryVariant::TitleContains => sized(PrQuery::TitleContains, text),
        PrQueryVariant::HeadOidEquals => sized(PrQuery::HeadOidEquals, text),
        PrQueryVariant::Assignee => sized(PrQuery::Assignee, text),
        PrQueryVariant::ReviewRequested => sized(PrQuery::ReviewRequested, text),
        PrQueryVariant::TeamReviewRequested => sized(PrQuery::TeamReviewRequested, text),
        PrQueryVariant::CiStatus => sized(PrQuery::CiStatus, text),
        PrQueryVariant::StackedOnMyBranches => sized(PrQuery::StackedOnMyBranches, text),
        PrQueryVariant::HeadBranch => sized(PrQuery::HeadBranch, text),
        PrQueryVariant::BaseBranch => sized(PrQuery::BaseBranch, text),
        PrQueryVariant::ReviewedBy => sized(PrQuery::ReviewedBy, text),
        PrQueryVariant::ApprovedBy => sized(PrQuery::ApprovedBy, text),
        PrQueryVariant::Involves => sized(PrQuery::Involves, text),
        _ => None,
    }
}

fn bounded_text<'de, A>(access: A, budget: usize) -> std::result::Result<String, A::Error>
where
    A: VariantAccess<'de>,
{
    access.newtype_variant_seed(PrQueryTextSeed { budget })
}

fn bounded_range<'de, A>(access: A) -> std::result::Result<PrQueryRange, A::Error>
where
    A: VariantAccess<'de>,
{
    let range: PrQueryRange = access.newtype_variant()?;
    range.validated().map_err(de::Error::custom)?;
    Ok(range)
}

struct PrQueryGroupSeed<'a> {
    child: PrQuerySeed<'a>,
}

impl<'de> DeserializeSeed<'de> for PrQueryGroupSeed<'_> {
    type Value = Vec<PrQuery>;

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_seq(PrQueryGroupVisitor { child: self.child })
    }
}

struct PrQueryGroupVisitor<'a> {
    child: PrQuerySeed<'a>,
}

impl<'de> Visitor<'de> for PrQueryGroupVisitor<'_> {
    type Value = Vec<PrQuery>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a nonempty pull request query group")
    }

    fn visit_seq<A>(self, mut sequence: A) -> std::result::Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut clauses = Vec::new();
        while let Some(clause) = sequence.next_element_seed(PrQuerySeed {
            clauses: self.child.clauses,
            depth: self.child.depth,
        })? {
            clauses.push(clause);
        }
        if clauses.is_empty() {
            return Err(de::Error::custom(PR_QUERY_EMPTY_GROUP));
        }
        Ok(clauses)
    }
}

struct PrQueryTextSeed {
    budget: usize,
}

impl<'de> DeserializeSeed<'de> for PrQueryTextSeed {
    type Value = String;

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_str(PrQueryTextVisitor { budget: self.budget })
    }
}

struct PrQueryTextVisitor {
    budget: usize,
}

impl<'de> Visitor<'de> for PrQueryTextVisitor {
    type Value = String;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("bounded pull request query text")
    }

    fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        validate_text(value, self.budget).map_err(E::custom)?;
        Ok(value.to_owned())
    }

    fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E>
    where
        E: de::Error,
    {
        validate_text(&value, self.budget).map_err(E::custom)?;
        Ok(value)
    }
}

impl PrQuery {
    pub fn ranged(&self) -> Option<(PrQueryRangeField, &PrQueryRange)> {
        match self {
            Self::Created(range) => Some((PrQueryRangeField::Created, range)),
            Self::Updated(range) => Some((PrQueryRangeField::Updated, range)),
            Self::Merged(range) => Some((PrQueryRangeField::Merged, range)),
            Self::Closed(range) => Some((PrQueryRangeField::Closed, range)),
            Self::Comments(range) => Some((PrQueryRangeField::Comments, range)),
            _ => None,
        }
    }

    pub fn validated(&self) -> Result<()> {
        let mut clauses = 0usize;
        self.walk(ROOT_DEPTH, &mut clauses)
    }

    pub fn to_validated_json(&self) -> Result<String> {
        self.validated()?;
        serde_json::to_string(self)
            .map_err(|error| Error::Validation { reason: format!("{ENCODE_FAILURE}: {error}") })
    }

    pub fn from_validated_json(raw: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(raw)
            .map_err(|error| Error::Validation { reason: format!("{DECODE_FAILURE}: {error}") })?;
        parsed.validated()?;
        Ok(parsed)
    }

    fn walk(&self, depth: usize, clauses: &mut usize) -> Result<()> {
        if depth > PR_QUERY_MAX_DEPTH {
            return Err(Error::Validation { reason: TOO_DEEP.to_string() });
        }
        *clauses += 1;
        if *clauses > PR_QUERY_MAX_CLAUSES {
            return Err(Error::Validation { reason: TOO_MANY_CLAUSES.to_string() });
        }
        match self {
            Self::And(group) | Self::Or(group) => {
                if group.is_empty() {
                    return Err(Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() });
                }
                for clause in group {
                    clause.walk(depth + 1, clauses)?;
                }
                Ok(())
            }
            Self::Not(clause) => clause.walk(depth + 1, clauses),
            Self::Anything
            | Self::State(_)
            | Self::HasConflict(_)
            | Self::IsStacked(_)
            | Self::IsDraft(_)
            | Self::HasAssignee(_)
            | Self::HasLabel(_)
            | Self::Review(_) => Ok(()),
            Self::Created(range)
            | Self::Updated(range)
            | Self::Merged(range)
            | Self::Closed(range)
            | Self::Comments(range) => range.validated(),
            Self::Label(text) => validate_text(text, PR_QUERY_MAX_LABEL_BYTES),
            Self::Author(text)
            | Self::RepoPattern(text)
            | Self::RepoIdEquals(text)
            | Self::TitleContains(text)
            | Self::HeadOidEquals(text)
            | Self::Assignee(text)
            | Self::ReviewRequested(text)
            | Self::TeamReviewRequested(text)
            | Self::CiStatus(text)
            | Self::StackedOnMyBranches(text)
            | Self::HeadBranch(text)
            | Self::BaseBranch(text)
            | Self::ReviewedBy(text)
            | Self::ApprovedBy(text)
            | Self::Involves(text) => validate_text(text, PR_QUERY_MAX_TEXT_BYTES),
        }
    }
}

fn validate_text(value: &str, budget: usize) -> Result<()> {
    if value.is_empty() {
        return Err(Error::Validation { reason: EMPTY_TEXT.to_string() });
    }
    if value.len() > budget {
        return Err(Error::Validation {
            reason: format!("{OVERSIZED_TEXT}: {} exceeds {budget}", value.len()),
        });
    }
    if value.chars().any(char::is_control) {
        return Err(Error::Validation { reason: CONTROL_TEXT.to_string() });
    }
    Ok(())
}
