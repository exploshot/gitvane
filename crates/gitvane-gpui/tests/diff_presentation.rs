use std::borrow::Cow;
use std::sync::Arc;

use gitvane_gpui::model::{
    Anchoring, DiffEffect, DiffLayout, DiffModel, DiffRow, FileLocation, ProviderReviewModel,
    ReviewRevisions, SourceOrigin, SourceSyntax, SyntaxKind, SyntaxLanguage, TokenCache,
    changed_word_ranges, flatten, sourced_emphases, syntax_emphases,
};
use gitvane_gpui::theme;
use shared_types::provider::{ProviderCommentPage, ProviderReviewComment};
use shared_types::{
    DiffBlob, DiffContext, DiffFile, DiffFileStatus, DiffHunk, DiffLine, DiffLineOrigin,
    DiffTarget, HunkLineSelection, HunkSelection,
};

use crate::review_verdict_before_status::{files_stage, target};

fn text_line(origin: DiffLineOrigin, number: u32, text: &str) -> DiffLine {
    DiffLine {
        origin,
        old_lineno: Some(number),
        new_lineno: Some(number),
        content: format!("{text}\n"),
        raw_content: Vec::new(),
    }
}

fn hunk(selectable: bool, lines: Vec<DiffLine>) -> DiffHunk {
    DiffHunk {
        selection: selectable
            .then(|| HunkSelection { id: "hunk".to_owned(), lines: HunkLineSelection::WholeHunk }),
        header: "@@ -1,4 +1,4 @@".to_owned(),
        old_start: 1,
        old_lines: 4,
        new_start: 1,
        new_lines: 4,
        lines,
    }
}

fn file(path: &str, hunks: Vec<DiffHunk>) -> DiffFile {
    DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path: Some(path.to_owned()),
        new_path: Some(path.to_owned()),
        status: DiffFileStatus::Modified,
        binary: false,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks,
        content_unchanged: false,
    }
}

fn kinds(text: &str, language: SyntaxLanguage) -> Vec<(SyntaxKind, String)> {
    let lines = [text_line(DiffLineOrigin::Context, 1, text)];
    let emphasis = syntax_emphases(Some(language), &lines, |line| {
        Cow::Borrowed(line.content.trim_end_matches(['\r', '\n']))
    });
    emphasis[0]
        .syntax()
        .iter()
        .map(|entry| (entry.kind, text[entry.range.clone()].to_owned()))
        .collect()
}

#[test]
fn csharp_and_typescript_color_types_functions_strings_and_comments() {
    let cases = [
        ("csharp", "class Box { public List<string> Run() { return Load(\"a\"); } } // done"),
        ("typescript", "const items: Map<string, number> = load('a'); // done"),
    ];
    let mut populated = 0;
    for (language, text) in cases {
        let found = kinds(text, language);
        for kind in [
            SyntaxKind::Keyword,
            SyntaxKind::Type,
            SyntaxKind::Function,
            SyntaxKind::String,
            SyntaxKind::Comment,
        ] {
            assert!(
                found.iter().any(|(found_kind, _)| *found_kind == kind),
                "{language} {kind:?} {found:?}"
            );
            for dark in [true, false] {
                let palette = theme::palette_of(dark);
                let color = theme::syntax_color(dark, Some(language), kind);
                for background in [
                    palette.text,
                    palette.diff_addition_word_bg.bits(),
                    palette.diff_deletion_word_bg.bits(),
                ] {
                    assert_ne!(color, background, "{language} {kind:?} dark={dark}");
                }
                populated += 1;
            }
        }
    }
    assert!(populated >= 20);
    for dark in [true, false] {
        assert_ne!(
            theme::syntax_color(dark, Some("csharp"), SyntaxKind::Attribute),
            theme::syntax_color(dark, Some("typescript"), SyntaxKind::Attribute),
        );
    }
}

#[test]
fn a_makefile_conditional_directive_is_a_keyword() {
    let found = kinds("ifeq ($(TARGET),release)\nendif", "make");
    assert!(
        found.iter().any(|(kind, text)| *kind == SyntaxKind::Keyword && text == "ifeq"),
        "{found:?}"
    );
}

