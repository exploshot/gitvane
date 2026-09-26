use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

use git2::{ObjectType, Oid};
use shared_errors::{Error, Result, StructuralIdentityRejection};

use crate::structural_parse::{
    language_for_path, BlobSide, ParsedBlob, ParsedTriplet, StructuralLanguage,
    MAX_STRUCTURAL_BLOB_BYTES, MAX_STRUCTURAL_NODES,
};
use crate::validation::is_canonical_oid_hex;

pub const REGION_IDENTITY_VERSION: u32 = 1;
pub const MAX_REGION_PATH_BYTES: usize = 4096;

const PATH_SEPARATOR: char = '/';
const WINDOWS_SEPARATOR: char = '\\';
const CURRENT_SEGMENT: &str = ".";
const PARENT_SEGMENT: &str = "..";
const GIT_DIRECTORY: &str = ".git";
const LINE_FEED: u8 = b'\n';
const NAME_FIELD: &str = "name";
const JSON_KEY_FIELD: &str = "key";
const IMPL_TYPE_FIELD: &str = "type";
const IMPL_TRAIT_FIELD: &str = "trait";
const IMPL_TRAIT_SEPARATOR: &str = " for ";
const NAME_WORD_SEPARATOR: &str = " ";
const RUST_IMPL_KIND: &str = "impl_item";
const JSON_PAIR_KIND: &str = "pair";
const UTF8_CONTINUATION_MASK: u8 = 0b1100_0000;
const UTF8_CONTINUATION_TAG: u8 = 0b1000_0000;

const RUST_NAMED_ENTITIES: &[&str] = &[
    "function_item",
    "function_signature_item",
    "struct_item",
    "enum_item",
    "union_item",
    "trait_item",
    "type_item",
    "const_item",
    "static_item",
    "mod_item",
    "macro_definition",
    "enum_variant",
    "field_declaration",
    "associated_type",
];

