use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::Path;

use git_engine::structural_identity::{
    BaseEntityId, BlobOid, ByteSpan, EntityKey, LineRangeReason, LineSpan, MAX_REGION_PATH_BYTES,
    REGION_IDENTITY_VERSION, RegionAnchor, RegionIdentity, RegionIndex, RepositoryPath,
    ScopeSegment, TripletRegions, index_triplet,
};
use git_engine::structural_parse::{
    BlobSide, MAX_STRUCTURAL_BLOB_BYTES, ParsedBlob, ParsedTriplet, StructuralLanguage,
    StructuralParseOutcome, parse_structural_triplet,
};
use shared_errors::{Error, Result, StructuralIdentityRejection};

const EMPTY_BLOB_OID: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";
const RUST_PATH: &str = "src/widget.rs";

const MOVED_BASE: &str = "fn alpha() -> u8 {
    1
}

fn beta() -> u8 {
    2
}

struct Widget;

impl Widget {
    fn new() -> Self {
        Widget
    }
}
";

const MOVED_OURS: &str = "fn beta() -> u8 {
    2
}

struct Widget;

impl Widget {
    fn new() -> Self {
        Widget
    }
}

fn alpha() -> u8 {
    1
}

fn gamma() {}
";

const AMBIGUOUS_BASE: &str = "#[cfg(unix)]
fn probe() -> u8 {
    1
}

#[cfg(windows)]
fn probe() -> u8 {
    2
}

fn solo() {}
";

const AMBIGUOUS_OURS: &str = "fn probe() -> u8 {
    1
}

fn solo() {}
";

const VUE_COUNTER: &str = "<template>
  <p>{{ count }}</p>
</template>
<script setup lang=\"ts\">
const count = 2;
function bump() {
  return count + 1;
}
</script>
";

const TYPESCRIPT_COUNTER: &str = "export class Counter {
  value = 0;
  bump(): number {
    return this.value + 1;
  }
}
";

const RUST_DISPLAY: &str = "struct Widget;

impl std::fmt::Display for Widget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(\"widget\")
    }
}
";

type Tamper = Box<dyn FnOnce(&mut ParsedBlob)>;