#[test]
fn value_identifiers_and_embedded_code_keep_their_own_colors() {
    let cases = [
        (
            "typescript",
            "NAV_ITEMS.find(Promise, `a ${entry.id} b`);",
            &[
                (SyntaxKind::Constant, "NAV_ITEMS"),
                (SyntaxKind::Function, "find"),
                (SyntaxKind::Type, "Promise"),
                (SyntaxKind::Property, "id"),
            ][..],
        ),
        (
            "csharp",
            "class A : Base { Task Run(object o) { return Go<Job>(o as User, $\"a {entry.Id} b\"); } }",
            &[
                (SyntaxKind::Type, "Base"),
                (SyntaxKind::Type, "Task"),
                (SyntaxKind::Function, "Go"),
                (SyntaxKind::Type, "Job"),
                (SyntaxKind::Type, "User"),
                (SyntaxKind::Property, "Id"),
            ][..],
        ),
    ];
    for (language, text, expected) in cases {
        let found = kinds(text, language);
        for (kind, token) in expected {
            assert!(
                found.contains(&(*kind, (*token).to_owned())),
                "{language} {kind:?} {token} {found:?}"
            );
        }
        assert!(
            found.iter().any(|(kind, token)| *kind == SyntaxKind::String && token.contains('a')),
            "{language} {found:?}"
        );
        assert!(
            !found
                .iter()
                .any(|(kind, token)| *kind == SyntaxKind::String && token.contains("entry")),
            "{language} {found:?}"
        );
    }
}

#[test]
fn changed_words_span_the_differing_middle() {
    let (before, after) = changed_word_ranges("let a = 1;", "let b = 1;");
    assert_eq!(before, Some(4..5));
    assert_eq!(after, Some(4..5));
    assert_eq!(changed_word_ranges("same", "same"), (None, None));
    let (before, after) = changed_word_ranges("x", "x + y");
    assert_eq!(before, None);
    assert_eq!(after, Some(1..5));
}

#[test]
fn a_typescript_diff_line_with_a_division_still_highlights() {
    let text = "const ratio: number = total / count;";
    let lines = vec![text_line(DiffLineOrigin::Addition, 1, text)];
    let files = vec![Arc::new(file("src/a.ts", vec![hunk(false, lines)]))];
    let rows = flatten(
        &files,
        &[],
        DiffLayout::Unified,
        Anchoring::Staging,
        &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
    );
    let highlighted: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            DiffRow::Unified(view) => Some(view.emphasis.syntax().len()),
            _ => None,
        })
        .collect();
    assert_eq!(highlighted.len(), 1);
    assert!(highlighted.iter().all(|count| *count > 0));
}

#[test]
fn a_hunk_inside_a_template_literal_is_colored_from_the_full_file() {
    const SOURCE: &str = "const q = `\nfrom\n`;\nconst done = true;\nconst r = `\n`;\n";
    let lines = vec![
        text_line(DiffLineOrigin::Context, 3, "`;"),
        text_line(DiffLineOrigin::Context, 4, "const done = true;"),
        text_line(DiffLineOrigin::Context, 5, "const r = `"),
    ];
    let mut changed = file("src/a.ts", vec![hunk(false, lines)]);
    let blob = |oid: &str| {
        Some(DiffBlob {
            working: None,
            oid: Some(oid.to_owned()),
            bytes: SOURCE.len() as u64,
            lfs: None,
        })
    };
    changed.old_blob = blob("old");
    changed.new_blob = blob("new");
    changed.context = Some(DiffContext {
        id: "context".to_owned(),
        target: DiffTarget::IndexToHead,
        old_path_bytes: None,
        new_path_bytes: None,
        old_line_count: 6,
        new_line_count: 6,
    });
    let mut model = DiffModel::default();
    let generation = model.begin("src/a.ts");
    model.apply(generation, Ok(vec![changed]));
    let keyword_on_code = |model: &DiffModel| {
        model.visible(0..model.len()).iter().any(|row| {
            matches!(row, DiffRow::Unified(view) if view.new_lineno == Some(4)
                && view.emphasis.syntax().iter().any(|entry| entry.kind == SyntaxKind::Keyword))
        })
    };
    assert!(!keyword_on_code(&model));

    let parsed: Vec<_> = model
        .source_requests()
        .into_iter()
        .map(|request| (request.key, Ok(SourceSyntax::parse(request.language, SOURCE))))
        .collect();
    assert_eq!(parsed.len(), 2);
    assert_eq!(model.apply_sources(Ok(parsed)), DiffEffect::Applied);

    assert!(keyword_on_code(&model));
    assert!(model.source_requests().is_empty());
}

