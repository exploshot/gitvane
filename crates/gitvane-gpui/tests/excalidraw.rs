use std::sync::Arc;

use base64::{Engine, engine::general_purpose::STANDARD};
use gitvane_gpui::model::{
    DiffModel, DrawingError, FileState, ImageDimensions, ImageNotice, ImagePreview, PictureId,
    drawing_preview, excalidraw_drawing, image_preview,
};
use gitvane_gpui::theme;
use gpui::{Image, ImageFormat, SvgRenderer};
use serde_json::{Value, json};
use shared_types::{DiffBlob, DiffFile, DiffFileStatus, ImageBlobRead};

const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn element(kind: &str, extra: Value) -> Value {
    let mut base = json!({
        "type": kind, "x": 10, "y": 20, "width": 100, "height": 50, "angle": 0,
        "strokeColor": "#1e1e1e", "backgroundColor": "transparent", "strokeWidth": 2,
        "strokeStyle": "solid", "opacity": 100, "roundness": null, "isDeleted": false
    });
    let fields = base.as_object_mut().expect("element object");
    fields.extend(extra.as_object().expect("extra object").clone());
    base
}

fn scene(elements: Vec<Value>) -> Vec<u8> {
    let files = json!({
        "pixel": { "dataURL": format!("data:image/png;base64,{PIXEL}") },
        "remote": { "dataURL": "https://example.test/picture.png" },
        "vector": { "dataURL": "data:image/svg+xml;base64,PHN2Zy8+" }
    });
    let scene = json!({ "type": "excalidraw", "elements": elements, "appState": {
        "viewBackgroundColor": "#fafafa" }, "files": files });
    serde_json::to_vec(&scene).expect("scene")
}

#[test]
fn every_supported_element_becomes_one_picture_the_renderer_accepts() {
    let line = json!({ "points": [[0, 0], [40, 30], [100, 50]], "endArrowhead": "arrow",
        "roundness": { "type": 2 }, "strokeStyle": "dashed" });
    let source = scene(vec![
        element("rectangle", json!({ "angle": 0.5, "backgroundColor": "#ffc9c9" })),
        element("ellipse", json!({})),
        element("diamond", json!({})),
        element("arrow", line.clone()),
        element("line", line.clone()),
        element("freedraw", line),
        element(
            "text",
            json!({ "text": "a < b & c\n\u{1}</svg>", "fontSize": 20,
            "fontFamily": 5, "textAlign": "center", "lineHeight": 1.25 }),
        ),
        element("image", json!({ "fileId": "pixel" })),
        element("frame", json!({ "name": "Frame" })),
        element("embeddable", json!({ "isDeleted": true })),
    ]);
    let ImagePreview::Ready(ready) = drawing_preview(&source) else {
        panic!("the drawing must render");
    };
    assert_eq!(ready.undrawn, 0);
    assert_eq!(ready.bytes, source.len() as u64);
    assert!(ready.dimensions.width > 100 && ready.dimensions.height > 50);
    ImageDimensions::measure(&ready.image, SvgRenderer::new(Arc::new(())))
        .expect("the renderer reads the generated picture");
}

#[test]
fn untrusted_elements_are_counted_and_never_reach_the_picture() {
    let drawing = excalidraw_drawing(&scene(vec![
        element("rectangle", json!({})),
        element("embeddable", json!({ "link": "https://example.test" })),
        element("image", json!({ "fileId": "remote" })),
        element("image", json!({ "fileId": "vector" })),
        element("image", json!({ "fileId": "missing" })),
        element("ellipse", json!({ "x": 1e12 })),
        element("ellipse", json!({ "strokeColor": "nocolor" })),
        element("ellipse", json!({ "strokeColor": "url(#a)\"/><image href=\"file:///etc/passwd" })),
        json!("not an element"),
    ]))
    .expect("the rest of the drawing renders");
    assert_eq!(drawing.undrawn, 8);
    assert!(!drawing.svg.contains("href") && !drawing.svg.contains("url("));
}

#[test]
fn oversized_empty_and_foreign_files_are_refused() {
    let many = vec![element("rectangle", json!({})); theme::EXCALIDRAW_MAX_ELEMENTS + 1];
    let points = vec![[0, 0]; theme::EXCALIDRAW_MAX_POINTS + 1];
    let refused = |source: &[u8]| excalidraw_drawing(source).expect_err("refused");
    assert_eq!(refused(&scene(many)), DrawingError::TooLarge);
    let path = element("freedraw", json!({ "points": points }));
    assert_eq!(refused(&scene(vec![path])), DrawingError::TooLarge);
    let huge = json!({ "backgroundColor": "#ffffff", "width": 9_000, "height": 9_000 });
    assert_eq!(refused(&scene(vec![element("ellipse", huge); 200])), DrawingError::TooLarge);
    let stacked = json!({ "text": "W\n".repeat(20_000), "fontSize": 2048, "lineHeight": 1e-6,
        "strokeWidth": 0, "width": 2048, "height": 2048 });
    assert_eq!(refused(&scene(vec![element("text", stacked)])), DrawingError::TooLarge);
    let wide = json!({ "text": "W".repeat(20_000), "fontSize": 2048, "strokeWidth": 0 });
    assert_eq!(refused(&scene(vec![element("text", wide)])), DrawingError::TooLarge);
    let zigzag: Vec<[usize; 2]> = (0..90_000).map(|at| [at % 2_000, at % 2 * 2_000]).collect();
    let filled = json!({ "points": zigzag, "backgroundColor": "red", "strokeWidth": 0 });
    assert_eq!(refused(&scene(vec![element("freedraw", filled)])), DrawingError::TooLarge);
    assert_eq!(refused(&scene(Vec::new())), DrawingError::Empty);
    assert_eq!(refused(b"{\"elements\": 3}"), DrawingError::Malformed);
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let named = [kind.as_slice(), data].concat();
    let sum = named.iter().fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xEDB8_8320 * (sum & 1)))
    });
    let length = u32::try_from(data.len()).expect("chunk length");
    [length.to_be_bytes().as_slice(), &named, &(!sum).to_be_bytes()].concat()
}