fn triplet(path: &str, base: &str, ours: &str, theirs: &str) -> ParsedTriplet {
    let outcome =
        parse_structural_triplet(path, base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
            .expect("parser operation");
    match outcome {
        StructuralParseOutcome::Parsed(parsed) => *parsed,
        StructuralParseOutcome::Declined(decline) => panic!("fixture declined: {decline:?}"),
    }
}

fn regions(path: &str, base: &str, ours: &str, theirs: &str) -> TripletRegions {
    index_triplet(path, &triplet(path, base, ours, theirs)).expect("indexed triplet")
}

fn single(path: &str, source: &str) -> RegionIndex {
    regions(path, source, source, source).base().clone()
}

fn rejection<T: Debug>(result: Result<T>) -> StructuralIdentityRejection {
    match result {
        Err(Error::StructuralIdentity { reason }) => reason,
        other => panic!("expected a structural identity rejection, got {other:?}"),
    }
}

fn key(scope: &[(&str, &str)], kind: &str, name: &str) -> EntityKey {
    let scope = scope
        .iter()
        .map(|(kind, name)| ScopeSegment::new(kind, name).expect("scope segment"))
        .collect();
    EntityKey::new(scope, kind, name).expect("entity key")
}

fn lines(first: u32, last: u32) -> LineSpan {
    LineSpan::new(first, last).expect("line span")
}

fn line_of(source: &str, needle: &str) -> u32 {
    let offset = source.find(needle).expect("needle in fixture");
    let line = source[..offset].matches('\n').count() + 1;
    u32::try_from(line).expect("line fits u32")
}

fn base_entity(identity: &RegionIdentity) -> Option<BaseEntityId> {
    match identity.anchor() {
        RegionAnchor::Entity { base_entity, .. } => *base_entity,
        RegionAnchor::LineRange(reason) => panic!("expected an entity anchor, got {reason:?}"),
    }
}

fn tampered(blob: &ParsedBlob, edit: impl FnOnce(&mut ParsedBlob)) -> StructuralIdentityRejection {
    let mut copy = blob.clone();
    edit(&mut copy);
    rejection(RegionIndex::structural(RUST_PATH, StructuralLanguage::Rust, &copy))
}

#[test]
fn unchanged_and_moved_entities_keep_one_base_identity() {
    let regions = regions(RUST_PATH, MOVED_BASE, MOVED_OURS, MOVED_BASE);
    let base = regions.base();
    let ours = regions.side(BlobSide::Ours);
    let base_regions = base.entity_regions(base).expect("base regions");
    let expected_keys = [
        key(&[], "function_item", "alpha"),
        key(&[], "function_item", "beta"),
        key(&[], "struct_item", "Widget"),
        key(&[], "impl_item", "Widget"),
        key(&[("impl_item", "Widget")], "function_item", "new"),
    ];
    assert!(!base_regions.is_empty());
    assert_eq!(base_regions.len(), expected_keys.len());
    assert_eq!(base.entity_count(), base_regions.len());
    let base_ids: BTreeSet<BaseEntityId> = base_regions
        .iter()
        .map(|region| base_entity(region).expect("every base entity anchors to itself"))
        .collect();
    assert_eq!(base_ids.len(), base_regions.len());

    let mut matched = 0;
    for expected in &expected_keys {
        let in_base = base.entity(expected, base).expect("base lookup").expect("base entity");
        let in_ours = ours.entity(expected, base).expect("ours lookup").expect("ours entity");
        let in_theirs =
            regions.theirs().entity(expected, base).expect("theirs lookup").expect("entity");
        assert_eq!(in_ours.entity_key(), Some(expected));
        assert_eq!(base_entity(&in_ours), base_entity(&in_base));
        assert_eq!(in_theirs, in_base);
        assert_eq!(in_ours.base_blob_oid(), base.blob_oid());
        assert_eq!(in_ours.blob_oid(), ours.blob_oid());
        assert_eq!(in_ours.version(), REGION_IDENTITY_VERSION);
        matched += 1;
    }
    assert_eq!(matched, expected_keys.len());

    let alpha = key(&[], "function_item", "alpha");
    let moved = ours.entity(&alpha, base).expect("lookup").expect("moved alpha");
    let original = base.entity(&alpha, base).expect("lookup").expect("base alpha");
    assert_ne!(moved.line_span(), original.line_span());
    assert_ne!(moved.byte_span(), original.byte_span());
    assert_eq!(moved.line_span().first(), line_of(MOVED_OURS, "fn alpha"));

    let body = line_of(MOVED_OURS, "    1\n");
    let inside = ours.region_at_lines(lines(body, body), base).expect("region in alpha");
    assert_eq!(inside.entity_key(), Some(&alpha));
    assert_eq!(base_entity(&inside), base_entity(&original));

    let constructor = line_of(MOVED_OURS, "        Widget\n");
    let nested = ours.region_at_lines(lines(constructor, constructor), base).expect("region");
    assert_eq!(nested.entity_key(), Some(&key(&[("impl_item", "Widget")], "function_item", "new")));

    let gamma = ours
        .entity(&key(&[], "function_item", "gamma"), base)
        .expect("lookup")
        .expect("added gamma");
    assert_eq!(base_entity(&gamma), None);
    assert_eq!(base.entity(&key(&[], "function_item", "gamma"), base).expect("lookup"), None);

    let oid = git2::Oid::hash_object(git2::ObjectType::Blob, MOVED_OURS.as_bytes()).expect("oid");
    assert_eq!(ours.blob_oid().as_str(), oid.to_string());
}

#[test]
fn ambiguous_names_are_rejected_with_a_typed_error() {
    let regions = regions(RUST_PATH, AMBIGUOUS_BASE, AMBIGUOUS_OURS, AMBIGUOUS_BASE);
    let base = regions.base();
    let probe = key(&[], "function_item", "probe");
    assert_eq!(rejection(base.entity(&probe, base)), StructuralIdentityRejection::EntityAmbiguous);

    let base_regions = base.entity_regions(base).expect("base regions");
    assert!(!base_regions.is_empty());
    let ambiguous = base_regions
        .iter()
        .filter(|region| {
            region.anchor() == &RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity)
        })
        .count();
    assert_eq!((base_regions.len(), ambiguous), (3, 2));

    let first_probe = line_of(AMBIGUOUS_BASE, "    1\n");
    let inside = base.region_at_lines(lines(first_probe, first_probe), base).expect("region");
    assert_eq!(inside.anchor(), &RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity));
    assert_eq!(inside.line_span(), lines(first_probe, first_probe));

    let ours = regions.ours();
    assert_eq!(rejection(ours.entity(&probe, base)), StructuralIdentityRejection::EntityAmbiguous);
    let ours_probe = line_of(AMBIGUOUS_OURS, "    1\n");
    let only_base_ambiguous =
        ours.region_at_lines(lines(ours_probe, ours_probe), base).expect("region");
    assert_eq!(
        only_base_ambiguous.anchor(),
        &RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity)
    );
    let solo = ours.entity(&key(&[], "function_item", "solo"), base).expect("lookup");
    assert!(solo.is_some_and(|region| base_entity(&region).is_some()));

    let json = "[{\"id\": 1}, {\"id\": 2}]\n";
    let json_index = single("fixtures/ids.json", json);
    assert_eq!(
        rejection(json_index.entity(&key(&[], "pair", "id"), &json_index)),
        StructuralIdentityRejection::EntityAmbiguous
    );
}