#[test]
fn a_provider_patch_is_coloured_from_its_fork_point_and_head() {
    let mut renamed = file("make/new.mk", vec![hunk(false, Vec::new())]);
    renamed.old_path = Some("Makefile".to_owned());
    let mut model = DiffModel::default();
    let generation = model.begin("make/new.mk");
    model.apply(generation, Ok(vec![renamed]));
    assert!(model.source_requests().is_empty());

    model.set_review(ReviewRevisions { base: Some("base".to_owned()), head: "head".to_owned() });

    let origins: Vec<_> =
        model.source_requests().into_iter().map(|request| request.origin).collect();
    assert_eq!(
        origins,
        [
            SourceOrigin::ForkPoint {
                base: "base".to_owned(),
                head: "head".to_owned(),
                path: "Makefile".to_owned(),
            },
            SourceOrigin::Revision { revision: "head".to_owned(), path: "make/new.mk".to_owned() },
        ]
    );
}

#[test]
fn a_folder_row_locates_its_first_file_in_the_diff() {
    let mut model = DiffModel::default();
    let generation = model.begin("Working tree");
    let files = vec![file("nested.rs", Vec::new()), file("nested/first.rs", Vec::new())];
    assert_eq!(model.apply(generation, Ok(files)), DiffEffect::Applied);
    let folder = model.reveal_file("nested/");
    assert!(matches!(folder, FileLocation::Row(_)));
    assert_eq!(folder, model.reveal_file("nested/first.rs"));
    assert_eq!(model.reveal_file("nested"), FileLocation::Missing);
}

fn thread_comment() -> ProviderReviewComment {
    serde_json::from_value(serde_json::json!({
        "id": "c1",
        "threadId": "c1",
        "path": "src/a.ts",
        "line": 4,
        "side": "new",
        "diffHunk": "@@ -3,3 +3,3 @@\n `;\n \tconst done = true;\n const r = `",
        "author": { "login": "reviewer", "kind": null },
        "body": "body",
        "createdAt": "2026-12-10T00:00:00Z",
        "reactions": []
    }))
    .expect("comment deserializes")
}

fn keyword_start_at_line_four(model: &ProviderReviewModel) -> Option<usize> {
    let thread = model.threads().first().expect("thread");
    thread.hunk.as_deref().into_iter().flatten().zip(&thread.hunk_emphases).find_map(
        |(line, emphasis)| {
            (line.new_lineno == Some(4))
                .then(|| {
                    emphasis
                        .syntax()
                        .iter()
                        .find(|entry| entry.kind == SyntaxKind::Keyword)
                        .map(|entry| entry.range.start)
                })
                .flatten()
        },
    )
}

#[test]
fn a_thread_hunk_recolors_once_its_file_source_loads() {
    let lines = vec![
        text_line(DiffLineOrigin::Context, 3, "`;"),
        text_line(DiffLineOrigin::Context, 4, "const done = true;"),
        text_line(DiffLineOrigin::Context, 5, "const r = `"),
    ];
    let language: SyntaxLanguage = "typescript";
    let mut lookups = 0;
    sourced_emphases(
        Some(language),
        &lines,
        |line| Cow::Borrowed(line.content.trim_end_matches(['\r', '\n'])),
        |_, _| {
            lookups += 1;
            None
        },
    );
    assert_eq!(lookups, 2, "one lookup per side, not per line");

    let mut model = ProviderReviewModel::new(target());
    let generation = model.begin();
    model.apply(generation, files_stage()).expect("detail applies");
    let page = ProviderCommentPage {
        items: vec![thread_comment()],
        pending_review: None,
        next_cursor: None,
    };
    model.apply_comments(generation, Ok(page)).expect("comments apply");
    assert_eq!(keyword_start_at_line_four(&model), None, "no whole-file source cached yet");

    const SOURCE: &str = "const q = `\nfrom\n`;\n\tconst done = true;\nconst r = `\n`;\n";
    let key = "typescript:head-0:src/a.ts".to_owned();
    let parsed = vec![(key, Ok(SourceSyntax::parse(language, SOURCE)))];
    assert_eq!(model.diff_mut().apply_sources(Ok(parsed)), DiffEffect::Applied);

    assert!(model.recolor_threads(), "the matching thread should recolor");
    assert_eq!(
        keyword_start_at_line_four(&model),
        Some(theme::DIFF_TAB_WIDTH),
        "the leading tab must shift the keyword range, not just carry the colour over"
    );

    assert!(
        !model.recolor_threads(),
        "a second recolour of already-correct colours must report no change"
    );
}