#[test]
fn a_small_file_that_unpacks_to_a_huge_picture_is_not_decoded() {
    let picture = |side: u32| {
        let sides = [side.to_be_bytes(), side.to_be_bytes()].concat();
        let header = png_chunk(b"IHDR", &[sides.as_slice(), &[8, 0, 0, 0, 0]].concat());
        let bytes = [b"\x89PNG\r\n\x1a\n".as_slice(), &header, &png_chunk(b"IDAT", &[])].concat();
        let size = bytes.len() as u64;
        let read = ImageBlobRead::Ready { mime_type: "image/png".to_owned(), bytes, size };
        image_preview(read, false, SvgRenderer::new(Arc::new(()))).0
    };
    let side = u32::try_from(theme::PICTURE_MAX_PIXELS.isqrt()).expect("side");
    let refused = picture(side + 1);
    assert!(matches!(refused, ImagePreview::Notice(ImageNotice::TooLarge { .. })), "{refused:?}");
    let read = picture(1);
    assert!(matches!(read, ImagePreview::Notice(ImageNotice::Unreadable { .. })), "{read:?}");
}

fn moved(from: &str, to: &str, oid: &str) -> DiffFile {
    let blob = DiffBlob { working: None, oid: Some(oid.to_owned()), bytes: 1, lfs: None };
    DiffFile {
        old_path: Some(from.to_owned()),
        new_path: Some(to.to_owned()),
        status: DiffFileStatus::Renamed,
        old_blob: Some(blob.clone()),
        new_blob: Some(blob),
        ..crate::diff_support::file(from, Vec::new())
    }
}

#[test]
fn raw_svg_named_as_a_drawing_is_never_rendered() {
    let mut model = DiffModel::default();
    let generation = model.begin("drawings");
    model.apply(
        generation,
        Ok(vec![moved("a.excalidraw", "b.excalidraw", "1"), moved("a.svg", "b.svg", "1")]),
    );
    let mut pending = model.pending_images();
    pending.sort_by_key(|picture| !picture.drawing);
    let same_bytes = |drawing| PictureId { oid: "1".to_owned(), drawing };
    assert_eq!(pending, [same_bytes(true), same_bytes(false)]);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#.to_vec();
    let previews = pending.into_iter().map(|image| {
        let size = svg.len() as u64;
        let mime_type = "image/svg+xml".to_owned();
        let read = ImageBlobRead::Ready { mime_type, bytes: svg.clone(), size };
        let loaded = image_preview(read, image.drawing, SvgRenderer::new(Arc::new(())));
        model.apply_image(generation, &image, Ok(loaded));
        model.preview(Some(&image)).cloned()
    });
    let previews: Vec<_> = previews.collect();
    assert!(matches!(previews[0], Some(ImagePreview::Notice(ImageNotice::Unsupported { .. }))));
    assert!(matches!(previews[1], Some(ImagePreview::Ready(_))));
    let wanted = model.wanted();
    assert!(wanted.upgrade().is_some());
    model.begin("next");
    assert!(wanted.upgrade().is_none());
}

#[test]
fn svg_pictures_load_no_file_they_name() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("pixel.png");
    std::fs::write(&path, STANDARD.decode(PIXEL).expect("pixel")).expect("write pixel");
    let painted = |href: &str| {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><image width="4" height="4" href="{href}"/></svg>"#
        );
        let picture = Image::from_bytes(ImageFormat::Svg, svg.into_bytes())
            .to_image_data(SvgRenderer::new(Arc::new(())))
            .expect("picture");
        picture.as_bytes(0).expect("frame").iter().any(|byte| *byte != 0)
    };
    assert!(painted(&format!("data:image/png;base64,{PIXEL}")));
    assert!(!painted(path.to_str().expect("pixel path")));
}

#[test]
fn a_drawing_that_cannot_be_drawn_stays_readable_as_text() {
    let conflict = "<<<<<<< ours\n{}\n=======\n{}\n>>>>>>> theirs\n";
    let state = FileState::read("flow.excalidraw", conflict.into());
    assert!(matches!(state, FileState::Ready(text) if text == conflict));
    let drawn = scene(vec![element("rectangle", json!({}))]);
    let state = FileState::read("flow.excalidraw", drawn);
    assert!(matches!(state, FileState::Drawing(_)));
}