#[test]
fn paths_blob_ids_and_grammars_are_validated() {
    let long_path = "a".repeat(MAX_REGION_PATH_BYTES + 1);
    let invalid_paths = [
        "",
        "/etc/passwd",
        "C:/Windows/system32.rs",
        "C:relative.rs",
        "../escape.rs",
        "src/../../escape.rs",
        "./src/main.rs",
        "src//main.rs",
        "src/",
        ".git/config",
        "nested/.GIT/hooks/pre-push",
        "src\\main.rs",
        "src/ma\0in.rs",
        "src/ma\nin.rs",
        long_path.as_str(),
    ];
    let mut rejected = 0;
    for path in invalid_paths {
        assert_eq!(
            rejection(RepositoryPath::parse(path)),
            StructuralIdentityRejection::PathInvalid
        );
        assert_eq!(
            rejection(RegionIndex::line_ranges(path, b"")),
            StructuralIdentityRejection::PathInvalid
        );
        rejected += 1;
    }
    assert!(rejected > 0);
    assert_eq!(rejected, invalid_paths.len());
    assert_eq!(
        rejection(RepositoryPath::from_path(Path::new("../escape.rs"))),
        StructuralIdentityRejection::PathInvalid
    );
    for path in ["src/main.rs", ".github/workflows/ci.yml", "a/b/c.json"] {
        assert_eq!(RepositoryPath::parse(path).expect("canonical path").as_str(), path);
    }

    let invalid_oids = [
        "E69DE29BB2D1D6434B8B29AE775AD8C2E48C5391",
        "e69de29",
        "g69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
        "",
    ];
    for oid in invalid_oids {
        assert_eq!(rejection(BlobOid::parse(oid)), StructuralIdentityRejection::BlobOidInvalid);
    }
    let empty = BlobOid::of_source(b"").expect("empty blob oid");
    assert_eq!(empty, BlobOid::parse(EMPTY_BLOB_OID).expect("canonical oid"));

    let parsed = triplet(RUST_PATH, MOVED_BASE, MOVED_BASE, MOVED_BASE);
    for (path, grammar) in [
        ("src/widget.ts", StructuralLanguage::Rust),
        ("notes/todo.txt", StructuralLanguage::Rust),
        (RUST_PATH, StructuralLanguage::TypeScript),
    ] {
        assert_eq!(
            rejection(RegionIndex::structural(path, grammar, &parsed.base)),
            StructuralIdentityRejection::GrammarMismatch
        );
    }

    let here = single(RUST_PATH, MOVED_BASE);
    let elsewhere = single("src/other.rs", MOVED_BASE);
    let unstructured = RegionIndex::line_ranges(RUST_PATH, MOVED_BASE.as_bytes()).expect("lines");
    assert_eq!(
        rejection(here.region_at_lines(lines(1, 1), &elsewhere)),
        StructuralIdentityRejection::AnchorMismatch
    );
    assert_eq!(
        rejection(here.region_at_lines(lines(1, 1), &unstructured)),
        StructuralIdentityRejection::AnchorMismatch
    );
}