const TYPESCRIPT_NAMED_ENTITIES: &[&str] = &[
    "function_declaration",
    "generator_function_declaration",
    "function_signature",
    "class_declaration",
    "abstract_class_declaration",
    "interface_declaration",
    "type_alias_declaration",
    "enum_declaration",
    "internal_module",
    "module",
    "method_definition",
    "method_signature",
    "abstract_method_signature",
    "public_field_definition",
    "property_signature",
    "variable_declarator",
    "enum_assignment",
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepositoryPath(String);

impl RepositoryPath {
    pub fn from_path(path: &Path) -> Result<Self> {
        let text =
            path.to_str().ok_or_else(|| rejected(StructuralIdentityRejection::PathInvalid))?;
        Self::parse(text)
    }

    pub fn parse(path: &str) -> Result<Self> {
        let malformed = path.is_empty()
            || path.len() > MAX_REGION_PATH_BYTES
            || path
                .chars()
                .any(|character| character.is_control() || character == WINDOWS_SEPARATOR)
            || path.starts_with(PATH_SEPARATOR)
            || path.as_bytes().get(1) == Some(&b':')
            || path.split(PATH_SEPARATOR).any(|segment| {
                segment.is_empty()
                    || segment == CURRENT_SEGMENT
                    || segment == PARENT_SEGMENT
                    || segment.eq_ignore_ascii_case(GIT_DIRECTORY)
            });
        if malformed {
            return Err(rejected(StructuralIdentityRejection::PathInvalid));
        }
        Ok(Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobOid(String);

impl BlobOid {
    pub fn parse(hex: &str) -> Result<Self> {
        if !is_canonical_oid_hex(hex) {
            return Err(rejected(StructuralIdentityRejection::BlobOidInvalid));
        }
        Ok(Self(hex.to_owned()))
    }

    pub fn of_source(source: &[u8]) -> Result<Self> {
        let oid = Oid::hash_object(ObjectType::Blob, source).map_err(|error| Error::Git {
            operation: "hash_region_blob",
            detail: error.to_string(),
        })?;
        Self::parse(&oid.to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ByteSpan {
    start: usize,
    end: usize,
}

impl ByteSpan {
    pub fn new(start: usize, end: usize) -> Result<Self> {
        if end < start {
            return Err(rejected(StructuralIdentityRejection::ByteSpanInvalid));
        }
        Ok(Self { start, end })
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn end(&self) -> usize {
        self.end
    }

    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    fn contains(&self, other: &ByteSpan) -> bool {
        self.start <= other.start && other.end <= self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineSpan {
    first: u32,
    last: u32,
}

impl LineSpan {
    pub fn new(first: u32, last: u32) -> Result<Self> {
        if first == 0 || last == 0 {
            return Err(rejected(StructuralIdentityRejection::LineSpanUnnumbered));
        }
        if last < first {
            return Err(rejected(StructuralIdentityRejection::LineSpanInverted));
        }
        Ok(Self { first, last })
    }

    pub fn first(&self) -> u32 {
        self.first
    }

    pub fn last(&self) -> u32 {
        self.last
    }

    pub fn contains(&self, other: &LineSpan) -> bool {
        self.first <= other.first && other.last <= self.last
    }

    pub fn intersects(&self, other: &LineSpan) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopeSegment {
    kind: String,
    name: String,
}

impl ScopeSegment {
    pub fn new(kind: &str, name: &str) -> Result<Self> {
        validate_kind(kind)?;
        Ok(Self { kind: kind.to_owned(), name: name.to_owned() })
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityKey {
    scope: Vec<ScopeSegment>,
    kind: String,
    name: String,
}

impl EntityKey {
    pub fn new(scope: Vec<ScopeSegment>, kind: &str, name: &str) -> Result<Self> {
        validate_kind(kind)?;
        Ok(Self { scope, kind: kind.to_owned(), name: name.to_owned() })
    }

    pub fn scope(&self) -> &[ScopeSegment] {
        &self.scope
    }

    pub fn kind(&self) -> &str {
        &self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn nested_scope(&self) -> Vec<ScopeSegment> {
        let mut scope = self.scope.clone();
        scope.push(ScopeSegment { kind: self.kind.clone(), name: self.name.clone() });
        scope
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BaseEntityId(u32);

impl BaseEntityId {
    pub fn ordinal(&self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineRangeReason {
    Unstructured,
    NoEnclosingEntity,
    AmbiguousEntity,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RegionAnchor {
    Entity { key: EntityKey, base_entity: Option<BaseEntityId> },
    LineRange(LineRangeReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionIdentity {
    version: u32,
    path: RepositoryPath,
    grammar: Option<StructuralLanguage>,
    blob_oid: BlobOid,
    base_blob_oid: BlobOid,
    byte_span: ByteSpan,
    line_span: LineSpan,
    anchor: RegionAnchor,
}

impl RegionIdentity {
    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn path(&self) -> &RepositoryPath {
        &self.path
    }

    pub fn grammar(&self) -> Option<StructuralLanguage> {
        self.grammar
    }

    pub fn blob_oid(&self) -> &BlobOid {
        &self.blob_oid
    }

    pub fn base_blob_oid(&self) -> &BlobOid {
        &self.base_blob_oid
    }

    pub fn byte_span(&self) -> ByteSpan {
        self.byte_span
    }

    pub fn line_span(&self) -> LineSpan {
        self.line_span
    }

    pub fn anchor(&self) -> &RegionAnchor {
        &self.anchor
    }

    pub fn entity_key(&self) -> Option<&EntityKey> {
        match &self.anchor {
            RegionAnchor::Entity { key, .. } => Some(key),
            RegionAnchor::LineRange(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinRegionIdentity {
    primary: RegionIdentity,
    secondary: RegionIdentity,
}

impl JoinRegionIdentity {
    pub fn primary(&self) -> &RegionIdentity {
        &self.primary
    }

    pub fn secondary(&self) -> &RegionIdentity {
        &self.secondary
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IndexedEntity {
    key: EntityKey,
    node: usize,
    bytes: ByteSpan,
    lines: LineSpan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionIndex {
    path: RepositoryPath,
    grammar: Option<StructuralLanguage>,
    blob_oid: BlobOid,
    source: Vec<u8>,
    utf8: bool,
    line_starts: Vec<usize>,
    entities: Vec<IndexedEntity>,
    occurrences: BTreeMap<EntityKey, Vec<usize>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NameField {
    Name,
    JsonKey,
    ImplType,
    ImplTrait,
}

#[derive(Debug, Clone, Copy)]
enum NameRule {
    Field,
    RustImpl,
    JsonKey,
}

impl RegionIndex {
    pub fn structural(path: &str, grammar: StructuralLanguage, blob: &ParsedBlob) -> Result<Self> {
        let path = RepositoryPath::parse(path)?;
        if language_for_path(path.as_str()) != Some(grammar) {
            return Err(rejected(StructuralIdentityRejection::GrammarMismatch));
        }
        let text = bounded_text(&blob.source)?;
        let parse_span = ByteSpan::new(blob.parse_span.start, blob.parse_span.end)
            .map_err(|_| rejected(StructuralIdentityRejection::ParseSpanInvalid))?;
        if text.get(parse_span.range()).is_none() {
            return Err(rejected(StructuralIdentityRejection::ParseSpanInvalid));
        }
        let line_starts = line_starts(&blob.source);
        let mut index = Self {
            path,
            grammar: Some(grammar),
            blob_oid: BlobOid::of_source(&blob.source)?,
            source: blob.source.clone(),
            utf8: true,
            line_starts,
            entities: Vec::new(),
            occurrences: BTreeMap::new(),
        };
        index.collect_entities(grammar, text, parse_span, blob)?;
        Ok(index)
    }

    pub fn line_ranges(path: &str, source: &[u8]) -> Result<Self> {
        let path = RepositoryPath::parse(path)?;
        if source.len() > MAX_STRUCTURAL_BLOB_BYTES {
            return Err(rejected(StructuralIdentityRejection::BlobTooLarge));
        }
        Ok(Self {
            path,
            grammar: None,
            blob_oid: BlobOid::of_source(source)?,
            source: source.to_vec(),
            utf8: std::str::from_utf8(source).is_ok(),
            line_starts: line_starts(source),
            entities: Vec::new(),
            occurrences: BTreeMap::new(),
        })
    }

    pub fn path(&self) -> &RepositoryPath {
        &self.path
    }

    pub fn grammar(&self) -> Option<StructuralLanguage> {
        self.grammar
    }

    pub fn blob_oid(&self) -> &BlobOid {
        &self.blob_oid
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn entity(&self, key: &EntityKey, base: &RegionIndex) -> Result<Option<RegionIdentity>> {
        self.ensure_anchor(base)?;
        let Some(positions) = self.occurrences.get(key) else {
            return Ok(None);
        };
        let [position] = positions.as_slice() else {
            return Err(rejected(StructuralIdentityRejection::EntityAmbiguous));
        };
        let entity = self.entity_at(*position)?;
        let base_entity = match base.occurrences.get(key).map(Vec::as_slice) {
            None => None,
            Some([ordinal]) => Some(base_entity_id(*ordinal)?),
            Some(_) => return Err(rejected(StructuralIdentityRejection::EntityAmbiguous)),
        };
        Ok(Some(self.identity(
            base,
            entity.bytes,
            entity.lines,
            RegionAnchor::Entity { key: entity.key.clone(), base_entity },
        )))
    }

    pub fn entity_regions(&self, base: &RegionIndex) -> Result<Vec<RegionIdentity>> {
        self.ensure_anchor(base)?;
        self.entities.iter().map(|entity| self.anchored(base, entity)).collect()
    }

    pub fn region_at_lines(&self, lines: LineSpan, base: &RegionIndex) -> Result<RegionIdentity> {
        self.ensure_anchor(base)?;
        let bytes = self.bytes_of_lines(lines)?;
        self.select(base, bytes, lines, |entity| entity.lines.contains(&lines))
    }

    pub fn region_at_bytes(
        &self,
        start: usize,
        end: usize,
        base: &RegionIndex,
    ) -> Result<RegionIdentity> {
        self.ensure_anchor(base)?;
        let bytes = ByteSpan::new(start, end)?;
        if end > self.source.len() || !self.is_boundary(start) || !self.is_boundary(end) {
            return Err(rejected(StructuralIdentityRejection::ByteSpanInvalid));
        }
        let lines = self.lines_of_bytes(bytes)?;
        self.select(base, bytes, lines, |entity| {
            entity.bytes.contains(&bytes)
                && (bytes.start != bytes.end || bytes.start < entity.bytes.end)
        })
    }

    pub fn join_region_at_lines(
        &self,
        lines: LineSpan,
        primary: &RegionIndex,
        secondary: &RegionIndex,
    ) -> Result<JoinRegionIdentity> {
        Ok(JoinRegionIdentity {
            primary: self.region_at_lines(lines, primary)?,
            secondary: self.region_at_lines(lines, secondary)?,
        })
    }

    pub(crate) fn entity_nodes(&self) -> impl Iterator<Item = (usize, &EntityKey)> + '_ {
        self.entities.iter().map(|entity| (entity.node, &entity.key))
    }

    fn collect_entities(
        &mut self,
        grammar: StructuralLanguage,
        text: &str,
        parse_span: ByteSpan,
        blob: &ParsedBlob,
    ) -> Result<()> {
        if blob.nodes.is_empty() || blob.nodes.len() > MAX_STRUCTURAL_NODES {
            return Err(rejected(StructuralIdentityRejection::NodeTreeInvalid));
        }
        let mut spans: Vec<ByteSpan> = Vec::with_capacity(blob.nodes.len());
        let mut fields: BTreeMap<(usize, NameField), usize> = BTreeMap::new();
        for (position, node) in blob.nodes.iter().enumerate() {
            let span = ByteSpan::new(node.span.start, node.span.end)
                .map_err(|_| rejected(StructuralIdentityRejection::NodeSpanInvalid))?;
            if position == 0
                && (!text
                    .get(parse_span.start..span.start)
                    .is_some_and(|prefix| prefix.chars().all(char::is_whitespace))
                    || !text
                        .get(span.end..parse_span.end)
                        .is_some_and(|suffix| suffix.chars().all(char::is_whitespace)))
            {
                return Err(rejected(StructuralIdentityRejection::NodeSpanInvalid));
            }
            let parent_span = match node.parent {
                None if position == 0 => parse_span,
                Some(parent) if parent < position => *spans
                    .get(parent)
                    .ok_or_else(|| rejected(StructuralIdentityRejection::NodeTreeInvalid))?,
                _ => return Err(rejected(StructuralIdentityRejection::NodeTreeInvalid)),
            };
            if !parse_span.contains(&span)
                || !parent_span.contains(&span)
                || text.get(span.range()).is_none()
            {
                return Err(rejected(StructuralIdentityRejection::NodeSpanInvalid));
            }
            spans.push(span);
            if let (Some(parent), Some(field)) =
                (node.parent, node.field.as_deref().and_then(name_field))
            {
                fields.entry((parent, field)).or_insert(position);
            }
        }
        let mut enclosing: Vec<Option<usize>> = Vec::with_capacity(blob.nodes.len());
        for (position, node) in blob.nodes.iter().enumerate() {
            let inherited = match node.parent {
                None => None,
                Some(parent) => *enclosing
                    .get(parent)
                    .ok_or_else(|| rejected(StructuralIdentityRejection::NodeTreeInvalid))?,
            };
            let rule = if node.named { name_rule(grammar, &node.kind) } else { None };
            let Some(rule) = rule else {
                enclosing.push(inherited);
                continue;
            };
            let name = entity_name(rule, text, &spans, &fields, position)?;
            let scope = match inherited {
                None => Vec::new(),
                Some(outer) => self.entity_at(outer)?.key.nested_scope(),
            };
            let key = EntityKey::new(scope, &node.kind, &name)?;
            let bytes = *spans
                .get(position)
                .ok_or_else(|| rejected(StructuralIdentityRejection::NodeTreeInvalid))?;
            let lines = self.lines_of_bytes(bytes)?;
            let ordinal = self.entities.len();
            self.occurrences.entry(key.clone()).or_default().push(ordinal);
            self.entities.push(IndexedEntity { key, node: position, bytes, lines });
            enclosing.push(Some(ordinal));
        }
        Ok(())
    }

    fn select<F: Fn(&IndexedEntity) -> bool>(
        &self,
        base: &RegionIndex,
        bytes: ByteSpan,
        lines: LineSpan,
        contains: F,
    ) -> Result<RegionIdentity> {
        if self.grammar.is_none() {
            return Ok(self.identity(
                base,
                bytes,
                lines,
                RegionAnchor::LineRange(LineRangeReason::Unstructured),
            ));
        }
        let mut by_depth: BTreeMap<usize, Vec<&IndexedEntity>> = BTreeMap::new();
        for entity in self.entities.iter().filter(|entity| contains(entity)) {
            by_depth.entry(entity.key.scope.len()).or_default().push(entity);
        }
        match by_depth.iter().next_back().map(|(_, candidates)| candidates.as_slice()) {
            None => Ok(self.identity(
                base,
                bytes,
                lines,
                RegionAnchor::LineRange(LineRangeReason::NoEnclosingEntity),
            )),
            Some([entity]) => Ok(self.identity(base, bytes, lines, self.anchor_for(base, entity)?)),
            Some(_) => Ok(self.identity(
                base,
                bytes,
                lines,
                RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity),
            )),
        }
    }

    fn anchored(&self, base: &RegionIndex, entity: &IndexedEntity) -> Result<RegionIdentity> {
        Ok(self.identity(base, entity.bytes, entity.lines, self.anchor_for(base, entity)?))
    }

    fn anchor_for(&self, base: &RegionIndex, entity: &IndexedEntity) -> Result<RegionAnchor> {
        let ambiguous_here =
            !matches!(self.occurrences.get(&entity.key).map(Vec::as_slice), Some([_]));
        let base_entity = match base.occurrences.get(&entity.key).map(Vec::as_slice) {
            None => Some(None),
            Some([ordinal]) => Some(Some(base_entity_id(*ordinal)?)),
            Some(_) => None,
        };
        let anchor = match (ambiguous_here, base_entity) {
            (false, Some(base_entity)) => {
                RegionAnchor::Entity { key: entity.key.clone(), base_entity }
            }
            _ => RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity),
        };
        Ok(anchor)
    }

    fn identity(
        &self,
        base: &RegionIndex,
        byte_span: ByteSpan,
        line_span: LineSpan,
        anchor: RegionAnchor,
    ) -> RegionIdentity {
        RegionIdentity {
            version: REGION_IDENTITY_VERSION,
            path: self.path.clone(),
            grammar: self.grammar,
            blob_oid: self.blob_oid.clone(),
            base_blob_oid: base.blob_oid.clone(),
            byte_span,
            line_span,
            anchor,
        }
    }

    fn ensure_anchor(&self, base: &RegionIndex) -> Result<()> {
        if self.path != base.path || self.grammar != base.grammar {
            return Err(rejected(StructuralIdentityRejection::AnchorMismatch));
        }
        Ok(())
    }

    fn entity_at(&self, ordinal: usize) -> Result<&IndexedEntity> {
        self.entities
            .get(ordinal)
            .ok_or_else(|| rejected(StructuralIdentityRejection::NodeTreeInvalid))
    }

    fn is_boundary(&self, offset: usize) -> bool {
        match self.source.get(offset) {
            None => true,
            Some(byte) => !self.utf8 || byte & UTF8_CONTINUATION_MASK != UTF8_CONTINUATION_TAG,
        }
    }

    fn line_at(&self, offset: usize) -> Result<u32> {
        if self.line_starts.is_empty() {
            return Err(rejected(StructuralIdentityRejection::LineSpanOutsideBlob));
        }
        let line = self.line_starts.partition_point(|start| *start <= offset);
        u32::try_from(line).map_err(|_| rejected(StructuralIdentityRejection::LineSpanOutsideBlob))
    }

    fn lines_of_bytes(&self, bytes: ByteSpan) -> Result<LineSpan> {
        let last_offset = if bytes.end > bytes.start { bytes.end - 1 } else { bytes.start };
        LineSpan::new(self.line_at(bytes.start)?, self.line_at(last_offset)?)
    }

    fn bytes_of_lines(&self, lines: LineSpan) -> Result<ByteSpan> {
        let outside = || rejected(StructuralIdentityRejection::LineSpanOutsideBlob);
        let first = usize::try_from(lines.first).map_err(|_| outside())?;
        let last = usize::try_from(lines.last).map_err(|_| outside())?;
        if last > self.line_starts.len() {
            return Err(outside());
        }
        let start =
            *self.line_starts.get(first.checked_sub(1).ok_or_else(outside)?).ok_or_else(outside)?;
        let end = match self.line_starts.get(last) {
            Some(next) => *next,
            None => self.source.len(),
        };
        ByteSpan::new(start, end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TripletRegions {
    base: RegionIndex,
    ours: RegionIndex,
    theirs: RegionIndex,
}

impl TripletRegions {
    pub fn base(&self) -> &RegionIndex {
        &self.base
    }

    pub fn ours(&self) -> &RegionIndex {
        &self.ours
    }

    pub fn theirs(&self) -> &RegionIndex {
        &self.theirs
    }

    pub fn side(&self, side: BlobSide) -> &RegionIndex {
        match side {
            BlobSide::Base => &self.base,
            BlobSide::Ours => &self.ours,
            BlobSide::Theirs => &self.theirs,
        }
    }
}

pub fn index_triplet(path: &str, triplet: &ParsedTriplet) -> Result<TripletRegions> {
    Ok(TripletRegions {
        base: RegionIndex::structural(path, triplet.language, &triplet.base)?,
        ours: RegionIndex::structural(path, triplet.language, &triplet.ours)?,
        theirs: RegionIndex::structural(path, triplet.language, &triplet.theirs)?,
    })
}

fn rejected(reason: StructuralIdentityRejection) -> Error {
    Error::StructuralIdentity { reason }
}

fn validate_kind(kind: &str) -> Result<()> {
    let well_formed = !kind.is_empty()
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
    if !well_formed {
        return Err(rejected(StructuralIdentityRejection::EntityKeyInvalid));
    }
    Ok(())
}

fn bounded_text(source: &[u8]) -> Result<&str> {
    if source.len() > MAX_STRUCTURAL_BLOB_BYTES {
        return Err(rejected(StructuralIdentityRejection::BlobTooLarge));
    }
    std::str::from_utf8(source).map_err(|_| rejected(StructuralIdentityRejection::SourceNotUtf8))
}

fn line_starts(source: &[u8]) -> Vec<usize> {
    if source.is_empty() {
        return Vec::new();
    }
    std::iter::once(0)
        .chain(
            source
                .iter()
                .enumerate()
                .filter(|(_, byte)| **byte == LINE_FEED)
                .map(|(offset, _)| offset + 1)
                .filter(|start| *start < source.len()),
        )
        .collect()
}

pub(crate) fn base_entity_id(ordinal: usize) -> Result<BaseEntityId> {
    u32::try_from(ordinal)
        .map(BaseEntityId)
        .map_err(|_| rejected(StructuralIdentityRejection::NodeTreeInvalid))
}

fn name_rule(grammar: StructuralLanguage, kind: &str) -> Option<NameRule> {
    match grammar {
        StructuralLanguage::Rust if kind == RUST_IMPL_KIND => Some(NameRule::RustImpl),
        StructuralLanguage::Rust if RUST_NAMED_ENTITIES.contains(&kind) => Some(NameRule::Field),
        StructuralLanguage::TypeScript
        | StructuralLanguage::Tsx
        | StructuralLanguage::VueScript
            if TYPESCRIPT_NAMED_ENTITIES.contains(&kind) =>
        {
            Some(NameRule::Field)
        }
        StructuralLanguage::Json if kind == JSON_PAIR_KIND => Some(NameRule::JsonKey),
        _ => None,
    }
}

fn name_field(field: &str) -> Option<NameField> {
    match field {
        NAME_FIELD => Some(NameField::Name),
        JSON_KEY_FIELD => Some(NameField::JsonKey),
        IMPL_TYPE_FIELD => Some(NameField::ImplType),
        IMPL_TRAIT_FIELD => Some(NameField::ImplTrait),
        _ => None,
    }
}

fn field_text<'t>(
    text: &'t str,
    spans: &[ByteSpan],
    fields: &BTreeMap<(usize, NameField), usize>,
    position: usize,
    field: NameField,
) -> Result<Option<&'t str>> {
    let Some(child) = fields.get(&(position, field)) else {
        return Ok(None);
    };
    let span =
        spans.get(*child).ok_or_else(|| rejected(StructuralIdentityRejection::NodeTreeInvalid))?;
    text.get(span.range())
        .map(Some)
        .ok_or_else(|| rejected(StructuralIdentityRejection::NodeSpanInvalid))
}

fn required_field_text<'t>(
    text: &'t str,
    spans: &[ByteSpan],
    fields: &BTreeMap<(usize, NameField), usize>,
    position: usize,
    field: NameField,
) -> Result<&'t str> {
    field_text(text, spans, fields, position, field)?
        .ok_or_else(|| rejected(StructuralIdentityRejection::EntityNameInvalid))
}

fn entity_name(
    rule: NameRule,
    text: &str,
    spans: &[ByteSpan],
    fields: &BTreeMap<(usize, NameField), usize>,
    position: usize,
) -> Result<String> {
    match rule {
        NameRule::Field => Ok(collapse_whitespace(required_field_text(
            text,
            spans,
            fields,
            position,
            NameField::Name,
        )?)),
        NameRule::RustImpl => {
            let implemented = collapse_whitespace(required_field_text(
                text,
                spans,
                fields,
                position,
                NameField::ImplType,
            )?);
            match field_text(text, spans, fields, position, NameField::ImplTrait)? {
                Some(implemented_trait) => Ok(format!(
                    "{}{IMPL_TRAIT_SEPARATOR}{implemented}",
                    collapse_whitespace(implemented_trait)
                )),
                None => Ok(implemented),
            }
        }
        NameRule::JsonKey => serde_json::from_str::<String>(required_field_text(
            text,
            spans,
            fields,
            position,
            NameField::JsonKey,
        )?)
        .map_err(|_| rejected(StructuralIdentityRejection::EntityNameInvalid)),
    }
}

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(NAME_WORD_SEPARATOR)
}
