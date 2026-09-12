use super::*;
use shared_types::TrackerConnection;

fn connection(id: &str) -> ValidatedTrackerConnection {
    ValidatedTrackerConnection::new(&TrackerConnection {
        connection_id: id.into(),
        base_url: "https://tracker.example/youtrack/".into(),
        label: "Test".into(),
    })
    .unwrap()
}
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(width, height, image::Rgba([12, 34, 56, 255]));
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(image.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .unwrap();
    bytes
}

#[test]
fn asset_urls_allow_only_same_https_origin_and_context() {
    let configured = connection("one");
    assert_eq!(
        asset_url(&configured, "avatars/me.png?size=small").unwrap().unwrap().as_str(),
        "https://tracker.example/youtrack/avatars/me.png?size=small"
    );
    let denied = [
        "http://tracker.example/youtrack/avatar.png",
        "https://other.example/youtrack/avatar.png",
        "/outside/avatar.png",
        "data:image/png;base64,abc",
    ];
    assert_eq!(denied.len(), 4);
    for url in denied {
        assert!(asset_url(&configured, url).unwrap().is_none());
    }
    for url in [
        "https://user:secret@tracker.example/youtrack/avatar.png",
        "avatar.png#fragment",
        "avatars/%2fsecret",
        "avatar\\other.png",
    ] {
        assert!(asset_url(&configured, url).unwrap().is_none());
    }
}

#[test]
fn raster_normalization_removes_trailing_payload_and_enforces_dimensions_and_format() {
    let clean = png(2, 2);
    let mut hostile = clean.clone();
    hostile.extend_from_slice(b"<script>unexpected appended payload</script>");
    let normalized = normalize(&hostile, ImageFormat::Png).unwrap();
    assert_eq!(normalized, normalize(&clean, ImageFormat::Png).unwrap());
    assert!(!normalized.windows(8).any(|bytes| bytes == b"<script>"));
    assert!(normalize(&clean, ImageFormat::Jpeg).is_err());
    assert!(normalize(b"<svg xmlns='http://www.w3.org/2000/svg'/>", ImageFormat::Png).is_err());
    assert!(normalize(&png(MAX_DIMENSION + 1, 1), ImageFormat::Png).is_err());
    assert!(normalize(&vec![0; MAX_INPUT_BYTES + 1], ImageFormat::Png).is_err());
    let jpeg_image = image::RgbImage::from_pixel(2, 2, image::Rgb([12, 34, 56]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&jpeg_image).unwrap();
    let normalized = normalize(&jpeg, ImageFormat::Jpeg).unwrap();
    assert_eq!(image::guess_format(&normalized).unwrap(), ImageFormat::Png);
}

#[test]
fn opaque_ids_are_issue_and_connection_scoped_and_registry_is_bounded() {
    let assets = TrackerAssets::default();
    let configured = connection("one");
    let generation = assets.snapshot(&configured).unwrap();
    let mut state = assets.lock().unwrap();
    let first = register(&mut state, &configured, &generation, "NGG-1", Some("avatar.png".into()))
        .unwrap()
        .unwrap();
    assert_eq!(first.asset_id.len(), ID_BYTES * 2);
    assert!(first.asset_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(lookup(&state, &configured, &generation, "NGG-2", &first.asset_id).is_err());
    let second = register(&mut state, &configured, &generation, "NGG-2", Some("avatar.png".into()))
        .unwrap()
        .unwrap();
    assert_ne!(first.asset_id, second.asset_id);
    assert!(lookup(&state, &configured, &generation, "NGG-2", &second.asset_id).is_ok());
    drop(state);
    let other = connection("two");
    let other_generation = assets.snapshot(&other).unwrap();
    let mut state = assets.lock().unwrap();
    assert!(lookup(&state, &other, &other_generation, "NGG-2", &second.asset_id).is_err());
    for index in 0..MAX_ENTRIES {
        register(
            &mut state,
            &configured,
            &generation,
            &format!("NGG-{}", index + 10),
            Some("avatar.png".into()),
        )
        .unwrap();
    }
    assert_eq!(state.entries.len(), MAX_ENTRIES);
    assert!(lookup(&state, &configured, &generation, "NGG-1", &first.asset_id).is_err());
}

#[test]
fn invalidation_fences_old_metadata_registration_and_asset_completion() {
    let assets = TrackerAssets::default();
    let configured = connection("one");
    let old = assets.snapshot(&configured).unwrap();
    let id = register(
        &mut assets.lock().unwrap(),
        &configured,
        &old,
        "NGG-1",
        Some("avatar.png".into()),
    )
    .unwrap()
    .unwrap();
    assets.invalidate_connection("one").unwrap();
    let fresh = assets.snapshot(&configured).unwrap();
    assert!(current(&assets.lock().unwrap(), &configured, &old).is_err());
    assert!(lookup(&assets.lock().unwrap(), &configured, &fresh, "NGG-1", &id.asset_id).is_err());
    let value = serde_json::json!({"idReadable": "NGG-1", "summary": "Preview", "resolved": null, "project": {"shortName": "NGG", "name": "Project", "iconUrl": "icon.png"}, "customFields": []});
    let mut preview =
        crate::issue_tracker::parse_issue_preview(&configured, "NGG-1", &value).unwrap();
    assert!(assets.attach(&configured, &old, &mut preview, &value).is_err());
    assert!(assets.lock().unwrap().entries.is_empty());
    assets.attach(&configured, &fresh, &mut preview, &value).unwrap();
    assert!(preview.project.icon.is_some());
}

#[test]
fn metadata_registers_project_icon_and_multiple_assignee_avatars() {
    let assets = TrackerAssets::default();
    let configured = connection("one");
    let generation = assets.snapshot(&configured).unwrap();
    let value = serde_json::json!({"idReadable": "NGG-1", "summary": "Preview", "resolved": null,
    "project": {"shortName": "NGG", "name": "Project", "iconUrl": "icon.png"},
    "customFields": [{"name": "Assignee", "value": [
        {"login": "alice", "avatarUrl": "avatars/alice.png"},
        {"login": "bob", "avatarUrl": "https://external.example/bob.png"}
    ]}]});
    let mut preview =
        crate::issue_tracker::parse_issue_preview(&configured, "NGG-1", &value).unwrap();
    assets.attach(&configured, &generation, &mut preview, &value).unwrap();
    assert!(preview.project.icon.is_some());
    assert_eq!(preview.assignees.len(), 2);
    assert!(preview.assignees[0].avatar.is_some());
    assert!(preview.assignees[1].avatar.is_none());
    assert_eq!(assets.lock().unwrap().entries.len(), 2);
}