#[test]
fn line_byte_and_node_spans_are_validated() {
    assert_eq!(rejection(LineSpan::new(0, 1)), StructuralIdentityRejection::LineSpanUnnumbered);
    assert_eq!(rejection(LineSpan::new(1, 0)), StructuralIdentityRejection::LineSpanUnnumbered);
    assert_eq!(rejection(LineSpan::new(3, 2)), StructuralIdentityRejection::LineSpanInverted);
    assert_eq!(rejection(ByteSpan::new(5, 4)), StructuralIdentityRejection::ByteSpanInvalid);

    let source = "fn label() -> &'static str {\n    \"é\"\n}\n";
    let index = single(RUST_PATH, source);
    let line_count = u32::try_from(index.line_count()).expect("line count");
    assert_eq!(line_count, 3);
    assert_eq!(
        rejection(index.region_at_lines(lines(1, line_count + 1), &index)),
        StructuralIdentityRejection::LineSpanOutsideBlob
    );
    assert_eq!(
        rejection(index.region_at_bytes(0, source.len() + 1, &index)),
        StructuralIdentityRejection::ByteSpanInvalid
    );
    let accent = source.find('é').expect("accent");
    assert_eq!(
        rejection(index.region_at_bytes(accent + 1, accent + 2, &index)),
        StructuralIdentityRejection::ByteSpanInvalid
    );
    let whole = index.region_at_bytes(accent, accent + 'é'.len_utf8(), &index).expect("region");
    assert_eq!(whole.entity_key(), Some(&key(&[], "function_item", "label")));
    assert_eq!(whole.line_span(), lines(2, 2));

    let parsed = triplet(RUST_PATH, source, source, source);
    let blob = &parsed.base;
    let name = blob
        .nodes
        .iter()
        .position(|node| node.field.as_deref() == Some("name"))
        .expect("name node");
    let content = blob
        .nodes
        .iter()
        .position(|node| &blob.source[node.span.clone()] == "é".as_bytes())
        .expect("accent node");
    let length = blob.source.len();
    let cases: Vec<(StructuralIdentityRejection, Tamper)> = vec![
        (
            StructuralIdentityRejection::NodeSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.nodes[1].span = 0..length + 1),
        ),
        (
            StructuralIdentityRejection::NodeSpanInvalid,
            Box::new(|copy: &mut ParsedBlob| copy.nodes[0].span.start += 1),
        ),
        (
            StructuralIdentityRejection::NodeSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.nodes[name].span = 0..length),
        ),
        (
            StructuralIdentityRejection::NodeSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.nodes[content].span.start += 1),
        ),
        (
            StructuralIdentityRejection::NodeSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.nodes[1].span = length..1),
        ),
        (
            StructuralIdentityRejection::NodeTreeInvalid,
            Box::new(|copy: &mut ParsedBlob| {
                let last = copy.nodes.len() - 1;
                copy.nodes[1].parent = Some(last);
            }),
        ),
        (
            StructuralIdentityRejection::NodeTreeInvalid,
            Box::new(|copy: &mut ParsedBlob| copy.nodes[0].parent = Some(0)),
        ),
        (
            StructuralIdentityRejection::NodeTreeInvalid,
            Box::new(|copy: &mut ParsedBlob| copy.nodes.clear()),
        ),
        (
            StructuralIdentityRejection::ParseSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.parse_span = 0..length + 1),
        ),
        (
            StructuralIdentityRejection::ParseSpanInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.parse_span = accent + 1..length),
        ),
        (
            StructuralIdentityRejection::EntityNameInvalid,
            Box::new(move |copy: &mut ParsedBlob| copy.nodes[name].field = None),
        ),
        (
            StructuralIdentityRejection::SourceNotUtf8,
            Box::new(move |copy: &mut ParsedBlob| copy.source[accent] = 0xFF),
        ),
        (
            StructuralIdentityRejection::BlobTooLarge,
            Box::new(|copy: &mut ParsedBlob| {
                copy.source = vec![b' '; MAX_STRUCTURAL_BLOB_BYTES + 1]
            }),
        ),
    ];
    let expected_cases = cases.len();
    assert!(expected_cases > 0);
    let mut checked = 0;
    for (expected, edit) in cases {
        assert_eq!(tampered(blob, edit), expected);
        checked += 1;
    }
    assert_eq!(checked, expected_cases);
    assert_eq!(
        rejection(RegionIndex::line_ranges("big.txt", &vec![b'x'; MAX_STRUCTURAL_BLOB_BYTES + 1])),
        StructuralIdentityRejection::BlobTooLarge
    );
}

#[test]
fn join_regions_keep_both_parent_anchors() {
    let primary_source = "fn alpha() {}\nfn shared() {}\n";
    let secondary_source = "fn beta() {}\nfn shared() {}\n";
    let join_source = "fn alpha() {}\nfn beta() {}\nfn shared() {}\n";
    let primary = single(RUST_PATH, primary_source);
    let secondary = single(RUST_PATH, secondary_source);
    let join = single(RUST_PATH, join_source);

    let cases = [
        ("fn alpha", "alpha", true, false),
        ("fn beta", "beta", false, true),
        ("fn shared", "shared", true, true),
    ];
    let mut checked = 0;
    for (needle, name, in_primary, in_secondary) in cases {
        let line = line_of(join_source, needle);
        let region =
            join.join_region_at_lines(lines(line, line), &primary, &secondary).expect("join");
        let expected = key(&[], "function_item", name);
        assert_eq!(region.primary().entity_key(), Some(&expected));
        assert_eq!(region.secondary().entity_key(), Some(&expected));
        assert_eq!(base_entity(region.primary()).is_some(), in_primary);
        assert_eq!(base_entity(region.secondary()).is_some(), in_secondary);
        assert_eq!(region.primary().base_blob_oid(), primary.blob_oid());
        assert_eq!(region.secondary().base_blob_oid(), secondary.blob_oid());
        assert_eq!(region.primary().blob_oid(), region.secondary().blob_oid());
        assert_eq!(region.primary().line_span(), region.secondary().line_span());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, cases.len());

    let shared =
        join.join_region_at_lines(lines(3, 3), &primary, &secondary).expect("shared join region");
    assert_eq!(base_entity(shared.primary()).map(|id| id.ordinal()), Some(1));
    assert_eq!(base_entity(shared.secondary()).map(|id| id.ordinal()), Some(1));

    let renamed = single("src/renamed.rs", primary_source);
    assert_eq!(
        rejection(join.join_region_at_lines(lines(1, 1), &primary, &renamed)),
        StructuralIdentityRejection::AnchorMismatch
    );
}

#[test]
fn unstructured_blobs_and_vue_templates_fall_back_to_line_ranges() {
    let notes = RegionIndex::line_ranges("notes/todo.txt", b"one\ntwo\nthree\n").expect("lines");
    assert_eq!((notes.line_count(), notes.grammar()), (3, None));
    let by_lines = notes.region_at_lines(lines(2, 3), &notes).expect("line region");
    assert_eq!(by_lines.anchor(), &RegionAnchor::LineRange(LineRangeReason::Unstructured));
    assert_eq!(by_lines.byte_span().range(), 4..14);
    let by_bytes = notes.region_at_bytes(4, 7, &notes).expect("byte region");
    assert_eq!(by_bytes.line_span(), lines(2, 2));

    let latin = RegionIndex::line_ranges("notes/latin.txt", b"caf\xe9\nna\xefve\n").expect("lines");
    assert_eq!(latin.line_count(), 2);
    assert!(latin.region_at_bytes(4, 5, &latin).is_ok());

    let empty = RegionIndex::line_ranges("notes/empty.txt", b"").expect("empty");
    assert_eq!(empty.line_count(), 0);
    assert_eq!(
        rejection(empty.region_at_lines(lines(1, 1), &empty)),
        StructuralIdentityRejection::LineSpanOutsideBlob
    );

    let view = single("src/views/Counter.vue", VUE_COUNTER);
    assert_eq!(view.grammar(), Some(StructuralLanguage::VueScript));
    let template = view.region_at_lines(lines(1, 3), &view).expect("template region");
    assert_eq!(template.anchor(), &RegionAnchor::LineRange(LineRangeReason::NoEnclosingEntity));
    let body = line_of(VUE_COUNTER, "  return");
    let script = view.region_at_lines(lines(body, body), &view).expect("script region");
    assert_eq!(script.entity_key(), Some(&key(&[], "function_declaration", "bump")));
    let count = line_of(VUE_COUNTER, "const count");
    let constant = view.region_at_lines(lines(count, count), &view).expect("constant region");
    assert_eq!(constant.entity_key(), Some(&key(&[], "variable_declarator", "count")));
}

#[test]
fn vue_script_root_skips_leading_whitespace_without_losing_validated_offsets() {
    let source = "<template>é</template>\n<script>\nconst count = 1;\n</script>\n";
    let parsed = triplet("src/views/Counter.vue", source, source, source);
    let blob = &parsed.base;
    assert_eq!(blob.nodes[0].span.start, blob.parse_span.start + 1);
    assert_eq!(blob.nodes[0].span.end, blob.parse_span.end);
    let indexed = index_triplet("src/views/Counter.vue", &parsed).expect("indexed Vue script");
    assert_eq!(indexed.base().entity_count(), 1);

    let mut shifted = parsed.clone();
    shifted.base.nodes[0].span.start += 1;
    assert_eq!(
        rejection(index_triplet("src/views/Counter.vue", &shifted)),
        StructuralIdentityRejection::NodeSpanInvalid
    );
}

#[test]
fn typescript_json_and_trait_impl_scopes_nest() {
    let counter = single("src/counter.ts", TYPESCRIPT_COUNTER);
    let body = line_of(TYPESCRIPT_COUNTER, "    return");
    let method = counter.region_at_lines(lines(body, body), &counter).expect("method region");
    assert_eq!(
        method.entity_key(),
        Some(&key(&[("class_declaration", "Counter")], "method_definition", "bump"))
    );
    let field = counter
        .entity(
            &key(&[("class_declaration", "Counter")], "public_field_definition", "value"),
            &counter,
        )
        .expect("lookup");
    assert!(field.is_some());

    let json = "{\n  \"outer\": {\n    \"inner\": 1\n  },\n  \"a\\u0062\": 2\n}\n";
    let config = single("config/settings.json", json);
    let inner = config.region_at_lines(lines(3, 3), &config).expect("inner region");
    assert_eq!(inner.entity_key(), Some(&key(&[("pair", "outer")], "pair", "inner")));
    let decoded = config.entity(&key(&[], "pair", "ab"), &config).expect("lookup");
    assert!(decoded.is_some());

    let display = single(RUST_PATH, RUST_DISPLAY);
    let body = line_of(RUST_DISPLAY, "        f.write_str");
    let fmt = display.region_at_lines(lines(body, body), &display).expect("fmt region");
    assert_eq!(
        fmt.entity_key(),
        Some(&key(&[("impl_item", "std::fmt::Display for Widget")], "function_item", "fmt"))
    );
    assert_eq!(fmt.grammar(), Some(StructuralLanguage::Rust));
    assert_eq!(fmt.path().as_str(), RUST_PATH);
}

#[test]
fn requested_ranges_remain_distinct_inside_one_entity() {
    let source = "fn run() {\n    let first = 1;\n    let second = 2;\n}\n";
    let index = single(RUST_PATH, source);
    let first = index.region_at_lines(lines(2, 2), &index).expect("first edit");
    let second = index.region_at_lines(lines(3, 3), &index).expect("second edit");
    assert_eq!(first.entity_key(), second.entity_key());
    assert!(!first.line_span().intersects(&second.line_span()));
    assert_eq!(first.line_span(), lines(2, 2));
    assert_eq!(second.line_span(), lines(3, 3));
    assert_ne!(first.byte_span(), second.byte_span());
    let offset = source.find("first").expect("first edit offset");
    let byte_region = index.region_at_bytes(offset, offset + "first".len(), &index).expect("bytes");
    assert_eq!(
        byte_region.byte_span(),
        ByteSpan::new(offset, offset + "first".len()).expect("span")
    );
    assert_eq!(byte_region.line_span(), lines(2, 2));
    let after_function = source.find('}').expect("function end") + 1;
    let insertion =
        index.region_at_bytes(after_function, after_function, &index).expect("insertion");
    assert_eq!(insertion.anchor(), &RegionAnchor::LineRange(LineRangeReason::NoEnclosingEntity));
}

#[test]
fn a_line_with_two_entities_has_no_single_entity_anchor() {
    let source = "fn first() {} fn second() {}\n";
    let index = single(RUST_PATH, source);
    assert_eq!(index.entity_count(), 2);
    let line_region = index.region_at_lines(lines(1, 1), &index).expect("line region");
    assert_eq!(line_region.anchor(), &RegionAnchor::LineRange(LineRangeReason::AmbiguousEntity));
    let offset = source.find("second").expect("second offset");
    let byte_region =
        index.region_at_bytes(offset, offset + "second".len(), &index).expect("bytes");
    assert_eq!(byte_region.entity_key(), Some(&key(&[], "function_item", "second")));
}

#[cfg(unix)]
#[test]
fn non_utf8_repository_path_is_rejected() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let path = Path::new(OsStr::from_bytes(b"src/invalid-\xff.rs"));
    assert_eq!(
        rejection(RepositoryPath::from_path(path)),
        StructuralIdentityRejection::PathInvalid
    );
}
